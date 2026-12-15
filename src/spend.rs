//! 소비 한도 알림. 애플페이 결제(iPhone 단축어 → `POST /spend`)를 기록하고 카테고리별 월 누적을
//! 한도와 비교해 텔레그램으로 알린다. HTTP 라우트는 `src/spend_api.rs`.
//!
//! - 표: `spend_log`(결제) · `spend_limit`(카테고리별 월 한도) · `spend_rule`(가맹점 키워드 → 카테고리).
//!   한도·규칙 시드는 **표가 비어 있을 때만** 넣는다(사용자가 지운 행이 재시작마다 되살아나지 않게).
//! - 시각은 UTC `YYYY-MM-DD HH:MM:SS`로 저장하고, 월·주 경계만 Asia/Seoul(+09:00)로 계산한다. 주는 월요일에 시작.
//! - 순수 로직(금액 파싱·분류·임계 판정·문구·기간 경계)은 DB·네트워크 없이 단위 테스트한다.

use std::time::Duration;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use poem::Result;
use sqlx::{query, query_as, query_scalar, SqlitePool};

/// 분류 규칙에 걸리지 않은 결제가 들어가는 이름(예전 `기타`). 예산이 아니라 정리할 대상이다.
pub const DEFAULT_CATEGORY: &str = "미분류";
/// 예산 안의 예비비(국가재정법 제22조의 예비비에 해당). 결제가 분류되는 카테고리가 아니라 한도 한 줄로만 존재한다.
pub const RESERVE_CATEGORY: &str = "예비비";
/// 필수(보호) 카테고리 — 카테고리별 한도가 곧 필수 몫이다(2026-12-10 사용자 결정). 그 밖의 카테고리(편의점·쇼핑·외식·택시·간편결제·미분류 …)는
/// 재량이고, 재량은 카테고리별 한도 대신 **한 숫자**(`flex_budget`)로 관리한다. 재량을 넘겨 써도 필수 몫을 몰래 쓰지 않는다.
pub const ESSENTIAL_CATEGORIES: [&str; 6] = ["의료", "배달", "카페", "구독", "교통", RESERVE_CATEGORY];
pub fn is_essential(category: &str) -> bool {
    ESSENTIAL_CATEGORIES.contains(&category)
}
/// 추천 예비비 = 카테고리 추천 예산 합의 이 비율(%).
pub const RESERVE_PERCENT: i64 = 10;
/// 단축어가 가맹점명을 비워 보낸 결제에 붙이는 이름(카테고리는 `미분류`).
pub const UNKNOWN_MERCHANT: &str = "가맹점 미확인";
/// 한도의 이 비율(%) 이상이면 "임박".
pub const WARN_PERCENT: i64 = 80;
const MERCHANT_MAX_CHARS: usize = 20;

/// 임시 월 한도(원). 사용자가 조정한다.
const SEED_LIMITS: [(&str, i64); 6] = [
    ("편의점", 100_000),
    ("카페", 60_000),
    ("배달", 80_000),
    ("택시", 30_000),
    ("쇼핑", 100_000),
    (RESERVE_CATEGORY, 100_000),
];

/// 초기 분류 규칙(`spending_alert.gs`에서 가져옴). 여러 키워드가 맞으면 가장 긴 키워드가 이긴다.
const SEED_RULES: [(&str, &str); 28] = [
    ("GS25", "편의점"),
    ("지에스", "편의점"),
    ("CU", "편의점"),
    ("세븐일레븐", "편의점"),
    ("이마트24", "편의점"),
    ("미니스톱", "편의점"),
    ("다이소", "편의점"),
    ("커피", "카페"),
    ("카페", "카페"),
    ("스타벅스", "카페"),
    ("매머드", "카페"),
    ("메가", "카페"),
    ("컴포즈", "카페"),
    ("투썸", "카페"),
    ("우아한", "배달"),
    ("배달", "배달"),
    ("쿠팡이츠", "배달"),
    ("요기요", "배달"),
    ("택시", "택시"),
    ("카카오T", "택시"),
    ("쿠팡", "쇼핑"),
    ("무신사", "쇼핑"),
    ("이랜드", "쇼핑"),
    ("올리브영", "쇼핑"),
    // 단축어가 가맹점명을 영문으로 주는 경우의 보강.
    ("STARBUCKS", "카페"),
    ("BAEMIN", "배달"),
    ("COUPANG", "쇼핑"),
    ("KAKAO T", "택시"),
];

/// 시드 v2(2026-12): 실제 결제 내역(현대카드·카카오 체크카드·통장)에서 `기타`로 떨어지던 가맹점을 분류한다.
/// 이미 시드된 운영 DB에는 **한 번만** 적용한다(`spend_meta.seed_version`) — 그 뒤 사용자가 지운 규칙은 되살아나지 않는다.
/// 여러 키워드가 맞으면 가장 긴 키워드가 이기므로 `무신사머니`(간편결제)가 `무신사`(쇼핑)를 이기고,
/// `구글페이먼트`(구독)가 `토스페이`(간편결제)를 이긴다. `코레일유통 자판기`가 교통으로 가지 않게 `코레일`은 넣지 않았다.
const SEED_V2_RULES: &[(&str, &str)] = &[
    // 편의점: CU의 한글 표기가 빠져 있었다.
    ("씨유", "편의점"),
    ("지에스25", "편의점"),
    // 카페
    ("다방", "카페"),
    ("이디야", "카페"),
    ("빽다방", "카페"),
    ("할리스", "카페"),
    ("폴바셋", "카페"),
    ("블루보틀", "카페"),
    // 배달
    ("배달의민족", "배달"),
    ("배민", "배달"),
    // 택시
    ("우티", "택시"),
    // 쇼핑
    ("마트", "쇼핑"),
    ("백화점", "쇼핑"),
    ("더현대", "쇼핑"),
    ("11번가", "쇼핑"),
    ("지마켓", "쇼핑"),
    ("G마켓", "쇼핑"),
    ("옥션", "쇼핑"),
    ("SSG", "쇼핑"),
    ("오늘의집", "쇼핑"),
    ("컬리", "쇼핑"),
    // 의료·약국
    ("약국", "의료"),
    ("병원", "의료"),
    ("의원", "의료"),
    ("정신건강", "의료"),
    ("치과", "의료"),
    ("한의원", "의료"),
    ("클리닉", "의료"),
    ("내과", "의료"),
    ("이비인후과", "의료"),
    ("피부과", "의료"),
    ("안과", "의료"),
    ("정형외과", "의료"),
    // 외식
    ("파파존스", "외식"),
    ("맥도날드", "외식"),
    ("롯데리아", "외식"),
    ("버거킹", "외식"),
    ("맘스터치", "외식"),
    ("서브웨이", "외식"),
    ("도미노", "외식"),
    ("피자", "외식"),
    ("치킨", "외식"),
    ("덮밥", "외식"),
    ("베이커리", "외식"),
    ("파리바게뜨", "외식"),
    ("뚜레쥬르", "외식"),
    ("젤라띠", "외식"),
    ("만두", "외식"),
    ("빵굼터", "외식"),
    ("복호두", "외식"),
    ("식당", "외식"),
    ("김밥", "외식"),
    ("국밥", "외식"),
    ("분식", "외식"),
    ("초밥", "외식"),
    ("샤브", "외식"),
    // 교통
    ("티머니", "교통"),
    ("후불교통", "교통"),
    ("지하철", "교통"),
    ("하이패스", "교통"),
    ("주차", "교통"),
    ("KTX", "교통"),
    ("SRT", "교통"),
    ("한국철도", "교통"),
    // 구독
    ("왓챠", "구독"),
    ("넷플릭스", "구독"),
    ("NETFLIX", "구독"),
    ("스포티파이", "구독"),
    ("SPOTIFY", "구독"),
    ("유튜브", "구독"),
    ("YOUTUBE", "구독"),
    ("티빙", "구독"),
    ("디즈니", "구독"),
    ("APPLE.COM", "구독"),
    ("구글페이먼트", "구독"),
    // 간편결제·선결제 충전
    ("네이버페이", "간편결제"),
    ("카카오페이", "간편결제"),
    ("무신사머니", "간편결제"),
    ("PAYCO", "간편결제"),
    ("토스페이", "간편결제"),
];

/// 시드 v2의 새 카테고리 월 한도(원). 기존 카테고리의 한도는 건드리지 않는다.
const SEED_V2_LIMITS: &[(&str, i64)] = &[
    ("의료", 100_000),
    ("외식", 80_000),
    ("교통", 40_000),
    ("구독", 50_000),
    ("간편결제", 150_000),
];

/// 시드 v3(2026-12-09): 실제 결제에서 `기타`로 떨어지던 가맹점. 상가정보 공공데이터와 이름을 대조해 업종을 확인했다.
const SEED_V3_RULES: &[(&str, &str)] = &[
    ("코리아세븐", "편의점"), // 세븐일레븐 운영사
    ("무인양품", "쇼핑"),
    ("알라딘", "쇼핑"), // 서점
    ("후와후와", "외식"),
    ("KFC", "외식"),
    ("풀무원푸드앤컬처", "외식"),
    ("네이버파이낸셜", "간편결제"),
    ("우드스톤", "카페"),
    ("놀숲", "카페"),
    ("홍샘", "카페"), // 빵·도넛
    ("에프엠제이", "쇼핑"), // 온라인 패션 브랜드
];

const SEED_VERSION: i64 = 3;

pub async fn init_tables(pool: &SqlitePool) -> Result<()> {
    use poem::error::InternalServerError;
    for ddl in [
        r#"CREATE TABLE IF NOT EXISTS spend_log (
            spend_id INTEGER PRIMARY KEY AUTOINCREMENT,
            spent_at TEXT NOT NULL,
            merchant TEXT NOT NULL,
            amount INTEGER NOT NULL,
            card TEXT NOT NULL DEFAULT '',
            category TEXT NOT NULL
        )"#,
        "CREATE INDEX IF NOT EXISTS idx_spend_log_spent_at ON spend_log (spent_at)",
        r#"CREATE TABLE IF NOT EXISTS spend_limit (
            category TEXT PRIMARY KEY,
            monthly_limit INTEGER NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_audit (
            audit_id INTEGER PRIMARY KEY AUTOINCREMENT,
            at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            actor TEXT NOT NULL,
            action TEXT NOT NULL,
            summary TEXT NOT NULL
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_notice (
            notice_id INTEGER PRIMARY KEY AUTOINCREMENT,
            bank TEXT NOT NULL,
            loan_ref TEXT NOT NULL,
            due_date TEXT NOT NULL,
            principal INTEGER,
            interest INTEGER,
            total INTEGER NOT NULL,
            title_key TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (bank, loan_ref, due_date)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_check (
            check_key TEXT NOT NULL,
            actor TEXT NOT NULL,
            at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (check_key, actor)
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_baseline (
            baseline_id INTEGER PRIMARY KEY AUTOINCREMENT,
            period_start TEXT NOT NULL,
            period_end TEXT NOT NULL,
            category TEXT NOT NULL,
            amount INTEGER NOT NULL,
            n INTEGER NOT NULL DEFAULT 0,
            source TEXT NOT NULL DEFAULT ''
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_report (
            report_id INTEGER PRIMARY KEY AUTOINCREMENT,
            cycle_start TEXT NOT NULL UNIQUE,
            cycle_end TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
        r#"CREATE TABLE IF NOT EXISTS spend_rule (
            rule_id INTEGER PRIMARY KEY AUTOINCREMENT,
            keyword TEXT NOT NULL UNIQUE,
            category TEXT NOT NULL
        )"#,
    ] {
        query(ddl).execute(pool).await.map_err(InternalServerError)?;
    }

    // 예산은 고정 금액으로만 둔다. 예전에 있던 퍼센트 예산(열 `limit_percent`가 남아 있는 DB)은 한도 없음으로 되돌린다.
    let has_percent: i64 =
        query_scalar("SELECT COUNT(*) FROM pragma_table_info('spend_limit') WHERE name = 'limit_percent'")
            .fetch_one(pool)
            .await
            .map_err(InternalServerError)?;
    if has_percent > 0 {
        query("DELETE FROM spend_limit WHERE limit_percent IS NOT NULL")
            .execute(pool)
            .await
            .map_err(InternalServerError)?;
    }

    // 카테고리 이름 `커피` → `카페`(사용자 결정 2026-12). 결제·규칙·기준 데이터·한도를 함께 옮긴다. 여러 번 실행해도 안전하다.
    for sql in [
        "UPDATE spend_log SET category = '카페' WHERE category = '커피'",
        "UPDATE spend_rule SET category = '카페' WHERE category = '커피'",
        "UPDATE spend_baseline SET category = '카페' WHERE category = '커피'",
        "DELETE FROM spend_limit WHERE category = '커피' AND EXISTS (SELECT 1 FROM spend_limit WHERE category = '카페')",
        "UPDATE spend_limit SET category = '카페' WHERE category = '커피'",
    ] {
        query(sql).execute(pool).await.map_err(InternalServerError)?;
    }

    // `기타` → `미분류`(분류 대기). 예전 `기타` 한도는 예비비 한도로 옮긴다(2026-12-09 사용자 결정). 여러 번 실행해도 안전하다.
    for sql in [
        "UPDATE spend_log SET category = '미분류' WHERE category = '기타'",
        "UPDATE spend_rule SET category = '미분류' WHERE category = '기타'",
        "UPDATE spend_baseline SET category = '미분류' WHERE category = '기타'",
        "DELETE FROM spend_limit WHERE category = '기타' AND EXISTS (SELECT 1 FROM spend_limit WHERE category = '예비비')",
        "UPDATE spend_limit SET category = '예비비' WHERE category = '기타'",
    ] {
        query(sql).execute(pool).await.map_err(InternalServerError)?;
    }

    let limits: i64 = query_scalar("SELECT COUNT(*) FROM spend_limit")
        .fetch_one(pool)
        .await
        .map_err(InternalServerError)?;
    if limits == 0 {
        for (category, limit) in SEED_LIMITS {
            query("INSERT OR IGNORE INTO spend_limit (category, monthly_limit) VALUES (?, ?)")
                .bind(category)
                .bind(limit)
                .execute(pool)
                .await
                .map_err(InternalServerError)?;
        }
    }
    let rules: i64 = query_scalar("SELECT COUNT(*) FROM spend_rule")
        .fetch_one(pool)
        .await
        .map_err(InternalServerError)?;
    if rules == 0 {
        for (keyword, category) in SEED_RULES {
            query("INSERT OR IGNORE INTO spend_rule (keyword, category) VALUES (?, ?)")
                .bind(keyword)
                .bind(category)
                .execute(pool)
                .await
                .map_err(InternalServerError)?;
        }
    }

    // 시드 v2: 버전이 낮을 때 한 번만. 규칙은 키워드가 이미 있으면 건드리지 않는다.
    let version: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = 'seed_version'")
        .fetch_optional(pool)
        .await
        .map_err(InternalServerError)?;
    let current = version.and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
    if current < SEED_VERSION {
        if current < 2 {
            for (keyword, category) in SEED_V2_RULES {
                query("INSERT OR IGNORE INTO spend_rule (keyword, category) VALUES (?, ?)")
                    .bind(keyword)
                    .bind(category)
                    .execute(pool)
                    .await
                    .map_err(InternalServerError)?;
            }
            for (category, limit) in SEED_V2_LIMITS {
                query("INSERT OR IGNORE INTO spend_limit (category, monthly_limit) VALUES (?, ?)")
                    .bind(category)
                    .bind(limit)
                    .execute(pool)
                    .await
                    .map_err(InternalServerError)?;
            }
        }
        for (keyword, category) in SEED_V3_RULES {
            query("INSERT OR IGNORE INTO spend_rule (keyword, category) VALUES (?, ?)")
                .bind(keyword)
                .bind(category)
                .execute(pool)
                .await
                .map_err(InternalServerError)?;
        }
        query("INSERT INTO spend_meta (key, value) VALUES ('seed_version', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(SEED_VERSION.to_string())
            .execute(pool)
            .await
            .map_err(InternalServerError)?;
    }
    Ok(())
}

// ───────────────────────── 순수 로직 ─────────────────────────

/// 단축어가 보내는 금액 문자열("5,000원", "₩5000", "5,000.00")에서 원 단위 정수를 꺼낸다.
/// 소수점 이하는 버리고, 숫자가 없거나 0이면 `None`.
pub fn parse_amount(raw: &str) -> Option<i64> {
    let int_part = raw.split('.').next().unwrap_or("");
    let digits: String = int_part.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 12 {
        return None;
    }
    digits.parse::<i64>().ok().filter(|n| *n > 0)
}

/// 취소·환불을 담는 부호 있는 금액. 맨 앞이 `-`(또는 `−`·`–`)면 음수(취소), 아니면 `parse_amount`와 같다.
/// 예: "-3,000원" → -3000, "3,000원" → 3000. 숫자가 없거나 0이면 `None`.
pub fn parse_signed_amount(raw: &str) -> Option<i64> {
    let trimmed = raw.trim_start();
    let negative = trimmed.starts_with(['-', '−', '–']);
    let magnitude = parse_amount(trimmed)?;
    Some(if negative { -magnitude } else { magnitude })
}

/// 가맹점명에 키워드가 포함(대소문자 무시)되는 규칙 중 **가장 긴 키워드**의 카테고리. 없으면 `기타`.
/// 길이가 같으면 먼저 등록된(앞선) 규칙.
pub fn classify(merchant: &str, rules: &[(String, String)]) -> String {
    let haystack = merchant.to_lowercase();
    let mut best: Option<(&str, usize)> = None;
    for (keyword, category) in rules {
        let needle = keyword.trim().to_lowercase();
        if needle.is_empty() || !haystack.contains(&needle) {
            continue;
        }
        let len = needle.chars().count();
        if best.map_or(true, |(_, best_len)| len > best_len) {
            best = Some((category.as_str(), len));
        }
    }
    best.map_or_else(|| DEFAULT_CATEGORY.to_string(), |(c, _)| c.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    /// 한도의 80% 이상.
    Warn,
    /// 한도 이상.
    Over,
}

/// 누적이 한도의 몇 %인지에 따른 단계. 정수로만 비교한다(부동소수 오차 없음).
pub fn level(total: i64, limit: i64) -> Level {
    if limit <= 0 {
        Level::Normal
    } else if total >= limit {
        Level::Over
    } else if total.saturating_mul(100) >= limit.saturating_mul(WARN_PERCENT) {
        Level::Warn
    } else {
        Level::Normal
    }
}

/// 정수 퍼센트(내림). 한도가 없으면 0.
pub fn percent(total: i64, limit: i64) -> i64 {
    if limit <= 0 {
        0
    } else {
        total.saturating_mul(100) / limit
    }
}

/// 12345 → "12,345".
pub fn format_won(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

fn short_merchant(merchant: &str) -> String {
    let merchant = merchant.trim();
    if merchant.chars().count() > MERCHANT_MAX_CHARS {
        let cut: String = merchant.chars().take(MERCHANT_MAX_CHARS).collect();
        format!("{cut}…")
    } else {
        merchant.to_string()
    }
}

pub struct AlertInput<'a> {
    pub category: &'a str,
    pub amount: i64,
    pub merchant: &'a str,
    pub month_total: i64,
    /// 이 카테고리의 월 한도. 정해 두지 않았으면 `None`.
    pub month_limit: Option<i64>,
    pub week_total: i64,
    /// 퍼센트 예산이면 true: `month_total`은 계획의 보는 기간 합계이고 문구가 "이번 기간"이 된다.
    /// 돈 계획이 있으면 지금 남은 돈·안전하게 쓸 수 있는 돈. 없으면 `None`(그 줄을 뺀다).
    pub balance: Option<Balance>,
    /// 필수 보호 + 재량 한 숫자로 계산한 쓸 수 있는 돈. 재량 한 숫자가 정해져 있을 때만 쓴다(없으면 `None` — 예전 문구).
    pub spendable: Option<&'a Spendable>,
}

/// 알림 문구. 한도 80% 이상이면 `⚠️ 한도 임박`, 한도 이상이면 `🚨 한도 초과!`를 붙인다.
/// 재량 한 숫자가 정해져 있으면 재량 결제는 그 숫자로 비교하고("재량 12,000원 / 150,000원"), 쓸 수 있는 돈과 하루 한도를 싣는다.
pub fn build_message(input: &AlertInput) -> String {
    let flex = input.spendable.filter(|s| s.flex_budget.is_some() && !is_essential(input.category));
    let lvl = match flex {
        Some(sp) => level(sp.flex_spent, sp.flex_budget.unwrap_or(0)),
        None => input.month_limit.map_or(Level::Normal, |l| level(input.month_total, l)),
    };
    let eating_essential = input.spendable.is_some_and(|s| s.cash_free < 0);
    let prefix = if input.amount < 0 {
        "↩️ 취소 " // 취소·환불은 한도 경고 대신 취소로 표시한다
    } else if flex.is_some() && eating_essential {
        "🚨 필수 몫을 쓰는 중! "
    } else {
        match (flex.is_some(), lvl) {
            (true, Level::Over) => "🚨 재량 초과! ",
            (true, Level::Warn) => "⚠️ 재량 임박 ",
            (false, Level::Over) => "🚨 한도 초과! ",
            (false, Level::Warn) => "⚠️ 한도 임박 ",
            (_, Level::Normal) => "",
        }
    };
    let span = "이번 달";
    let month_line = match flex {
        Some(sp) => {
            let f = sp.flex_budget.unwrap_or(0);
            format!("재량 {}원 / {}원 ({}%)", format_won(sp.flex_spent), format_won(f), percent(sp.flex_spent, f))
        }
        None => match input.month_limit {
            Some(limit) => format!("{span} {}원 / {}원 ({}%)", format_won(input.month_total), format_won(limit), percent(input.month_total, limit)),
            None => format!("{span} {}원 (한도 없음)", format_won(input.month_total)),
        },
    };
    let balance_line = match (input.balance, input.spendable.filter(|s| s.flex_budget.is_some())) {
        (Some(b), Some(sp)) => format!("\n남은 돈 {}원 · 쓸 수 있는 돈 {}원 (하루 {}원)", format_won(b.now), format_won(sp.spendable), format_won(sp.per_day)),
        (Some(b), None) => format!("\n남은 돈 {}원 · 안전하게 쓸 수 있는 돈 {}원", format_won(b.now), format_won(b.safe)),
        _ => String::new(),
    };
    format!(
        "{prefix}{} {}원 ({}){balance_line}\n{month_line}\n이번 주 전체 {}원",
        input.category,
        format_won(input.amount),
        short_merchant(input.merchant),
        format_won(input.week_total),
    )
}

fn kst() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("valid offset")
}

fn utc_text(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn kst_midnight_utc(date: NaiveDate) -> DateTime<Utc> {
    kst()
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight"))
        .single()
        .expect("fixed offset has no gaps")
        .with_timezone(&Utc)
}

/// `now`가 속한 KST 월의 `[시작, 다음 달 시작)`을 저장 형식(UTC 문자열)으로.
pub fn month_bounds(now: DateTime<Utc>) -> (String, String) {
    let local = now.with_timezone(&kst()).date_naive();
    let start = NaiveDate::from_ymd_opt(local.year(), local.month(), 1).expect("first of month");
    let next = if local.month() == 12 {
        NaiveDate::from_ymd_opt(local.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(local.year(), local.month() + 1, 1)
    }
    .expect("first of next month");
    (utc_text(kst_midnight_utc(start)), utc_text(kst_midnight_utc(next)))
}

/// `now`가 속한 KST 주(월요일 시작)의 `[시작, 다음 주 시작)`.
pub fn week_bounds(now: DateTime<Utc>) -> (String, String) {
    let local = now.with_timezone(&kst()).date_naive();
    let start = local - chrono::Days::new(local.weekday().num_days_from_monday() as u64);
    let next = start + chrono::Days::new(7);
    (utc_text(kst_midnight_utc(start)), utc_text(kst_midnight_utc(next)))
}

// ───────────────────────── DB ─────────────────────────

pub async fn load_rules(pool: &SqlitePool) -> sqlx::Result<Vec<(String, String)>> {
    query_as("SELECT keyword, category FROM spend_rule ORDER BY rule_id")
        .fetch_all(pool)
        .await
}

pub async fn insert_spend(
    pool: &SqlitePool,
    at: DateTime<Utc>,
    merchant: &str,
    amount: i64,
    card: &str,
    category: &str,
) -> sqlx::Result<i64> {
    let result = query(
        "INSERT INTO spend_log (spent_at, merchant, amount, card, category) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(utc_text(at))
    .bind(merchant)
    .bind(amount)
    .bind(card)
    .bind(category)
    .execute(pool)
    .await?;
    Ok(result.last_insert_rowid())
}

pub async fn month_total(pool: &SqlitePool, now: DateTime<Utc>, category: &str) -> sqlx::Result<i64> {
    let (from, to) = month_bounds(now);
    query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM spend_log WHERE category = ? AND spent_at >= ? AND spent_at < ?",
    )
    .bind(category)
    .bind(from)
    .bind(to)
    .fetch_one(pool)
    .await
}

/// `[from, to)`(저장 형식 UTC) 전체 지출 합계.
async fn total_between(pool: &SqlitePool, from: &str, to: &str) -> sqlx::Result<i64> {
    query_scalar("SELECT COALESCE(SUM(amount), 0) FROM spend_log WHERE spent_at >= ? AND spent_at < ?")
        .bind(from)
        .bind(to)
        .fetch_one(pool)
        .await
}

pub async fn week_total(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<i64> {
    let (from, to) = week_bounds(now);
    query_scalar("SELECT COALESCE(SUM(amount), 0) FROM spend_log WHERE spent_at >= ? AND spent_at < ?")
        .bind(from)
        .bind(to)
        .fetch_one(pool)
        .await
}

/// 카테고리의 고정 금액 월 한도(원). 한도가 없으면 `None`. 예산은 고정 금액으로만 정한다.
pub async fn month_limit(pool: &SqlitePool, category: &str) -> sqlx::Result<Option<i64>> {
    query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = ?")
        .bind(category)
        .fetch_optional(pool)
        .await
}

// ───────────────────────── 기록(HTTP·MCP 공용) ─────────────────────────

/// 같은 가맹점·금액이 이 시간(분) 안에 이미 있으면 중복 후보로 본다.
pub const DUPLICATE_WINDOW_MINUTES: i64 = 10;
/// 카카오페이 알림 단축어가 쓰는 카드 이름(카카오뱅크 체크카드 알림보다 우선한다).
pub const KAKAOPAY_CARD: &str = "카카오페이";
/// 지금보다 이만큼(분) 넘게 미래인 결제 시각은 받지 않는다(시계 오차 여유).
const FUTURE_TOLERANCE_MINUTES: i64 = 5;

/// 사람이 입력한 결제 시각을 읽는다. RFC3339(오프셋 포함)이거나, 오프셋이 없으면 한국 시간으로 본다:
/// `YYYY-MM-DD HH:MM[:SS]`, `YYYY-MM-DDTHH:MM[:SS]`, `YYYY-MM-DD`(그날 12:00).
pub fn parse_spent_at(raw: &str) -> Option<DateTime<Utc>> {
    let raw = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc));
    }
    let naive = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|f| chrono::NaiveDateTime::parse_from_str(raw, f).ok())
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(12, 0, 0))
        })?;
    kst().from_local_datetime(&naive).single().map(|dt| dt.with_timezone(&Utc))
}

/// 저장 형식(UTC)의 시각 문자열을 한국 시간 `YYYY-MM-DD HH:MM`으로.
pub fn kst_text(stored: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(stored, "%Y-%m-%d %H:%M:%S")
        .map(|n| {
            Utc.from_utc_datetime(&n)
                .with_timezone(&kst())
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| stored.to_string())
}

pub struct NewSpend<'a> {
    pub merchant: &'a str,
    pub amount: i64,
    pub card: &'a str,
    pub spent_at: DateTime<Utc>,
    /// 텔레그램으로 알릴지.
    pub notify: bool,
    /// true면 같은 가맹점·금액의 최근 기록이 있을 때 저장하지 않고 `Outcome::Duplicate`를 돌려준다.
    pub check_duplicate: bool,
}

pub struct Recorded {
    pub spend_id: i64,
    pub category: String,
    pub amount: i64,
    pub month_total: i64,
    pub month_limit: Option<i64>,
    pub week_total: i64,
    pub level: Level,
    pub message: String,
    pub notified: bool,
}

pub struct Duplicate {
    pub spend_id: i64,
    pub spent_at: String,
    pub merchant: String,
    pub amount: i64,
}

pub enum Outcome {
    Recorded(Recorded),
    Duplicate(Duplicate),
}

/// 결제 1건을 분류·저장하고, 그 결제 시각이 속한 달·주의 누적을 한도와 비교한 알림 문구를 만든다.
/// 텔레그램 전송 실패는 오류가 아니라 `notified: false`다(이미 저장됐다).
pub async fn record(
    pool: &SqlitePool,
    telegram: Option<&Telegram>,
    new: NewSpend<'_>,
) -> sqlx::Result<Outcome> {
    if new.check_duplicate {
        let from = utc_text(new.spent_at - chrono::Duration::minutes(DUPLICATE_WINDOW_MINUTES));
        let to = utc_text(new.spent_at + chrono::Duration::minutes(DUPLICATE_WINDOW_MINUTES));
        let found: Option<(i64, String, String, i64)> = query_as(
            "SELECT spend_id, spent_at, merchant, amount FROM spend_log
             WHERE amount = ? AND lower(merchant) = lower(?) AND spent_at >= ? AND spent_at <= ?
             ORDER BY spend_id DESC LIMIT 1",
        )
        .bind(new.amount)
        .bind(new.merchant)
        .bind(from)
        .bind(to)
        .fetch_optional(pool)
        .await?;
        if let Some((spend_id, spent_at, merchant, amount)) = found {
            return Ok(Outcome::Duplicate(Duplicate {
                spend_id,
                spent_at: kst_text(&spent_at),
                merchant,
                amount,
            }));
        }
    }

    // 카카오페이 알림이 우선이다: 같은 결제를 카카오뱅크 체크카드 알림이 먼저 적었으면 그 줄을 지우고 카카오페이 기록으로 대신한다.
    if new.card == KAKAOPAY_CARD {
        let from = utc_text(new.spent_at - chrono::Duration::minutes(3));
        let to = utc_text(new.spent_at + chrono::Duration::minutes(3));
        query("DELETE FROM spend_log WHERE amount = ? AND card LIKE '카카오뱅크 체크카드%' AND spent_at >= ? AND spent_at <= ?")
            .bind(new.amount)
            .bind(from)
            .bind(to)
            .execute(pool)
            .await?;
    }

    let rules = load_rules(pool).await?;
    let category = classify(new.merchant, &rules);
    let spend_id =
        insert_spend(pool, new.spent_at, new.merchant, new.amount, new.card, &category).await?;

    let month_total = month_total(pool, new.spent_at, &category).await?;
    let week_total = week_total(pool, new.spent_at).await?;
    let month_limit = month_limit(pool, &category).await?;
    let balance = balance_snapshot(pool, Utc::now()).await.unwrap_or(None);
    let spendable_view = spendable(pool, Utc::now()).await.unwrap_or(None);
    let message = build_message(&AlertInput {
        category: &category,
        amount: new.amount,
        merchant: new.merchant,
        month_total,
        month_limit,
        week_total,
        balance,
        spendable: spendable_view.as_ref(),
    });
    let level = match spendable_view.as_ref().filter(|s| s.flex_budget.is_some() && !is_essential(&category)) {
        Some(sp) => level(sp.flex_spent, sp.flex_budget.unwrap_or(0)),
        None => month_limit.map_or(Level::Normal, |l| level(month_total, l)),
    };
    let notified = match (telegram, new.notify) {
        (Some(telegram), true) => match telegram.send(&message).await {
            Ok(()) => true,
            Err(reason) => {
                eprintln!("[spend] 텔레그램 전송 실패: {reason}");
                false
            }
        },
        _ => false,
    };
    Ok(Outcome::Recorded(Recorded {
        spend_id,
        category,
        amount: new.amount,
        month_total,
        month_limit,
        week_total,
        level,
        message,
        notified,
    }))
}

/// 결제 시각이 지금보다 한참 미래인지.
pub fn is_in_future(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    at > now + chrono::Duration::minutes(FUTURE_TOLERANCE_MINUTES)
}

#[derive(Debug, sqlx::FromRow)]
pub struct SpendRow {
    pub spend_id: i64,
    pub spent_at: String,
    pub merchant: String,
    pub amount: i64,
    pub card: String,
    pub category: String,
}

/// 최근 결제(최신순). `query`가 있으면 가맹점명에 그 글자가 든 것만.
pub async fn recent(pool: &SqlitePool, limit: i64, query_text: Option<&str>) -> sqlx::Result<Vec<SpendRow>> {
    let like = format!("%{}%", query_text.unwrap_or("").replace('%', "\\%").replace('_', "\\_"));
    sqlx::query_as(
        "SELECT spend_id, spent_at, merchant, amount, card, category FROM spend_log
         WHERE merchant LIKE ? ESCAPE '\\' ORDER BY spent_at DESC, spend_id DESC LIMIT ?",
    )
    .bind(like)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn find(pool: &SqlitePool, spend_id: i64) -> sqlx::Result<Option<SpendRow>> {
    sqlx::query_as(
        "SELECT spend_id, spent_at, merchant, amount, card, category FROM spend_log WHERE spend_id = ?",
    )
    .bind(spend_id)
    .fetch_optional(pool)
    .await
}

pub async fn delete(pool: &SqlitePool, spend_id: i64) -> sqlx::Result<bool> {
    let result = query("DELETE FROM spend_log WHERE spend_id = ?")
        .bind(spend_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub struct CategoryRow {
    pub category: String,
    pub month_total: i64,
    pub month_limit: Option<i64>,
    pub percent: Option<i64>,
    pub level: Level,
}

/// `now`가 속한 달의 카테고리별 누적(한도 있는 카테고리 먼저, 한도 없이 쓴 카테고리는 뒤에)과 이번 주 합계.
pub async fn summary(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<(Vec<CategoryRow>, i64)> {
    let (from, to) = month_bounds(now);
    let limits = all_limits(pool).await?;
    let totals: Vec<(String, i64)> = query_as(
        "SELECT category, SUM(amount) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY category",
    )
    .bind(&from)
    .bind(&to)
    .fetch_all(pool)
    .await?;
    let total_of = |category: &str| totals.iter().find(|(c, _)| c == category).map_or(0, |(_, t)| *t);

    let mut rows: Vec<CategoryRow> = Vec::new();
    for (category, amount) in limits.iter().filter(|(c, _)| c != RESERVE_CATEGORY) {
        let total = total_of(category);
        rows.push(CategoryRow {
            category: category.clone(),
            month_total: total,
            month_limit: Some(*amount),
            percent: Some(percent(total, *amount)),
            level: level(total, *amount),
        });
    }
    for (category, total) in &totals {
        if !limits.iter().any(|(c, _)| c == category) {
            rows.push(CategoryRow { category: category.clone(), month_total: *total, month_limit: None, percent: None, level: Level::Normal });
        }
    }
    Ok((rows, week_total(pool, now).await?))
}

// ───────────────────────── 대시보드용 조회·계획 ─────────────────────────

/// `YYYY-MM-DD`(한국 날짜)의 00:00 KST를 저장 형식(UTC 문자열)으로. 형식이 틀리면 `None`.
pub fn kst_day_start_utc(date: &str) -> Option<String> {
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(utc_text(kst_midnight_utc(day)))
}

/// 저장 형식(UTC)을 `2026-12-07T15:43:00+09:00`(KST 오프셋 ISO)로.
pub fn kst_iso(stored: &str) -> String {
    NaiveDateTime::parse_from_str(stored, "%Y-%m-%d %H:%M:%S")
        .map(|n| Utc.from_utc_datetime(&n).with_timezone(&kst()).format("%Y-%m-%dT%H:%M:%S+09:00").to_string())
        .unwrap_or_else(|_| stored.to_string())
}

/// `[from, to)`(한국 날짜) 안의 결제를 최신순으로. 상한은 호출하는 쪽이 정한다.
pub async fn list_range(pool: &SqlitePool, from_utc: &str, to_utc: &str, limit: i64) -> sqlx::Result<Vec<SpendRow>> {
    sqlx::query_as(
        "SELECT spend_id, spent_at, merchant, amount, card, category FROM spend_log
         WHERE spent_at >= ? AND spent_at < ? ORDER BY spent_at DESC, spend_id DESC LIMIT ?",
    )
    .bind(from_utc)
    .bind(to_utc)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// 이번 달 예비비 현황. 사용액 = 한도가 있는 카테고리가 한도를 넘긴 만큼의 합 + 미분류 지출(0 미만은 0).
pub struct ReserveStatus {
    pub limit: i64,
    pub used: i64,
    /// 한도 − 사용(마이너스면 예비비를 넘겨 쓴 것)
    pub remaining: i64,
    /// 예비비로 충당한 내역(카테고리, 금액), 큰 순
    pub uses: Vec<(String, i64)>,
}

/// 예비비 한도가 없으면 `None`.
pub async fn reserve_status(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<Option<ReserveStatus>> {
    let Some(limit) = month_limit(pool, RESERVE_CATEGORY).await? else { return Ok(None) };
    let mut uses = Vec::new();
    for (category, cap) in all_limits(pool).await? {
        if category == RESERVE_CATEGORY || category == DEFAULT_CATEGORY {
            continue;
        }
        let over = month_total(pool, now, &category).await? - cap;
        if over > 0 {
            uses.push((category, over));
        }
    }
    let unsorted = month_total(pool, now, DEFAULT_CATEGORY).await?;
    if unsorted > 0 {
        uses.push((DEFAULT_CATEGORY.to_string(), unsorted));
    }
    uses.sort_by(|a, b| b.1.cmp(&a.1));
    let used: i64 = uses.iter().map(|u| u.1).sum();
    Ok(Some(ReserveStatus { limit, used, remaining: limit - used, uses }))
}

/// 카테고리 월 한도 전부(등록 순서).
pub async fn all_limits(pool: &SqlitePool) -> sqlx::Result<Vec<(String, i64)>> {
    query_as("SELECT category, monthly_limit FROM spend_limit ORDER BY rowid").fetch_all(pool).await
}

const PLAN_KEY: &str = "plan";

/// 대시보드가 쓰는 돈 계획(JSON 문자열). 금액은 코드가 아니라 DB(`spend_meta`)에만 둔다.
pub async fn plan_json(pool: &SqlitePool) -> sqlx::Result<Option<String>> {
    query_scalar("SELECT value FROM spend_meta WHERE key = ?").bind(PLAN_KEY).fetch_optional(pool).await
}

/// 종료일(`period_end`)이 한국 시간 오늘보다 앞이면 ① 목표 잔액(`allowance_target`)을 0(끔)으로 되돌리고 ② 보는 기간을 오늘이 속한 월급 주기로 옮긴다. 바꿨으면 true.
/// 기간 이동은 `balance_at`(잔액을 센 시각)이 있을 때만 한다 — 없으면 `kept`가 "기간 시작 때 가진 돈"이라 기간을 옮기면 뜻이 달라진다.
/// 계획을 읽을 때마다, 그리고 주기 작업이 돌 때마다 부른다 — 대시보드를 열지 않아도 종료일 다음 날에는 꺼지고 새 기간으로 넘어간다.
pub async fn expire_target(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<bool> {
    let Some(json) = plan_json(pool).await? else { return Ok(false) };
    let today = now.with_timezone(&kst()).date_naive();
    let Ok(mut plan) = serde_json::from_str::<serde_json::Value>(&json) else { return Ok(false) };
    let ended = plan.get("period_end").and_then(|v| v.as_str()).and_then(ymd).is_some_and(|end| end < today);
    if !ended {
        return Ok(false);
    }
    let mut changed = false;
    if plan.get("allowance_target").and_then(|v| v.as_i64()).unwrap_or(0) > 0 {
        plan["allowance_target"] = serde_json::json!(0);
        changed = true;
        audit(pool, "시스템", "목표 잔액 끔", "기간 종료일이 지나 목표 잔액을 껐어요").await;
    }
    let has_balance_at = plan.get("balance_at").and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty());
    if has_balance_at && plan.get("period_start").and_then(|v| v.as_str()).is_some() {
        let start_day = plan.get("cycle_start_day").and_then(|v| v.as_i64()).unwrap_or(10);
        let (start, next) = cycle_of(today, start_day);
        let end = next - chrono::Duration::days(1);
        plan["period_start"] = serde_json::json!(start.to_string());
        plan["period_end"] = serde_json::json!(end.to_string());
        changed = true;
        audit(pool, "시스템", "기간 자동 이동", &format!("{start} ~ {end}")).await;
    }
    if changed {
        set_plan_json(pool, &plan.to_string()).await?;
    }
    Ok(changed)
}

pub async fn set_plan_json(pool: &SqlitePool, json: &str) -> sqlx::Result<()> {
    query("INSERT INTO spend_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(PLAN_KEY)
        .bind(json)
        .execute(pool)
        .await?;
    Ok(())
}

// ───────────────────────── 한도·규칙 편집 ─────────────────────────

pub const CATEGORY_MAX_CHARS: usize = 20;
pub const KEYWORD_MAX_CHARS: usize = 30;
pub const MAX_MONTHLY_LIMIT: i64 = 100_000_000;

/// 카테고리 예산(고정 금액)을 정한다. `monthly_limit`가 없으면 한도를 없앤다(→ "한도 없음"). 이전 한도를 돌려준다.
pub async fn set_limit(pool: &SqlitePool, category: &str, monthly_limit: Option<i64>) -> sqlx::Result<Option<i64>> {
    let before = month_limit(pool, category).await?;
    match monthly_limit {
        Some(limit) => {
            query(
                "INSERT INTO spend_limit (category, monthly_limit) VALUES (?, ?)
                 ON CONFLICT(category) DO UPDATE SET monthly_limit = excluded.monthly_limit",
            )
            .bind(category)
            .bind(limit)
            .execute(pool)
            .await?;
        }
        None => {
            query("DELETE FROM spend_limit WHERE category = ?").bind(category).execute(pool).await?;
        }
    }
    Ok(before)
}

/// 분류 규칙을 더하거나 같은 키워드의 카테고리를 바꾼다. 이전 카테고리(있었다면)를 돌려준다.
pub async fn upsert_rule(pool: &SqlitePool, keyword: &str, category: &str) -> sqlx::Result<Option<String>> {
    let before: Option<String> = query_scalar("SELECT category FROM spend_rule WHERE keyword = ?")
        .bind(keyword)
        .fetch_optional(pool)
        .await?;
    query(
        "INSERT INTO spend_rule (keyword, category) VALUES (?, ?)
         ON CONFLICT(keyword) DO UPDATE SET category = excluded.category",
    )
    .bind(keyword)
    .bind(category)
    .execute(pool)
    .await?;
    Ok(before)
}

// ───────────────────────── 변경 기록(감사 로그) ─────────────────────────

pub const AUDIT_SUMMARY_MAX_CHARS: usize = 200;

/// 누가 했는지 사람이 읽게: API 키면 `키:<이름>`, 로그인이면 `계정:<아이디>`.
pub async fn actor_label(pool: &SqlitePool, user_id: &str, api_key_id: Option<i64>) -> String {
    if let Some(id) = api_key_id {
        let name: Option<String> = query_scalar("SELECT name FROM api_keys WHERE api_key_id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
        if let Some(name) = name {
            return format!("키:{name}");
        }
    }
    format!("계정:{user_id}")
}

/// 변경 한 건을 남긴다. 기록 실패가 본 작업을 막지 않게 오류는 삼킨다(로그만).
pub async fn audit(pool: &SqlitePool, actor: &str, action: &str, summary: &str) {
    let summary: String = summary.chars().take(AUDIT_SUMMARY_MAX_CHARS).collect();
    if let Err(err) = query("INSERT INTO spend_audit (actor, action, summary) VALUES (?, ?, ?)")
        .bind(actor)
        .bind(action)
        .bind(summary)
        .execute(pool)
        .await
    {
        eprintln!("spend_audit 기록 실패: {err}");
    }
}

#[derive(Debug, Clone)]
pub struct AuditRow {
    pub audit_id: i64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub summary: String,
}

pub async fn list_audit(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<AuditRow>> {
    let rows: Vec<(i64, String, String, String, String)> = sqlx::query_as(
        "SELECT audit_id, at, actor, action, summary FROM spend_audit ORDER BY audit_id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(audit_id, at, actor, action, summary)| AuditRow { audit_id, at, actor, action, summary })
        .collect())
}

// ───────────────────────── 지금 남은 돈(알림용) ─────────────────────────
// 화면(tyange-money `lib/aggregate.ts`의 balanceSeries·lowPoint)과 같은 계산이다. 둘이 어긋나지 않게 함께 고친다.

#[derive(serde::Deserialize)]
struct PlanLite {
    #[serde(default)]
    cycle_start_day: i64,
    #[serde(default)]
    kept: i64,
    #[serde(default)]
    items: Vec<PlanItemLite>,
    period_start: Option<String>,
    period_end: Option<String>,
    balance_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct PlanItemLite {
    date: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    amount: i64,
    #[serde(default)]
    kind: String,
    repeat: Option<String>,
    /// 출납 체크 대상(납부 확인으로 "예정 지출"에서 "나간 돈"으로 옮긴다).
    checklist: Option<bool>,
}

/// 알림에 싣는 두 금액. 음수일 수 있다(예정 지출이 잔액을 넘을 때).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Balance {
    /// 오늘 끝까지 반영한 남은 돈
    pub now: i64,
    /// 오늘부터 기간 끝까지 예상 잔액의 최저점(안전하게 쓸 수 있는 돈)
    pub safe: i64,
}

fn ymd(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().filter(|_| s.len() == 10)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    let next = if m == 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { NaiveDate::from_ymd_opt(y, m + 1, 1) };
    next.and_then(|n| n.pred_opt()).map_or(28, |d| d.day())
}

/// 월급일 기준 주기(`[start, end)`). 일정에 기간이 없을 때만 쓴다.
pub fn cycle_of(today: NaiveDate, start_day: i64) -> (NaiveDate, NaiveDate) {
    let d = start_day.clamp(1, 28) as u32;
    let (y, m) = if today.day() >= d {
        (today.year(), today.month())
    } else if today.month() == 1 {
        (today.year() - 1, 12)
    } else {
        (today.year(), today.month() - 1)
    };
    let start = NaiveDate::from_ymd_opt(y, m, d).expect("day 1..=28");
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (start, NaiveDate::from_ymd_opt(ny, nm, d).expect("day 1..=28"))
}

/// 일정 한 회차. 체크 대상이면 `key`(`제목|일정 날짜`, 출납 체크리스트의 회차 키와 같다)가 있다.
struct Occ {
    date: NaiveDate,
    amount: i64,
    key: Option<String>,
}

/// 일정을 `[from, to)` 안의 (날짜, 부호 있는 금액)으로 펼친다. 매월 반복은 짧은 달에 말일로 당긴다.
fn occurrences_lite(items: &[PlanItemLite], from: NaiveDate, to: NaiveDate) -> Vec<(NaiveDate, i64)> {
    occurrences_keyed(items, from, to).into_iter().map(|o| (o.date, o.amount)).collect()
}

fn occurrences_keyed(items: &[PlanItemLite], from: NaiveDate, to: NaiveDate) -> Vec<Occ> {
    let mut out = Vec::new();
    for item in items {
        let Some(first) = ymd(&item.date) else { continue };
        let amount = match item.kind.as_str() {
            "expense" => -item.amount.abs(),
            "income" => item.amount.abs(),
            _ => 0,
        };
        let checked = item.checklist == Some(true) && amount != 0;
        let key = |d: NaiveDate| checked.then(|| format!("{}|{}", item.title, d));
        if item.repeat.as_deref() != Some("monthly") {
            if first >= from && first < to {
                out.push(Occ { date: first, amount, key: key(first) });
            }
            continue;
        }
        let (mut y, mut m) = (first.year(), first.month());
        for _ in 0..600 {
            let day = first.day().min(days_in_month(y, m));
            let Some(date) = NaiveDate::from_ymd_opt(y, m, day) else { break };
            if date >= to {
                break;
            }
            if date >= from && date >= first {
                out.push(Occ { date, amount, key: key(date) });
            }
            if m == 12 { y += 1; m = 1 } else { m += 1 }
        }
    }
    out
}

const FLEX_KEY: &str = "flex_budget";

/// 재량 한 숫자(월 예산, 돈 주기 기준). 정해 두지 않았으면 `None`.
pub async fn flex_budget(pool: &SqlitePool) -> sqlx::Result<Option<i64>> {
    let raw: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = ?").bind(FLEX_KEY).fetch_optional(pool).await?;
    Ok(raw.and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0))
}

/// 재량 한 숫자를 정한다. `None`이면 없앤다. 이전 값을 돌려준다.
pub async fn set_flex_budget(pool: &SqlitePool, value: Option<i64>) -> sqlx::Result<Option<i64>> {
    let before = flex_budget(pool).await?;
    match value {
        Some(v) => {
            query("INSERT INTO spend_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
                .bind(FLEX_KEY)
                .bind(v.to_string())
                .execute(pool)
                .await?;
        }
        None => {
            query("DELETE FROM spend_meta WHERE key = ?").bind(FLEX_KEY).execute(pool).await?;
        }
    }
    Ok(before)
}

/// 필수 카테고리 하나의 이번 주기 현황.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EssentialUse {
    pub category: String,
    pub limit: i64,
    pub spent: i64,
    /// 남은 한도(0 미만은 0 — 넘겨 쓴 만큼을 다른 데서 메우지 않는다)
    pub left: i64,
}

/// "쓸 수 있는 돈" 계산 결과.
/// 쓸 수 있는 돈 = min(안전 잔액 − 필수 남은 한도, 재량 남은 한도). 재량 한 숫자가 없으면 앞의 값만.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spendable {
    pub flex_budget: Option<i64>,
    /// 이번 주기에 쓴 재량(필수가 아닌 모든 카테고리, 취소·환불 포함)
    pub flex_spent: i64,
    pub flex_left: Option<i64>,
    pub essential: Vec<EssentialUse>,
    pub essential_left: i64,
    /// 오늘부터 기간 끝까지 예상 잔액의 최저점(`Balance::safe`)
    pub safe: i64,
    /// 안전 잔액에서 필수 남은 한도를 뺀 값 — 마이너스면 이미 필수 몫을 건드리고 있다.
    pub cash_free: i64,
    pub spendable: i64,
    pub days_left: i64,
    /// 하루 재량 한도(쓸 수 있는 돈 ÷ 남은 일수, 0 미만은 0)
    pub per_day: i64,
}

/// 순수 계산. `limits`는 카테고리 월 한도 전부, `period_spent`는 이번 주기의 카테고리별 합계(취소·환불은 음수로 합쳐진다).
pub fn spendable_from(view: &PlanView, today: NaiveDate, limits: &[(String, i64)], flex: Option<i64>, period_spent: &[(String, i64)]) -> Spendable {
    let spent_of = |c: &str| period_spent.iter().find(|(k, _)| k == c).map_or(0, |(_, v)| *v);
    let essential: Vec<EssentialUse> = limits
        .iter()
        .filter(|(c, _)| is_essential(c))
        .map(|(c, l)| {
            let spent = spent_of(c);
            EssentialUse { category: c.clone(), limit: *l, spent, left: (*l - spent).max(0) }
        })
        .collect();
    let essential_left: i64 = essential.iter().map(|e| e.left).sum();
    let flex_spent: i64 = period_spent.iter().filter(|(c, _)| !is_essential(c)).map(|(_, v)| *v).sum();
    let flex_left = flex.map(|f| (f - flex_spent).max(0));
    let cash_free = view.balance.safe - essential_left;
    let spendable = flex_left.map_or(cash_free, |f| cash_free.min(f));
    let days_left = (view.end - today).num_days().max(1);
    Spendable { flex_budget: flex, flex_spent, flex_left, essential, essential_left, safe: view.balance.safe, cash_free, spendable, days_left, per_day: spendable.max(0) / days_left }
}

/// 지금 쓸 수 있는 돈. 돈 계획이 없으면 `None`.
pub async fn spendable(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<Option<Spendable>> {
    let Some(view) = plan_view(pool, now).await? else { return Ok(None) };
    let from = utc_text(kst_midnight_utc(view.start));
    let to = utc_text(kst_midnight_utc(view.end));
    let period_spent: Vec<(String, i64)> = query_as("SELECT category, SUM(amount) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY category")
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;
    let limits = all_limits(pool).await?;
    let flex = flex_budget(pool).await?;
    Ok(Some(spendable_from(&view, now.with_timezone(&kst()).date_naive(), &limits, flex, &period_spent)))
}

/// `Balance`와 그 계산에 쓴 기간 `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanView {
    pub balance: Balance,
    pub start: NaiveDate,
    pub end: NaiveDate,
}

fn balance_from(plan_json: &str, spends: &[(DateTime<Utc>, i64)], today: NaiveDate) -> Option<Balance> {
    plan_view_from(plan_json, spends, today, &Default::default()).map(|v| v.balance)
}

fn plan_period(plan: &PlanLite, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    Some(match (plan.period_start.as_deref().and_then(ymd), plan.period_end.as_deref().and_then(ymd)) {
        (Some(a), Some(b)) => (a, b.succ_opt()?),
        _ => cycle_of(today, plan.cycle_start_day),
    })
}

/// 순수 계산: 계획(JSON)·결제 목록·오늘·**납부 확인된 회차 키**로 `PlanView`를 구한다. 계획을 못 읽거나 기간이 이미 지났는데 기준 시각이 더 뒤면 `None`.
/// 출납 체크 대상 일정(`checklist: true`인 지출·수입)은 날짜가 아니라 **확인**으로 움직인다:
/// 확인 전에는 날짜가 지났어도 "앞으로 나갈 돈"(내일 이후)으로 두고, 확인하면 "나간 돈"(날짜, 날짜가 아직 안 왔으면 오늘)으로 옮겨 지금 남은 돈에서 빠진다.
/// 어느 쪽이든 기간 끝 예상 잔액은 같다. 체크 대상이 아닌 일정은 예전처럼 날짜가 오면 나간 것으로 본다.
fn plan_view_from(plan_json: &str, spends: &[(DateTime<Utc>, i64)], today: NaiveDate, confirmed: &std::collections::HashSet<String>) -> Option<PlanView> {
    let plan: PlanLite = serde_json::from_str(plan_json).ok()?;
    let (start, end) = plan_period(&plan, today)?;
    let anchor = plan.balance_at.as_deref().and_then(|a| DateTime::parse_from_rfc3339(a).ok());
    let anchor_day = anchor.map(|a| a.with_timezone(&kst()).date_naive());

    let mut paid: std::collections::BTreeMap<NaiveDate, i64> = Default::default();
    for (at, amount) in spends {
        let day = at.with_timezone(&kst()).date_naive();
        if let Some(a) = anchor {
            if *at <= a.with_timezone(&Utc) {
                continue; // 센 시각 이전의 결제는 이미 잔액에 반영됐다
            }
        }
        *paid.entry(day).or_default() += amount;
    }
    let mut planned: std::collections::BTreeMap<NaiveDate, i64> = Default::default();
    let tomorrow = today.succ_opt()?;
    let last_day = end.pred_opt()?;
    for o in occurrences_keyed(&plan.items, start, end) {
        if anchor_day.is_some_and(|a| o.date <= a) {
            continue; // 센 날까지의 일정은 이미 잔액에 반영됐다고 본다
        }
        match &o.key {
            Some(k) if confirmed.contains(k) => {
                let day = o.date.min(today);
                let day = anchor_day.map_or(day, |a| day.max(a));
                *paid.entry(day).or_default() -= o.amount; // 지출(음수)은 쓴 돈이 되고, 수입은 쓴 돈에서 빠진다
            }
            Some(_) => {
                let day = o.date.max(tomorrow).min(last_day);
                *planned.entry(day).or_default() += o.amount;
            }
            None => *planned.entry(o.date).or_default() += o.amount,
        }
    }

    let mut balance = plan.kept;
    let mut series = Vec::new();
    let mut day = start;
    while day < end {
        if anchor_day.is_none_or(|a| day >= a) {
            balance += planned.get(&day).copied().unwrap_or(0) - paid.get(&day).copied().unwrap_or(0);
            series.push((day, balance));
        }
        day = day.succ_opt()?;
    }
    let last = series.last()?;
    let now = series.iter().rev().find(|(d, _)| *d <= today).map_or(plan.kept, |(_, b)| *b);
    let ahead: Vec<_> = series.iter().filter(|(d, _)| *d >= today).collect();
    let safe = if ahead.is_empty() { last.1 } else { ahead.iter().map(|(_, b)| *b).min()? };
    Some(PlanView { balance: Balance { now, safe }, start, end })
}

/// 저장된 돈 계획과 기간 안의 결제로 지금 남은 돈을 구한다. 계획이 없으면 `None`.
pub async fn balance_snapshot(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<Option<Balance>> {
    Ok(plan_view(pool, now).await?.map(|v| v.balance))
}

pub async fn plan_view(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<Option<PlanView>> {
    let Some(json) = plan_json(pool).await? else { return Ok(None) };
    let rows: Vec<(String, i64)> = query_as("SELECT spent_at, amount FROM spend_log WHERE spent_at >= ?")
        .bind(utc_text(now - chrono::Duration::days(450)))
        .fetch_all(pool)
        .await?;
    let spends: Vec<(DateTime<Utc>, i64)> = rows
        .into_iter()
        .filter_map(|(at, amount)| {
            NaiveDateTime::parse_from_str(&at, "%Y-%m-%d %H:%M:%S").ok().map(|n| (Utc.from_utc_datetime(&n), amount))
        })
        .collect();
    let today = now.with_timezone(&kst()).date_naive();
    let confirmed = match serde_json::from_str::<PlanLite>(&json).ok().and_then(|p| plan_period(&p, today)) {
        Some((start, end)) => confirmed_keys(pool, &json, start, end).await?,
        None => Default::default(),
    };
    Ok(plan_view_from(&json, &spends, today, &confirmed))
}

/// 기간 안에서 납부 확인(체크)이 끝난 회차 키. 단순 방식은 체크 한 줄, 2인 승인 방식은 승인자 모두의 승인이 있어야 확인이다(출납 체크리스트와 같은 규칙).
pub async fn confirmed_keys(pool: &SqlitePool, plan_json: &str, start: NaiveDate, end: NaiveDate) -> sqlx::Result<std::collections::HashSet<String>> {
    let occ = checklist_occurrences(plan_json, start - chrono::Duration::days(10), end + chrono::Duration::days(10));
    let keys: Vec<String> = occ.iter().map(|o| o.key.clone()).collect();
    if keys.is_empty() {
        return Ok(Default::default());
    }
    let approvals = check_approvals(pool, &keys).await?;
    if !checklist_dual(pool).await? {
        return Ok(keys.into_iter().filter(|k| approvals.get(k).is_some_and(|g| g.iter().any(|(a, _)| a == SINGLE_CHECK_ACTOR))).collect());
    }
    let approvers = approvers(pool).await?;
    Ok(keys.into_iter().filter(|k| !approvers.is_empty() && approvers.iter().all(|a| approvals.get(k).is_some_and(|g| g.iter().any(|(actor, _)| actor == &a.key)))).collect())
}

// ───────────────────────── 영업일·미리 알림 ─────────────────────────
// 대출 원리금처럼 "표시 날짜가 비영업일이면 다음 영업일에 나가는" 출금을 며칠 전에 텔레그램으로 알린다.
// 일정(`plan.items`)에 `remind_days`(예: [3, 1])와 `bizday`("next" 출금 / "prev" 급여)를 주면 된다. 대시보드 잔액 계산에는 영향이 없다
// (원리금은 다른 계좌에서 나가므로 보통 종류를 `info`(알림)로 둔다).

/// 은행 영업일인가: 평일이고 한국 공휴일이 아니다. 공휴일은 `holiday-kr` crate(한국천문연구원 특일 정보를 내장, 대체공휴일·임시공휴일 포함,
/// 근로자의 날 포함, 주 1회 자동 갱신)를 쓴다. 그 crate가 다루는 범위(`holiday_kr::LAST_YEAR`) 밖의 해는 공휴일을 알 수 없어 **주말만 쉬는 날**로 본다.
pub fn is_business_day(d: NaiveDate) -> bool {
    use chrono::Weekday::{Sat, Sun};
    if matches!(d.weekday(), Sat | Sun) {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (u16::try_from(d.year()), u8::try_from(d.month()), u8::try_from(d.day())) else { return true };
    !holiday_kr::is_holiday(year, month, day).unwrap_or(false)
}

/// 공휴일 데이터가 이 날짜의 해를 다루는가.
pub fn holidays_known(d: NaiveDate) -> bool {
    u16::try_from(d.year()).is_ok_and(holiday_kr::is_covered)
}

/// `next`: 비영업일이면 다음 영업일(출금), `prev`: 이전 영업일(급여). 그 밖의 값이면 그대로.
pub fn shift_business_day(d: NaiveDate, rule: Option<&str>) -> NaiveDate {
    let step = |x: NaiveDate| match rule {
        Some("next") => x.succ_opt(),
        Some("prev") => x.pred_opt(),
        _ => None,
    };
    let mut x = d;
    for _ in 0..20 {
        if is_business_day(x) {
            break;
        }
        match step(x) {
            Some(n) => x = n,
            None => return d,
        }
    }
    x
}

#[derive(serde::Deserialize)]
struct ReminderItem {
    date: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    amount: i64,
    #[serde(default)]
    kind: String,
    repeat: Option<String>,
    remind_days: Option<Vec<i64>>,
    bizday: Option<String>,
    pay_to: Option<String>,
    checklist: Option<bool>,
}

#[derive(serde::Deserialize)]
struct ReminderPlan {
    #[serde(default)]
    items: Vec<ReminderItem>,
}

/// 지금 보내야 할 미리 알림 한 건(같은 일정의 한 회차).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reminder {
    pub title: String,
    pub amount: i64,
    pub kind: String,
    /// 입금해야 할 계좌(`은행명 계좌번호`). 없으면 안내하지 않는다.
    pub pay_to: Option<String>,
    /// 일정에 적힌 날짜
    pub nominal: NaiveDate,
    /// 영업일 보정을 거친 실제 날짜
    pub actual: NaiveDate,
    /// 오늘부터 실제 날짜까지 남은 일수(0이면 오늘)
    pub days_left: i64,
    /// 이번에 처리하는 알림 일수(아직 안 보낸 것)
    pub due: Vec<i64>,
    /// 보냈다고 기록할 키들
    pub keys: Vec<String>,
}

fn nominal_dates(first: NaiveDate, repeat: Option<&str>, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    if repeat != Some("monthly") {
        return if first >= from && first <= to { vec![first] } else { vec![] };
    }
    let mut out = Vec::new();
    let (mut y, mut m) = (first.year(), first.month());
    for _ in 0..600 {
        let day = first.day().min(days_in_month(y, m));
        let Some(date) = NaiveDate::from_ymd_opt(y, m, day) else { break };
        if date > to {
            break;
        }
        if date >= from && date >= first {
            out.push(date);
        }
        if m == 12 { y += 1; m = 1 } else { m += 1 }
    }
    out
}

/// 오늘 보내야 할 미리 알림. 알림 일수 `d`는 "실제 날짜의 d일 전"이고, `d`가 남은 일수보다 크거나 같으면(그날이 오늘이거나 이미 지났으면)
/// 대상이다 — 일정을 늦게 등록했거나 서버가 쉬었어도 아직 안 보낸 알림은 한 번 보낸다. 이미 보낸 것(`is_sent`)과 지난 출금은 뺀다.
pub fn reminders_due(plan_json: &str, today: NaiveDate, is_sent: &dyn Fn(&str) -> bool) -> Vec<Reminder> {
    let Ok(plan) = serde_json::from_str::<ReminderPlan>(plan_json) else { return Vec::new() };
    let mut out = Vec::new();
    for item in &plan.items {
        let mut days: Vec<i64> = item.remind_days.clone().unwrap_or_default().into_iter().filter(|d| (1..=30).contains(d)).collect();
        days.sort_unstable_by(|a, b| b.cmp(a));
        days.dedup();
        let Some(first) = ymd(&item.date).filter(|_| !days.is_empty()) else { continue };
        let from = today - chrono::Duration::days(10);
        let to = today + chrono::Duration::days(45);
        for nominal in nominal_dates(first, item.repeat.as_deref(), from, to) {
            let actual = shift_business_day(nominal, item.bizday.as_deref());
            if actual < today {
                continue;
            }
            let days_left = (actual - today).num_days();
            let (mut due, mut keys) = (Vec::new(), Vec::new());
            for d in &days {
                if *d >= days_left {
                    let key = format!("reminder:{}|{}|{}", item.title, nominal, d);
                    if !is_sent(&key) {
                        due.push(*d);
                        keys.push(key);
                    }
                }
            }
            if !due.is_empty() {
                out.push(Reminder {
                    title: item.title.clone(),
                    amount: item.amount.abs(),
                    kind: item.kind.clone(),
                    pay_to: item.pay_to.clone().filter(|p| !p.trim().is_empty()),
                    nominal,
                    actual,
                    days_left,
                    due,
                    keys,
                });
            }
        }
    }
    out.sort_by(|a, b| a.actual.cmp(&b.actual).then_with(|| a.title.cmp(&b.title)));
    out
}

fn korean_day(d: NaiveDate) -> String {
    let w = ["월", "화", "수", "목", "금", "토", "일"][d.weekday().num_days_from_monday() as usize];
    format!("{}/{}({})", d.month(), d.day(), w)
}

/// 입금 권장액에 더하는 여유. 이자가 달의 일수에 따라 조금씩 달라서(28~31일) 출금액이 모자라지 않게 한다.
const DEPOSIT_MARGIN: i64 = 10_000;

/// 출금액 + 여유를 천 원 단위로 올린 입금 권장액.
pub fn deposit_amount(amount: i64) -> i64 {
    (amount + DEPOSIT_MARGIN + 999) / 1000 * 1000
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// 여러 건을 한 메시지로 묶는다. 텔레그램 HTML 형식이다 — 계좌번호·금액은 `<code>`라 탭하면 복사된다.
pub fn reminder_message(list: &[Reminder]) -> String {
    let mut lines = vec!["🔔 곧 있을 입출금 안내".to_string(), String::new()];
    for r in list {
        let verb = if r.kind == "income" { "입금" } else { "출금" };
        let shifted = if r.actual != r.nominal { format!(" · 표시 {}에서 영업일로 밀림", korean_day(r.nominal)) } else { String::new() };
        lines.push(html_escape(&format!("• {} {} {}원 {verb}{shifted}", korean_day(r.actual), r.title, format_won(r.amount))));
        if let Some(pay_to) = &r.pay_to {
            let (bank, number) = match pay_to.trim().split_once(char::is_whitespace) {
                Some((b, n)) => (b.trim(), n.trim()),
                None => ("", pay_to.trim()),
            };
            lines.push(format!("  입금 계좌 {}", html_escape(bank)).trim_end().to_string());
            lines.push(format!("  <code>{}</code>", html_escape(number)));
            lines.push(format!("  입금 권장 {}원 (여유 {}원 포함)", format_won(deposit_amount(r.amount)), format_won(DEPOSIT_MARGIN)));
            lines.push(format!("  <code>{}</code>", deposit_amount(r.amount)));
        }
    }
    if list.iter().any(|r| !holidays_known(r.actual)) {
        lines.push(format!("※ {}년 이후 공휴일은 아직 알 수 없어 주말만 반영했어요. 연휴가 있으면 출금일이 더 밀릴 수 있어요.", holiday_kr::LAST_YEAR));
    }
    lines.join("\n")
}

/// 지금 보낼 미리 알림을 모아 텔레그램으로 한 번 보낸다. 보낸 알림은 `spend_meta`에 기록해 다시 보내지 않는다.
/// 먼저 기록하고 보낸 뒤 실패하면 기록을 지워 다음에 다시 시도한다(같은 알림이 두 번 가지 않게). 보낸 건수를 돌려준다.
pub async fn send_due_reminders(pool: &SqlitePool, telegram: &Telegram, now: DateTime<Utc>) -> sqlx::Result<usize> {
    let Some(json) = plan_json(pool).await? else { return Ok(0) };
    let today = now.with_timezone(&kst()).date_naive();
    let sent: std::collections::HashSet<String> =
        query_scalar("SELECT key FROM spend_meta WHERE key LIKE 'reminder:%'").fetch_all(pool).await?.into_iter().collect();
    let due = reminders_due(&json, today, &|k| sent.contains(k));
    if due.is_empty() {
        return Ok(0);
    }
    let marker = today.to_string();
    for key in due.iter().flat_map(|r| r.keys.iter()) {
        query("INSERT OR IGNORE INTO spend_meta (key, value) VALUES (?, ?)").bind(key).bind(&marker).execute(pool).await?;
    }
    match telegram.send_html(&reminder_message(&due)).await {
        Ok(()) => Ok(due.len()),
        Err(reason) => {
            eprintln!("[spend] 미리 알림 전송 실패: {reason}");
            for key in due.iter().flat_map(|r| r.keys.iter()) {
                query("DELETE FROM spend_meta WHERE key = ?").bind(key).execute(pool).await?;
            }
            Ok(0)
        }
    }
}

/// 10분마다 확인하되 한국 시간 오전 9시 이후에만 보낸다. 텔레그램이 꺼져 있으면(환경변수 없음) 아무것도 하지 않는다.
pub fn spawn_reminder_worker(pool: SqlitePool, telegram: Option<Telegram>) {
    let Some(telegram) = telegram else { return };
    tokio::spawn(async move {
        loop {
            let now = Utc::now();
            if let Err(err) = expire_target(&pool, now).await {
                eprintln!("[spend] 목표 잔액 정리 실패: {err}");
            }
            if now.with_timezone(&kst()).hour() >= 9 {
                if let Err(err) = send_due_reminders(&pool, &telegram, now).await {
                    eprintln!("[spend] 미리 알림 확인 실패: {err}");
                }
            }
            tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        }
    });
}

// ───────────────────────── 텔레그램 ─────────────────────────

/// 텔레그램 봇 설정. 토큰은 환경변수에서만 읽고 로그·응답에 싣지 않는다.
#[derive(Clone)]
pub struct Telegram {
    token: String,
    chat_id: String,
    api_base: String,
    client: reqwest::Client,
}

impl Telegram {
    /// `TELEGRAM_BOT_TOKEN`과 `TELEGRAM_CHAT_ID`가 둘 다 있을 때만 켠다.
    pub fn from_env() -> Option<Self> {
        let token = std::env::var("TELEGRAM_BOT_TOKEN").ok().filter(|v| !v.trim().is_empty())?;
        let chat_id = std::env::var("TELEGRAM_CHAT_ID").ok().filter(|v| !v.trim().is_empty())?;
        Some(Self::new(token, chat_id, "https://api.telegram.org".to_string()))
    }

    pub fn new(token: String, chat_id: String, api_base: String) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("reqwest client");
        Self { token, chat_id, api_base, client }
    }

    /// 메시지를 보낸다. 실패 사유에 토큰(URL에 들어 있다)이 새지 않도록 상태 코드만 돌려준다.
    pub async fn send(&self, text: &str) -> Result<(), String> {
        self.post(serde_json::json!({ "chat_id": self.chat_id, "text": text })).await
    }

    /// HTML 형식(`<code>` 등)으로 보낸다.
    pub async fn send_html(&self, text: &str) -> Result<(), String> {
        self.post(serde_json::json!({ "chat_id": self.chat_id, "text": text, "parse_mode": "HTML" })).await
    }

    async fn post(&self, body: serde_json::Value) -> Result<(), String> {
        let url = format!("{}/bot{}/sendMessage", self.api_base.trim_end_matches('/'), self.token);
        let response = self
            .client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(|e| if e.is_timeout() { "시간 초과".to_string() } else { "연결 실패".to_string() })?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(format!("텔레그램 응답 {}", response.status().as_u16()))
        }
    }
}


// ───────────── 출납 체크리스트 ─────────────
// 일정에 `checklist: true`를 준 항목(반드시 내야 하는 돈: 대출 원리금 등)의 회차마다 승인을 모은다.
// 회차 키 = `제목|일정 날짜`. 승인자는 `spend_meta`의 `approvers`(JSON: [{"key":"API 키 이름","label":"표시 이름"}…])에 적힌 키들이고,
// **모든 승인자가 승인해야 확정**이다. 이름·키 이름은 코드가 아니라 운영 DB에만 둔다.

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Approver {
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckOcc {
    pub key: String,
    pub title: String,
    pub amount: i64,
    pub nominal: NaiveDate,
    pub actual: NaiveDate,
    pub pay_to: Option<String>,
}

/// `[from, to]`(양 끝 포함) 안에 **실제 출금일**이 있는 체크리스트 회차.
pub fn checklist_occurrences(plan_json: &str, from: NaiveDate, to: NaiveDate) -> Vec<CheckOcc> {
    let Ok(plan) = serde_json::from_str::<ReminderPlan>(plan_json) else { return Vec::new() };
    let mut out = Vec::new();
    for item in plan.items.iter().filter(|i| i.checklist == Some(true)) {
        let Some(first) = ymd(&item.date) else { continue };
        for nominal in nominal_dates(first, item.repeat.as_deref(), from - chrono::Duration::days(10), to + chrono::Duration::days(10)) {
            let actual = shift_business_day(nominal, item.bizday.as_deref());
            if actual < from || actual > to {
                continue;
            }
            out.push(CheckOcc {
                key: format!("{}|{}", item.title, nominal),
                title: item.title.clone(),
                amount: item.amount.abs(),
                nominal,
                actual,
                pay_to: item.pay_to.clone().filter(|p| !p.trim().is_empty()),
            });
        }
    }
    out.sort_by(|a, b| a.actual.cmp(&b.actual).then_with(|| a.title.cmp(&b.title)));
    out
}

/// 조회 범위: 둘 다 주면 그 범위, 아니면 `now`가 속한 달(KST) 전체. 최대 400일.
pub fn checklist_range(now: DateTime<Utc>, from: Option<&str>, to: Option<&str>) -> Result<(NaiveDate, NaiveDate), String> {
    match (from, to) {
        (Some(f), Some(t)) => {
            let (f, t) = (ymd(f).ok_or("from 은 YYYY-MM-DD 여야 합니다.")?, ymd(t).ok_or("to 는 YYYY-MM-DD 여야 합니다.")?);
            if t < f || (t - f).num_days() > 400 {
                return Err("기간은 from ≤ to, 최대 400일이어야 합니다.".to_string());
            }
            Ok((f, t))
        }
        (None, None) => {
            let today = now.with_timezone(&kst()).date_naive();
            let first = today.with_day(1).unwrap_or(today);
            Ok((first, first.with_day(days_in_month(first.year(), first.month())).unwrap_or(first)))
        }
        _ => Err("from 과 to 는 함께 주어야 합니다.".to_string()),
    }
}

/// API 키 이름(승인자 식별용). 키가 아니면 None.
pub async fn key_name(pool: &SqlitePool, api_key_id: Option<i64>) -> Option<String> {
    let id = api_key_id?;
    query_scalar("SELECT name FROM api_keys WHERE api_key_id = ?").bind(id).fetch_optional(pool).await.ok().flatten()
}

/// 체크리스트 방식. 기본은 **한 사람이 체크만 하는 단순 방식**이고, `spend_meta`의 `checklist_mode`가 `dual`이면 예전의 승인자 전원 승인 방식이다(잠시 덮어 둔 것).
pub async fn checklist_dual(pool: &SqlitePool) -> sqlx::Result<bool> {
    let mode: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = 'checklist_mode'").fetch_optional(pool).await?;
    Ok(mode.as_deref() == Some("dual"))
}

/// 단순 방식에서 체크 한 줄을 가리키는 고정 이름(누가 체크하든 같은 줄을 쓴다).
pub const SINGLE_CHECK_ACTOR: &str = "체크";

pub async fn approvers(pool: &SqlitePool) -> sqlx::Result<Vec<Approver>> {
    let json: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = 'approvers'").fetch_optional(pool).await?;
    Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
}

/// 회차별 승인(`check_key` → [(actor, at)]).
pub async fn check_approvals(pool: &SqlitePool, keys: &[String]) -> sqlx::Result<std::collections::HashMap<String, Vec<(String, String)>>> {
    let mut map: std::collections::HashMap<String, Vec<(String, String)>> = std::collections::HashMap::new();
    if keys.is_empty() {
        return Ok(map);
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as("SELECT check_key, actor, at FROM spend_check").fetch_all(pool).await?;
    let wanted: std::collections::HashSet<&String> = keys.iter().collect();
    for (k, actor, at) in rows {
        if wanted.contains(&k) {
            map.entry(k).or_default().push((actor, at));
        }
    }
    Ok(map)
}

pub async fn set_approval(pool: &SqlitePool, check_key: &str, actor: &str, approve: bool) -> sqlx::Result<()> {
    if approve {
        query("INSERT OR IGNORE INTO spend_check (check_key, actor) VALUES (?, ?)").bind(check_key).bind(actor).execute(pool).await?;
    } else {
        query("DELETE FROM spend_check WHERE check_key = ? AND actor = ?").bind(check_key).bind(actor).execute(pool).await?;
    }
    Ok(())
}


// ───────────── 거래내역 동기화(MCP) ─────────────
// Gmail은 claude.ai의 Gmail 커넥터가 읽고, 읽어 낸 값을 서버에 반영하는 쪽만 여기서 한다: 지금 남은 돈 새로 세기, 납부 확인, 빠진 결제 찾기.

pub const MAX_BALANCE: i64 = 1_000_000_000;

/// 지금 남은 돈을 새로 센다: 계획의 `kept`와 `balance_at`(센 시각)을 바꾼다. 이전 (kept, balance_at)을 돌려준다. 계획이 없거나 읽을 수 없으면 `Err`.
/// 센 시각 이전의 결제·일정은 이미 그 금액에 반영된 것으로 취급된다(화면·알림 계산과 같다).
pub async fn set_current_balance(pool: &SqlitePool, amount: i64, counted_at: DateTime<FixedOffset>) -> Result<(i64, Option<String>), String> {
    if !(0..=MAX_BALANCE).contains(&amount) {
        return Err(format!("amount 는 0 이상 {MAX_BALANCE} 이하여야 합니다."));
    }
    let Some(json) = plan_json(pool).await.map_err(|e| e.to_string())? else { return Err("저장된 돈 계획이 없습니다.".into()) };
    let mut plan: serde_json::Value = serde_json::from_str(&json).map_err(|_| "돈 계획을 읽을 수 없습니다.".to_string())?;
    let obj = plan.as_object_mut().ok_or("돈 계획 형식이 올바르지 않습니다.")?;
    let prev_kept = obj.get("kept").and_then(|v| v.as_i64()).unwrap_or(0);
    let prev_at = obj.get("balance_at").and_then(|v| v.as_str()).map(str::to_string);
    obj.insert("kept".into(), serde_json::json!(amount));
    obj.insert("balance_at".into(), serde_json::json!(counted_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)));
    set_plan_json(pool, &plan.to_string()).await.map_err(|e| e.to_string())?;
    Ok((prev_kept, prev_at))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentCheck {
    pub key: String,
    pub title: String,
    pub amount: i64,
    pub nominal: NaiveDate,
    pub actual: NaiveDate,
    pub confirmed: bool,
}

/// `[from, to]`(실제 출금일) 안의 출납 체크 회차와 납부 확인 여부(출납 체크리스트·잔액 계산과 같은 판정).
pub async fn payment_checks(pool: &SqlitePool, from: NaiveDate, to: NaiveDate) -> sqlx::Result<Vec<PaymentCheck>> {
    let Some(json) = plan_json(pool).await? else { return Ok(Vec::new()) };
    let occ = checklist_occurrences(&json, from, to);
    let confirmed = confirmed_keys(pool, &json, from, to).await?;
    Ok(occ.into_iter().map(|o| PaymentCheck { confirmed: confirmed.contains(&o.key), key: o.key, title: o.title, amount: o.amount, nominal: o.nominal, actual: o.actual }).collect())
}

/// 회차 하나의 납부 확인을 켜거나 끈다(단순 방식만 — 2인 승인 방식은 승인자 키가 필요해 화면에서 한다). 키는 `payment_checks`가 준 것이어야 한다.
pub async fn check_payment(pool: &SqlitePool, key: &str, confirmed: bool, today: NaiveDate) -> Result<(), String> {
    if checklist_dual(pool).await.map_err(|e| e.to_string())? {
        return Err("2인 승인 방식이라 여기서는 확인할 수 없어요. 출납 체크리스트 화면에서 승인해 주세요.".into());
    }
    let known = payment_checks(pool, today - chrono::Duration::days(400), today + chrono::Duration::days(400)).await.map_err(|e| e.to_string())?;
    if !known.iter().any(|c| c.key == key) {
        return Err("그런 납부 회차가 없어요. list_payment_checks 가 준 key 를 그대로 쓰세요.".into());
    }
    set_approval(pool, key, SINGLE_CHECK_ACTOR, confirmed).await.map_err(|e| e.to_string())
}

#[derive(Debug, Clone)]
pub struct BankRow {
    pub at: DateTime<Utc>,
    /// 출금은 양수(지출), 환불·취소는 음수
    pub amount: i64,
    pub merchant: String,
}

/// 은행·카드 내역의 줄을 앱의 결제 기록(`spend_log`)과 맞춰 본다. 금액이 같고 시각이 `tolerance`분 안이면 같은 결제로 보고(한 기록은 한 번만), 짝이 없는 줄이 `missing`이다.
pub async fn reconcile_spends(pool: &SqlitePool, rows: &[BankRow], tolerance_minutes: i64) -> sqlx::Result<(Vec<usize>, Vec<usize>)> {
    let tol = chrono::Duration::minutes(tolerance_minutes);
    let mut used: std::collections::HashSet<i64> = Default::default();
    let (mut matched, mut missing) = (Vec::new(), Vec::new());
    for (i, r) in rows.iter().enumerate() {
        let found: Option<i64> = {
            let cands: Vec<(i64,)> = query_as("SELECT spend_id FROM spend_log WHERE amount = ? AND spent_at >= ? AND spent_at <= ? ORDER BY spend_id")
                .bind(r.amount)
                .bind(utc_text(r.at - tol))
                .bind(utc_text(r.at + tol))
                .fetch_all(pool)
                .await?;
            cands.into_iter().map(|c| c.0).find(|id| !used.contains(id))
        };
        match found {
            Some(id) => {
                used.insert(id);
                matched.push(i);
            }
            None => missing.push(i),
        }
    }
    Ok((matched, missing))
}

// ───────────── 권한(자원:동작) ─────────────
// 관리자(admin)·`dashboard` 키는 전부 가진다. `partner` 키는 관리자가 준 권한만 가진다. 권한 이름은 `자원:동작`이고
// 서버가 엔드포인트마다 요구하며(`SpendApi::require`), 화면은 `GET /spend/permissions`로 받아 메뉴·블록·버튼에 쓴다.
// 부여 상태는 `spend_meta`의 `partner_permissions`(JSON {"권한": true/false})에 둔다. 없는 권한은 기본값 — 처음엔 체크리스트 보기·승인만.

/// (권한, 이름, 기본 부여). 권한 문자열은 화면·MCP·API가 함께 쓰는 고정 값이다.
pub const PERMISSIONS: [(&str, &str, bool); 15] = [
    ("kpi:read", "대시보드 요약 카드(잔액·목표·지출)", false),
    ("calendar:spend", "캘린더 · 지출(날짜별 합계)", false),
    ("calendar:income", "캘린더 · 수입", false),
    ("calendar:loan", "캘린더 · 원리금", false),
    ("calendar:fixed", "캘린더 · 고정비용", false),
    ("calendar:card", "캘린더 · 카드대금", false),
    ("analysis:read", "분석(일별 지출·카테고리)", false),
    ("payments:read", "결제 내역(가맹점·카드 포함)", false),
    ("checklist:read", "출납 체크리스트 보기", true),
    ("checklist:approve", "출납 승인", true),
    ("history:read", "변경 기록", false),
    ("reports:read", "소비 평가 보고서", false),
    ("budgets:read", "카테고리 예산·추천", false),
    ("budgets:write", "카테고리 예산 저장", false),
    ("plan:write", "돈 계획 저장", false),
];

/// 캘린더 층 권한 전부(캘린더 화면을 열 수 있는 권한).
pub const CALENDAR_PERMISSIONS: [&str; 5] = ["calendar:spend", "calendar:income", "calendar:loan", "calendar:fixed", "calendar:card"];

/// 권한 이름을 바르게 맞춰 실제 권한 목록으로 펼친다. `calendar`·`calendar:read`·`calendar:all`은 캘린더 층 권한 전부,
/// `plan`은 `plan:write`, 동작이 없는 이름(`analysis`)은 `:read`. 모르면 빈 목록.
pub fn expand_permission(id: &str) -> Vec<&'static str> {
    let id = id.trim();
    if matches!(id, "calendar" | "calendar:read" | "calendar:all") {
        return CALENDAR_PERMISSIONS.to_vec();
    }
    let full = if id.contains(':') { id.to_string() } else if id == "plan" { "plan:write".to_string() } else { format!("{id}:read") };
    PERMISSIONS.iter().find(|(i, _, _)| *i == full).map(|(i, _, _)| vec![*i]).unwrap_or_default()
}

pub fn permission_label(id: &str) -> Option<&'static str> {
    PERMISSIONS.iter().find(|(i, _, _)| *i == id).map(|(_, l, _)| *l)
}

/// 파트너의 권한 부여 상태(고정 순서). 옛 `partner_sections`(섹션 id → 켜짐)만 있으면 그것을 권한으로 옮겨 읽는다.
pub async fn partner_permissions(pool: &SqlitePool) -> sqlx::Result<Vec<(&'static str, &'static str, bool)>> {
    let json: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = 'partner_permissions'").fetch_optional(pool).await?;
    let mut saved: std::collections::HashMap<String, bool> = json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    // 한때 있던 `calendar:read`(캘린더 전체)는 층 권한 전부로 옮겨 읽는다.
    if let Some(on) = saved.remove("calendar:read") {
        for p in CALENDAR_PERMISSIONS {
            saved.entry(p.to_string()).or_insert(on);
        }
    }
    if saved.is_empty() {
        let legacy: Option<String> = query_scalar("SELECT value FROM spend_meta WHERE key = 'partner_sections'").fetch_optional(pool).await?;
        let old: std::collections::HashMap<String, bool> = legacy.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        for (id, on) in old {
            if id == "calendar" {
                for p in CALENDAR_PERMISSIONS {
                    saved.insert(p.to_string(), on);
                }
                continue;
            }
            saved.insert(format!("{id}:read"), on);
            if id == "checklist" {
                saved.insert("checklist:approve".to_string(), on);
            }
        }
    }
    Ok(PERMISSIONS.iter().map(|(id, label, default)| (*id, *label, saved.get(*id).copied().unwrap_or(*default))).collect())
}

/// 권한 하나를 주거나 거둔다. 모르는 권한이면 None, 아니면 이전 값.
pub async fn set_partner_permission(pool: &SqlitePool, id: &str, granted: bool) -> sqlx::Result<Option<bool>> {
    let current = partner_permissions(pool).await?;
    let Some(id) = PERMISSIONS.iter().find(|(i, _, _)| *i == id).map(|(i, _, _)| *i) else { return Ok(None) };
    let before = current.iter().find(|(i, _, _)| *i == id).map(|(_, _, v)| *v).unwrap_or(false);
    let map: std::collections::BTreeMap<String, bool> = current.iter().map(|(i, _, v)| (i.to_string(), if *i == id { granted } else { *v })).collect();
    let json = serde_json::to_string(&map).unwrap_or_default();
    query("INSERT INTO spend_meta (key, value) VALUES ('partner_permissions', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(json).execute(pool).await?;
    Ok(Some(before))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<(String, String)> {
        SEED_RULES
            .iter()
            .chain(SEED_V2_RULES.iter())
            .chain(SEED_V3_RULES.iter())
            .map(|(k, c)| (k.to_string(), c.to_string()))
            .collect()
    }

    #[test]
    fn parses_amounts_from_shortcut_text() {
        assert_eq!(parse_amount("5,000원"), Some(5000));
        assert_eq!(parse_amount("₩12,345"), Some(12345));
        assert_eq!(parse_amount("5000"), Some(5000));
        assert_eq!(parse_amount("5,000.00"), Some(5000));
        assert_eq!(parse_amount("0"), None);
        assert_eq!(parse_amount(""), None);
        assert_eq!(parse_amount("무료"), None);
        assert_eq!(parse_amount("99999999999999999999"), None);
    }

    #[test]
    fn classifies_case_insensitively_and_falls_back() {
        let r = rules();
        assert_eq!(classify("gs25 강남점", &r), "편의점");
        assert_eq!(classify("스타벅스 역삼", &r), "카페");
        assert_eq!(classify("카카오T 일반택시", &r), "택시");
        assert_eq!(classify("알수없는상점", &r), DEFAULT_CATEGORY);
    }

    #[test]
    fn longest_keyword_wins_over_order() {
        let r = rules();
        // "쿠팡이츠"(배달)가 "쿠팡"(쇼핑)보다 길다.
        assert_eq!(classify("쿠팡이츠 주문", &r), "배달");
        assert_eq!(classify("쿠팡 로켓배송", &r), "쇼핑");
        // 등록 순서를 뒤집어도 같다.
        let mut reversed = r.clone();
        reversed.reverse();
        assert_eq!(classify("쿠팡이츠 주문", &reversed), "배달");
    }

    #[test]
    fn thresholds_are_80_and_100_percent_inclusive() {
        assert_eq!(level(79_999, 100_000), Level::Normal);
        assert_eq!(level(80_000, 100_000), Level::Warn);
        assert_eq!(level(99_999, 100_000), Level::Warn);
        assert_eq!(level(100_000, 100_000), Level::Over);
        assert_eq!(level(150_000, 100_000), Level::Over);
        assert_eq!(level(10, 0), Level::Normal);
        assert_eq!(percent(82_000, 100_000), 82);
        assert_eq!(percent(99_999, 100_000), 99);
    }

    #[test]
    fn signed_amounts_mark_cancellations() {
        assert_eq!(parse_signed_amount("-3,000원"), Some(-3000));
        assert_eq!(parse_signed_amount("  −12,500"), Some(-12500));
        assert_eq!(parse_signed_amount("3,000원"), Some(3000));
        assert_eq!(parse_signed_amount("-0"), None);
        assert_eq!(parse_signed_amount("-"), None);
        assert_eq!(parse_signed_amount("취소"), None);
    }

    #[test]
    fn cancel_message_is_marked_and_skips_limit_warnings() {
        let input = AlertInput {
            category: "카페",
            amount: -3_000,
            merchant: "매머드익스프레스",
            month_total: 90_000,
            month_limit: Some(100_000),
            week_total: 10_000,
            balance: None,
            spendable: None,
        };
        let msg = build_message(&input);
        assert!(msg.starts_with("↩️ 취소 카페 -3,000원 (매머드익스프레스)"), "{msg}");
        assert!(!msg.contains("한도 임박"));
    }

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn business_days_skip_weekends_and_korean_holidays() {
        assert!(is_business_day(d("2026-12-24")));
        assert!(!is_business_day(d("2026-12-25")), "성탄절");
        assert!(!is_business_day(d("2026-12-26")), "토요일");
        assert!(!is_business_day(d("2027-01-01")), "신정");
        assert!(!is_business_day(d("2027-02-09")), "설날 대체공휴일");
        assert!(!is_business_day(d("2027-03-01")), "삼일절");
        assert!(!is_business_day(d("2027-05-01")), "근로자의 날(은행 휴무)");
    }

    #[test]
    fn years_the_holiday_data_does_not_cover_fall_back_to_weekends_only() {
        // 데이터가 있는 해(현재 ~2028)와 없는 해를 구분한다. 없는 해는 평일이면 영업일.
        assert!(holidays_known(d("2027-12-31")));
        assert!(!holidays_known(d("2099-01-01")));
        assert!(is_business_day(d("2099-01-01")), "모르는 해의 신정도 평일이면 영업일로 본다(주말만 반영)");
        assert!(!is_business_day(d("2099-01-03")), "모르는 해라도 일요일은 쉰다");
        let late = Reminder { title: "x".into(), amount: 1, kind: "info".into(), pay_to: None, nominal: d("2099-01-02"), actual: d("2099-01-02"), days_left: 3, due: vec![3], keys: vec![] };
        assert!(reminder_message(&[late]).contains("공휴일은 아직 알 수 없어"));
    }

    #[test]
    fn debits_move_to_the_next_business_day_and_salary_to_the_previous() {
        // 실제 관측: 10/31(토) 말일 이자는 11/2(월), 11/1(일) 자동이체는 11/2(월), 10/10(토)·10/11(일) 원리금은 10/12(월), 급여 10/31(토)은 10/30(금)
        assert_eq!(shift_business_day(d("2026-10-31"), Some("next")), d("2026-11-02"));
        assert_eq!(shift_business_day(d("2026-11-01"), Some("next")), d("2026-11-02"));
        assert_eq!(shift_business_day(d("2026-10-10"), Some("next")), d("2026-10-12"));
        assert_eq!(shift_business_day(d("2026-10-11"), Some("next")), d("2026-10-12"));
        assert_eq!(shift_business_day(d("2026-10-31"), Some("prev")), d("2026-10-30"));
        // 연휴가 낀 경우, 보정이 없으면 그대로
        assert_eq!(shift_business_day(d("2027-01-01"), Some("next")), d("2027-01-04"));
        assert_eq!(shift_business_day(d("2027-02-28"), Some("next")), d("2027-03-02"));
        assert_eq!(shift_business_day(d("2027-01-01"), None), d("2027-01-01"));
        assert_eq!(shift_business_day(d("2026-12-10"), Some("next")), d("2026-12-10"), "영업일이면 그대로");
    }

    const REMIND_PLAN: &str = r#"{"items":[
        {"date":"2026-12-01","title":"광주은행 원리금","amount":428909,"kind":"info","repeat":"monthly","remind_days":[3,1],"bizday":"next"},
        {"date":"2026-12-10","title":"기업은행 원리금(3400031)","amount":204400,"kind":"info","repeat":"monthly","remind_days":[3,1],"bizday":"next"},
        {"date":"2026-12-31","title":"신한 기존대출 이자","amount":21520,"kind":"info","repeat":"monthly","remind_days":[3],"bizday":"next"},
        {"date":"2026-12-20","title":"알림 없는 일정","amount":1,"kind":"expense","repeat":"monthly"}]}"#;

    #[test]
    fn reminders_follow_the_shifted_date_not_the_printed_one() {
        let none = |_: &str| false;
        // 1/1(신정) 광주 출금은 1/4(월)로 밀린다: 3일 전 = 1/1, 1일 전 = 1/3
        assert!(reminders_due(REMIND_PLAN, d("2026-12-29"), &none).iter().all(|r| r.title != "광주은행 원리금" || r.nominal != d("2027-01-01")), "6일 전엔 아직 안 보낸다");
        let on_time = reminders_due(REMIND_PLAN, d("2027-01-01"), &none);
        let gj: Vec<_> = on_time.iter().filter(|r| r.title == "광주은행 원리금").collect();
        assert_eq!(gj.len(), 1);
        assert_eq!((gj[0].nominal, gj[0].actual, gj[0].days_left, gj[0].due.clone()), (d("2027-01-01"), d("2027-01-04"), 3, vec![3]));
        // 1일 전(1/3 일요일)엔 3일 전 알림이 이미 갔으면 1일 전만
        let sent3 = |k: &str| k == "reminder:광주은행 원리금|2027-01-01|3";
        let later = reminders_due(REMIND_PLAN, d("2027-01-03"), &sent3);
        let gj2: Vec<_> = later.iter().filter(|r| r.title == "광주은행 원리금").collect();
        assert_eq!(gj2.len(), 1);
        assert_eq!(gj2[0].due, vec![1]);
        // 말일 일정은 짧은 달로 당겨지고(2/28) 그날이 일요일·다음날이 삼일절이라 3/2로 밀린다: 3일 전 = 2/27
        let eom = reminders_due(REMIND_PLAN, d("2027-02-27"), &none);
        let sh: Vec<_> = eom.iter().filter(|r| r.title == "신한 기존대출 이자").collect();
        assert_eq!((sh[0].nominal, sh[0].actual, sh[0].days_left), (d("2027-02-28"), d("2027-03-02"), 3));
        // 알림 일수가 없는 일정은 절대 대상이 아니다
        assert!(reminders_due(REMIND_PLAN, d("2026-12-19"), &none).iter().all(|r| r.title != "알림 없는 일정"));
    }

    #[test]
    fn a_late_registration_still_gets_one_catch_up_reminder() {
        // 12/8에 등록: 12/10 출금의 3일 전(12/7)은 이미 지났다 → 지금 3일 전 알림을 한 번(2일 남음), 1일 전은 12/9에.
        let r = reminders_due(REMIND_PLAN, d("2026-12-08"), &|_| false);
        let ibk: Vec<_> = r.iter().filter(|x| x.title.starts_with("기업은행")).collect();
        assert_eq!((ibk[0].days_left, ibk[0].due.clone()), (2, vec![3]));
        let next_day = reminders_due(REMIND_PLAN, d("2026-12-09"), &|k| k.ends_with("|3"));
        assert_eq!(next_day.iter().find(|x| x.title.starts_with("기업은행")).unwrap().due, vec![1]);
        // 출금이 지난 뒤에는 보내지 않는다
        assert!(reminders_due(REMIND_PLAN, d("2026-12-11"), &|_| false).iter().all(|x| !x.title.starts_with("기업은행") || x.nominal != d("2026-12-10")));
    }

    #[test]
    fn reminder_message_lists_dates_amounts_and_shifts() {
        let list = reminders_due(REMIND_PLAN, d("2027-01-01"), &|_| false);
        let msg = reminder_message(&list);
        assert!(msg.starts_with("🔔 곧 있을 입출금 안내\n\n• "), "{msg}");
        assert!(msg.contains("• 1/4(월) 광주은행 원리금 428,909원 출금 · 표시 1/1(금)에서 영업일로 밀림"), "{msg}");
        assert!(!msg.contains("일 뒤") && !msg.contains("잔액이 있는지"), "{msg}");
        let pay = reminder_message(&[Reminder { title: "x".into(), amount: 204400, kind: "info".into(), pay_to: Some("기업은행 123-45".into()), nominal: d("2026-12-10"), actual: d("2026-12-10"), days_left: 0, due: vec![1], keys: vec![] }]);
        assert!(pay.contains("입금 계좌 기업은행\n  <code>123-45</code>\n  입금 권장 215,000원 (여유 10,000원 포함)\n  <code>215000</code>"), "{pay}");
        assert_eq!((deposit_amount(428_909), deposit_amount(21_520), deposit_amount(1_000)), (439_000, 32_000, 11_000));
    }

    #[test]
    fn formats_won_with_commas() {
        assert_eq!(format_won(0), "0");
        assert_eq!(format_won(999), "999");
        assert_eq!(format_won(1_000), "1,000");
        assert_eq!(format_won(1_234_567), "1,234,567");
    }

    #[test]
    fn message_matches_the_agreed_format() {
        let input = AlertInput {
            category: "편의점",
            amount: 5_000,
            merchant: "GS25 강남점",
            month_total: 82_000,
            month_limit: Some(100_000),
            week_total: 31_500,
            balance: None,
            spendable: None,
        };
        assert_eq!(
            build_message(&input),
            "⚠️ 한도 임박 편의점 5,000원 (GS25 강남점)\n이번 달 82,000원 / 100,000원 (82%)\n이번 주 전체 31,500원"
        );
        let with_balance = AlertInput { balance: Some(Balance { now: 303_410, safe: -12_000 }), ..input };
        assert_eq!(
            build_message(&with_balance),
            "⚠️ 한도 임박 편의점 5,000원 (GS25 강남점)\n남은 돈 303,410원 · 안전하게 쓸 수 있는 돈 -12,000원\n이번 달 82,000원 / 100,000원 (82%)\n이번 주 전체 31,500원"
        );
        let over = AlertInput { month_total: 105_000, ..input };
        assert!(build_message(&over).starts_with("🚨 한도 초과! 편의점 5,000원"));
        let calm = AlertInput { month_total: 10_000, category: "편의점", amount: 5_000, merchant: "GS25", month_limit: Some(100_000), week_total: 1, balance: None, spendable: None };
        assert!(build_message(&calm).starts_with("편의점 5,000원 (GS25)"));
        let unlimited = AlertInput { month_limit: None, ..calm };
        assert!(build_message(&unlimited).contains("이번 달 10,000원 (한도 없음)"));
    }

    #[test]
    fn long_merchant_is_truncated_with_ellipsis() {
        let input = AlertInput {
            category: "미분류",
            amount: 1_000,
            merchant: "가나다라마바사아자차카타파하가나다라마바사아자차",
            month_total: 1_000,
            month_limit: Some(100_000),
            week_total: 1_000,
            balance: None,
            spendable: None,
        };
        assert!(build_message(&input).starts_with("미분류 1,000원 (가나다라마바사아자차카타파하가나다라마바…)"));
    }

    fn kst_at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }
    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }
    const PLAN: &str = r#"{"cycle_start_day":10,"allowance_target":0,"kept":1000,"holding":0,"items":[
        {"date":"2026-12-10","title":"월급","amount":500,"kind":"income","repeat":"monthly"},
        {"date":"2026-12-15","title":"카드","amount":-300,"kind":"expense"},
        {"date":"2026-12-31","title":"원리금","amount":-100,"kind":"expense","repeat":"monthly"},
        {"date":"2026-12-20","title":"메모","amount":0,"kind":"info"}],
        "period_start":"2026-12-10","period_end":"2026-12-31"}"#;

    #[test]
    fn balance_without_anchor_counts_the_whole_period() {
        let spends = [(kst_at("2026-12-12T10:00:00+09:00"), 40)];
        // 12/12 끝: 1000 + 월급 500 − 40 = 1460, 이후 12/15 카드 −300, 12/31 원리금 −100
        let b = balance_from(PLAN, &spends, day("2026-12-12")).unwrap();
        assert_eq!(b.now, 1460);
        assert_eq!(b.safe, 1060); // 앞으로의 최저점은 기간 끝(12/31)
    }

    #[test]
    fn balance_with_anchor_ignores_earlier_spends_and_plans() {
        let plan = PLAN.replace(r#""kept":1000"#, r#""kept":300,"balance_at":"2026-12-12T20:00:00+09:00""#);
        let spends = [
            (kst_at("2026-12-12T10:00:00+09:00"), 40), // 센 시각 이전
            (kst_at("2026-12-12T21:00:00+09:00"), 30), // 센 뒤
            (kst_at("2026-12-13T09:00:00+09:00"), 20),
        ];
        let b = balance_from(&plan, &spends, day("2026-12-13")).unwrap();
        assert_eq!(b.now, 250); // 300 − 30 − 20
        assert_eq!(b.safe, -150); // 12/15 카드 −300, 12/31 원리금 −100 (월급 12/10은 센 날 이전)
    }

    #[test]
    fn monthly_items_clamp_to_the_last_day_and_missing_plan_yields_none() {
        let items: Vec<PlanItemLite> = serde_json::from_str(r#"[{"date":"2026-12-31","amount":-1,"kind":"expense","repeat":"monthly"}]"#).unwrap();
        let dates: Vec<_> = occurrences_lite(&items, day("2026-12-01"), day("2027-03-01")).into_iter().map(|(d, _)| d.to_string()).collect();
        assert_eq!(dates, ["2026-12-31", "2027-01-31", "2027-02-28"]);
        assert_eq!(balance_from("not json", &[], day("2026-12-12")), None);
    }

    #[test]
    fn negative_amounts_are_formatted_with_a_minus() {
        assert_eq!(format_won(-1234), "-1,234");
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn month_boundary_follows_seoul_time() {
        // 2026-12-31 15:30 UTC = 2027-01-01 00:30 KST → 1월.
        let (from, to) = month_bounds(at("2026-12-31T15:30:00Z"));
        assert_eq!((from.as_str(), to.as_str()), ("2026-12-31 15:00:00", "2027-01-31 15:00:00"));
        // 2026-12-31 14:30 UTC = 23:30 KST → 아직 12월.
        let (from, to) = month_bounds(at("2026-12-31T14:30:00Z"));
        assert_eq!((from.as_str(), to.as_str()), ("2026-11-30 15:00:00", "2026-12-31 15:00:00"));
    }

    #[test]
    fn week_starts_on_monday_in_seoul() {
        // 2026-12-07(월) 00:10 KST = 12-06 15:10 UTC → 이번 주 시작은 12-07 00:00 KST.
        let (from, to) = week_bounds(at("2026-12-06T15:10:00Z"));
        assert_eq!((from.as_str(), to.as_str()), ("2026-12-06 15:00:00", "2026-12-13 15:00:00"));
        // 일요일 12-13 23:00 KST = 14:00 UTC → 같은 주.
        let (from, _) = week_bounds(at("2026-12-13T14:00:00Z"));
        assert_eq!(from, "2026-12-06 15:00:00");
    }

    #[test]
    fn parses_human_entered_times_as_seoul() {
        assert_eq!(parse_spent_at("2026-12-06 13:30").unwrap(), at("2026-12-06T04:30:00Z"));
        assert_eq!(parse_spent_at("2026-12-06T13:30:15").unwrap(), at("2026-12-06T04:30:15Z"));
        assert_eq!(parse_spent_at("2026-12-06").unwrap(), at("2026-12-06T03:00:00Z"));
        assert_eq!(parse_spent_at("2026-12-06T13:30:00+09:00").unwrap(), at("2026-12-06T04:30:00Z"));
        assert_eq!(parse_spent_at("어제"), None);
        assert_eq!(kst_text("2026-12-06 04:30:00"), "2026-12-06 13:30");
    }

    #[test]
    fn real_merchants_from_statements_are_classified() {
        let r = rules();
        for (merchant, expected) in [
            ("씨유영등포중앙점", "편의점"),
            ("지에스(GS)25 구로지타워몰점", "편의점"),
            ("한시까지약국", "의료"),
            ("가 병원 본점과의원", "의료"),
            ("모바일티머니선불형", "교통"),
            ("(주) 스마트로 - 파파존스당산점", "외식"),
            ("덮밥장사장구로지타워몰점", "외식"),
            ("장호덕손만두", "외식"),
            ("나이스 - 왓챠", "구독"),
            ("네이버페이", "간편결제"),
            ("무신사머니", "간편결제"),
            ("무신사 스탠다드", "쇼핑"),
            ("토스페이먼츠 - 구글페이먼트코리아 유한회", "구독"),
            ("ㅋㅋ다방", "카페"),
            ("이마트24 구로점", "편의점"),
            ("롯데마트맥스영등포점", "쇼핑"),
            ("쿠팡이츠", "배달"),
            ("더현대서울일반", "쇼핑"),
        ] {
            assert_eq!(classify(merchant, &r), expected, "{merchant}");
        }
        // 코레일유통 자판기는 교통이 아니다(키워드 `코레일`을 일부러 뺐다).
        assert_eq!(classify("코레일유통자판기", &r), DEFAULT_CATEGORY);
    }

    #[test]
    fn converts_between_kst_dates_and_stored_utc() {
        // 00:00 KST = 전날 15:00 UTC
        assert_eq!(kst_day_start_utc("2026-12-10").as_deref(), Some("2026-12-09 15:00:00"));
        assert_eq!(kst_day_start_utc("2027-01-01").as_deref(), Some("2026-12-31 15:00:00"));
        assert_eq!(kst_day_start_utc("12/10"), None);
        assert_eq!(kst_day_start_utc("2026-13-40"), None);
        assert_eq!(kst_iso("2026-12-07 06:43:00"), "2026-12-07T15:43:00+09:00");
        assert_eq!(kst_iso("2026-12-09 15:30:00"), "2026-12-10T00:30:00+09:00");
        assert_eq!(kst_iso("깨진 값"), "깨진 값");
    }

    #[test]
    fn checklist_lists_shifted_occurrences_in_range() {
        let plan = r#"{"items":[
            {"date":"2026-12-01","title":"A 원리금","amount":100,"kind":"info","repeat":"monthly","bizday":"next","checklist":true,"pay_to":"X 1"},
            {"date":"2026-12-05","title":"체크 안 함","amount":5,"kind":"info","repeat":"monthly"}
        ]}"#;
        let list = checklist_occurrences(plan, d("2027-01-01"), d("2027-01-31"));
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].nominal, list[0].actual), (d("2027-01-01"), d("2027-01-04")));
        assert_eq!(list[0].key, "A 원리금|2027-01-01");
        assert_eq!(list[0].pay_to.as_deref(), Some("X 1"));
        // 실제 날짜가 범위 밖이면 빠진다(1/1 → 1/4)
        assert!(checklist_occurrences(plan, d("2027-01-01"), d("2027-01-03")).is_empty());
    }

    fn flex_view(safe: i64) -> PlanView {
        PlanView { balance: Balance { now: 500_000, safe }, start: d("2026-12-10"), end: d("2027-01-10") }
    }
    fn flex_limits() -> Vec<(String, i64)> {
        [("교통", 40_000), ("카페", 60_000), ("편의점", 100_000), ("예비비", 50_000)].iter().map(|(c, l)| (c.to_string(), *l)).collect()
    }
    fn flex_spent() -> Vec<(String, i64)> {
        [("교통", 10_000), ("카페", 70_000), ("편의점", 30_000), ("쇼핑", 20_000)].iter().map(|(c, l)| (c.to_string(), *l)).collect()
    }

    #[test]
    fn spendable_protects_essentials_and_does_not_absorb_overspend() {
        let sp = spendable_from(&flex_view(400_000), d("2026-12-10"), &flex_limits(), Some(150_000), &flex_spent());
        // 필수 남은 한도: 교통 30,000 + 카페 0(70,000 써서 넘김, 다른 데서 메우지 않음) + 예비비 50,000
        assert_eq!(sp.essential_left, 80_000);
        // 재량 = 필수가 아닌 모든 카테고리의 지출(편의점 30,000 + 쇼핑 20,000)
        assert_eq!((sp.flex_spent, sp.flex_left), (50_000, Some(100_000)));
        assert_eq!(sp.cash_free, 320_000);
        assert_eq!(sp.spendable, 100_000);
        assert_eq!((sp.days_left, sp.per_day), (31, 3_225));
    }

    #[test]
    fn spendable_without_a_flex_number_is_just_the_free_cash() {
        let sp = spendable_from(&flex_view(400_000), d("2026-12-10"), &flex_limits(), None, &flex_spent());
        assert_eq!((sp.flex_left, sp.spendable), (None, 320_000));
    }

    #[test]
    fn spendable_goes_negative_when_essentials_are_already_eaten() {
        let sp = spendable_from(&flex_view(50_000), d("2026-12-10"), &flex_limits(), Some(150_000), &flex_spent());
        assert_eq!((sp.cash_free, sp.spendable, sp.per_day), (-30_000, -30_000, 0));
    }

    #[test]
    fn alert_for_flex_spend_shows_flex_line_spendable_and_per_day() {
        let sp = spendable_from(&flex_view(400_000), d("2026-12-10"), &flex_limits(), Some(150_000), &flex_spent());
        let base = AlertInput { category: "쇼핑", amount: 20_000, merchant: "무신사", month_total: 20_000, month_limit: None, week_total: 20_000, balance: Some(Balance { now: 500_000, safe: 400_000 }), spendable: Some(&sp) };
        let msg = build_message(&base);
        assert!(msg.contains("재량 50,000원 / 150,000원 (33%)"), "{msg}");
        assert!(msg.contains("남은 돈 500,000원 · 쓸 수 있는 돈 100,000원 (하루 3,225원)"), "{msg}");
        assert!(!msg.contains("(한도 없음)"), "{msg}");
        // 필수 카테고리는 그 카테고리 한도로 비교한다
        let ess = build_message(&AlertInput { category: "교통", month_total: 10_000, month_limit: Some(40_000), amount: 1_500, ..base });
        assert!(ess.contains("이번 달 10,000원 / 40,000원 (25%)"), "{ess}");
        // 필수 몫을 건드리는 중이면 경고
        let eaten = spendable_from(&flex_view(50_000), d("2026-12-10"), &flex_limits(), Some(150_000), &flex_spent());
        let warn = build_message(&AlertInput { spendable: Some(&eaten), ..base });
        assert!(warn.starts_with("🚨 필수 몫을 쓰는 중! "), "{warn}");
        // 재량 한 숫자가 없으면 예전 문구
        let old = build_message(&AlertInput { spendable: None, ..base });
        assert!(old.contains("안전하게 쓸 수 있는 돈 400,000원") && old.contains("(한도 없음)"), "{old}");
    }

    fn confirm_plan() -> String {
        r#"{"cycle_start_day":10,"kept":500000,"balance_at":"2026-12-10T08:00:00+09:00","period_start":"2026-12-10","period_end":"2027-01-09","items":[
            {"date":"2026-12-20","title":"보험","amount":-60000,"kind":"expense","repeat":"monthly","checklist":true},
            {"date":"2026-12-26","title":"회비","amount":-1000,"kind":"expense","repeat":"monthly"}]}"#
            .to_string()
    }

    #[test]
    fn unconfirmed_checklist_expense_stays_upcoming_even_after_its_date() {
        let none = Default::default();
        // 12/21: 보험 날짜(12/20)가 지났어도 확인 전이라 지금 남은 돈은 그대로, 앞으로 나갈 돈에는 들어 있다.
        let v = plan_view_from(&confirm_plan(), &[], day("2026-12-21"), &none).unwrap();
        assert_eq!(v.balance.now, 500_000);
        assert_eq!(v.balance.safe, 500_000 - 60_000 - 1_000);
    }

    #[test]
    fn confirming_moves_the_payment_from_upcoming_to_spent_without_changing_the_end_balance() {
        let none = Default::default();
        let confirmed: std::collections::HashSet<String> = ["보험|2026-12-20".to_string()].into_iter().collect();
        for today in ["2026-12-15", "2026-12-21"] {
            let before = plan_view_from(&confirm_plan(), &[], day(today), &none).unwrap();
            let after = plan_view_from(&confirm_plan(), &[], day(today), &confirmed).unwrap();
            // 확인하면 나간 돈이 되어 지금 남은 돈이 줄고(오늘 기준), 기간 끝 예상(=safe의 끝)은 같다.
            assert_eq!(after.balance.now, 500_000 - 60_000, "{today}");
            assert_eq!(after.balance.safe, before.balance.safe, "{today}");
        }
        // 날짜가 되기 전에 미리 냈어도(12/15) 확인한 날부터 빠진다
        let early = plan_view_from(&confirm_plan(), &[], day("2026-12-15"), &confirmed).unwrap();
        assert_eq!(early.balance.now, 440_000);
    }

    #[test]
    fn non_checklist_items_still_follow_their_date() {
        let none = Default::default();
        let v = plan_view_from(&confirm_plan(), &[], day("2026-12-27"), &none).unwrap();
        // 회비(12/26)는 체크 대상이 아니라 날짜가 지나면 나간 것으로 본다. 보험은 확인 전이라 아직.
        assert_eq!(v.balance.now, 500_000 - 1_000);
    }

    #[tokio::test]
    async fn sync_helpers_set_balance_check_payments_and_reconcile() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        init_tables(&pool).await.unwrap();
        // 계획이 없으면 거절
        let at = DateTime::parse_from_rfc3339("2026-12-13T09:00:00+09:00").unwrap();
        assert!(set_current_balance(&pool, 1000, at).await.is_err());
        set_plan_json(&pool, &confirm_plan()).await.unwrap();
        // 범위 밖 금액은 거절, 정상이면 kept·balance_at만 바뀌고 나머지는 보존
        assert!(set_current_balance(&pool, -1, at).await.is_err());
        let (prev, prev_at) = set_current_balance(&pool, 420_000, at).await.unwrap();
        assert_eq!((prev, prev_at.as_deref()), (500_000, Some("2026-12-10T08:00:00+09:00")));
        let json = plan_json(&pool).await.unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!((v["kept"].as_i64(), v["balance_at"].as_str()), (Some(420_000), Some("2026-12-13T09:00:00+09:00")));
        assert_eq!(v["items"].as_array().unwrap().len(), 2, "일정은 그대로");

        // 납부 확인: 목록 → 확인 → 목록
        let list = payment_checks(&pool, day("2026-12-01"), day("2026-12-31")).await.unwrap();
        assert_eq!(list.iter().map(|c| (c.title.as_str(), c.confirmed)).collect::<Vec<_>>(), vec![("보험", false)]);
        assert!(check_payment(&pool, "없는|2026-12-20", true, day("2026-12-13")).await.is_err());
        check_payment(&pool, "보험|2026-12-20", true, day("2026-12-13")).await.unwrap();
        assert!(payment_checks(&pool, day("2026-12-01"), day("2026-12-31")).await.unwrap()[0].confirmed);
        check_payment(&pool, "보험|2026-12-20", false, day("2026-12-13")).await.unwrap();
        assert!(!payment_checks(&pool, day("2026-12-01"), day("2026-12-31")).await.unwrap()[0].confirmed);

        // 대조: 같은 금액·시각 ±3분은 같은 결제, 한 기록은 한 번만 짝이 된다
        let t = Utc.with_ymd_and_hms(2026, 12, 12, 1, 1, 0).unwrap(); // 10:01 KST
        insert_spend(&pool, t, "가 병원", 20_000, "체크카드", "의료").await.unwrap();
        let rows = vec![
            BankRow { at: t + chrono::Duration::seconds(30), amount: 20_000, merchant: "가 병원".into() },
            BankRow { at: t + chrono::Duration::seconds(40), amount: 20_000, merchant: "같은 금액 한 번 더".into() },
            BankRow { at: t, amount: 3_000, merchant: "없는 결제".into() },
        ];
        let (matched, missing) = reconcile_spends(&pool, &rows, 3).await.unwrap();
        assert_eq!((matched, missing), (vec![0], vec![1, 2]));
    }
}
