//! 은행 알림(문자·알림톡·앱 푸시) 원문을 받아 읽는다. 원문은 저장하지 않고 읽어 낸 값만 쓴다.
//!
//! - **대출 사전 안내**(광주은행 알림톡, 기업은행 문자): 대출 끝자리·출금일·원금·이자·합계를 `spend_notice`에 저장한다.
//!   체크리스트의 해당 회차는 계획 금액 대신 안내 금액(실제 금액)을 쓰고, 계획과 다르면 텔레그램으로 알린다.
//! - **카카오뱅크 체크카드 결제 알림**("카드 결제 5,300원 체크카드(1234) | 가맹점"): 지출로 기록한다(취소는 음수). 같은 금액이 3분 안에 이미 있으면(지갑 자동화·카카오페이 알림) 건너뛴다. 카카오뱅크 알림이 먼저 왔어도 카카오페이 기록이 뒤따르면 카카오페이가 우선(카드 줄을 지움, `spend::record`).
//! - **신한 앱 출금 알림**: 출금 금액이 `pay_to`가 신한은행인 체크리스트 회차(출금일 앞뒤 3일)의 합과 딱 맞으면 그 회차를 자동 체크한다.
//!   맞는 조합이 없거나 둘 이상이면 아무것도 하지 않는다(잘못 체크하느니 안 하는 쪽).
//! 알림 문구에 든 이름·계좌·대출번호는 저장하지 않는다(대출 끝자리만 쓴다).

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc};
use sqlx::{query, query_as, query_scalar, SqlitePool};

use crate::spend::{self, CheckOcc, Telegram};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// 대출 사전 안내
    LoanDue { bank: &'static str, loan_ref: String, due: NaiveDate, principal: Option<i64>, interest: Option<i64>, total: i64 },
    /// 신한 앱 출금 알림
    Withdrawal { amount: i64, /** 금액 뒤의 내용(받는 곳·거래 설명) */ desc: String, month: u32, day: u32 },
    /// 카카오뱅크 체크카드 결제 알림("카드 결제 5,300원 체크카드(1234) | 가맹점"). 취소면 `cancel`.
    CardPayment { amount: i64, merchant: String, card: String, cancel: bool },
}

/// 라벨 뒤의 첫 숫자(쉼표·통화 기호 건너뜀).
fn number_after(text: &str, label: &str) -> Option<i64> {
    let rest = &text[text.find(label)? + label.len()..];
    let mut digits = String::new();
    for c in rest.chars().take(24) {
        if c.is_ascii_digit() {
            digits.push(c);
        } else if c == ',' && !digits.is_empty() {
            continue;
        } else if !digits.is_empty() {
            break;
        }
    }
    digits.parse().ok()
}

fn digit_runs(s: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.extend(cur.parse::<i64>().ok());
            cur.clear();
        }
    }
    out
}

fn line_after<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let rest = &text[text.find(label)? + label.len()..];
    Some(rest.lines().next().unwrap_or("").trim())
}

fn parse_gwangju(text: &str) -> Option<Notice> {
    let at = text.find("원리금 출금일은")?;
    let head = &text[..at];
    let open = head.rfind('(')?;
    let loan_ref: String = head[open + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
    if loan_ref.len() < 3 {
        return None;
    }
    let runs = digit_runs(&text[at..].lines().next()?.to_string());
    let (y, m, d) = (*runs.first()?, *runs.get(1)?, *runs.get(2)?);
    let due = NaiveDate::from_ymd_opt(y as i32, m as u32, d as u32)?;
    let total = number_after(text, "합계")?;
    Some(Notice::LoanDue { bank: "광주", loan_ref, due, principal: number_after(text, "원금"), interest: number_after(text, "이자 :"), total })
}

fn parse_ibk(text: &str) -> Option<Notice> {
    let account = line_after(text, "대출계좌:")?;
    // "091-***708-34-00031" → 끝 7자리 "3400031"
    let digits: String = account.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 7 {
        return None;
    }
    let loan_ref = digits[digits.len() - 7..].to_string();
    let runs = digit_runs(line_after(text, "이자납부일:")?);
    let (y, m, d) = (*runs.first()?, *runs.get(1)?, *runs.get(2)?);
    let due = NaiveDate::from_ymd_opt(y as i32, m as u32, d as u32)?;
    let total = number_after(text, "금액:")?;
    Some(Notice::LoanDue { bank: "기업", loan_ref, due, principal: number_after(text, "원금:"), interest: number_after(text, "이자:"), total })
}

fn parse_withdrawal(text: &str) -> Option<Notice> {
    let first = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    // 제목이 "출금"이거나 "출금 안내"처럼 출금으로 시작해야 한다("입금"·"입출금"은 아니다).
    if !first.starts_with("출금") {
        return None;
    }
    let after_first = &text[text.find("출금")? + "출금".len()..];
    let amount = number_after(&format!("원{after_first}"), "원")?;
    let date_line = text.lines().find(|l| l.contains("잔액"))?;
    let runs = digit_runs(date_line);
    let (m, d) = (*runs.first()?, *runs.get(1)?);
    NaiveDate::from_ymd_opt(2000, m as u32, d as u32)?;
    // 금액이 있는 줄에서 금액("800원") 뒤의 글자가 거래 내용이다.
    let desc = text.lines().find(|l| l.contains('원') && l.chars().next().is_some_and(|c| c.is_ascii_digit())).and_then(|l| l.split_once('원')).map_or(String::new(), |(_, rest)| rest.trim().to_string());
    Some(Notice::Withdrawal { amount, desc, month: m as u32, day: d as u32 })
}

/// 카카오뱅크 체크카드 결제 알림. 제목·본문 어디에 있든 "카드 결제 … 원 … | 가맹점" 한 덩어리를 찾는다. 가맹점이 없으면 `가맹점 미확인`.
fn parse_kakao_card(text: &str) -> Option<Notice> {
    let label = "카드 결제";
    let at = text.find(label)?;
    let rest = &text[at + label.len()..];
    let cancel = rest.trim_start().starts_with("취소");
    let amount = number_after(text, label)?;
    if amount <= 0 || !rest.contains('원') {
        return None;
    }
    // 실제 알림은 제목 "카드 결제 20,000원" + 본문 "체크카드(1234) | 가맹점"으로 따로 온다(iOS가 가맹점을 잘라 보이기도 한다).
    // 그래서 줄을 가리지 않고 라벨 뒤 전체에서 '|' 뒤(같은 줄 끝까지)를 가맹점으로, `체크카드(숫자)`를 카드로 읽는다.
    let merchant = rest
        .split_once('|')
        .map(|(_, m)| m.lines().next().unwrap_or("").trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "가맹점 미확인".to_string());
    let card = rest
        .find("체크카드(")
        .and_then(|i| {
            let digits: String = rest[i + "체크카드(".len()..].chars().take_while(|c| c.is_ascii_digit()).collect();
            (!digits.is_empty()).then_some(digits)
        })
        .map_or_else(|| "카카오뱅크".to_string(), |d| format!("카카오뱅크 체크카드({d})"));
    Some(Notice::CardPayment { amount, merchant, card, cancel })
}

/// 알림 원문을 읽는다. 모르는 형식이면 `None`.
pub fn parse(text: &str) -> Option<Notice> {
    if text.contains("카드 결제") && !text.trim_start().starts_with("출금") {
        if let Some(n) = parse_kakao_card(text) {
            return Some(n);
        }
    }
    if text.contains("광주은행") && text.contains("원리금 출금일은") {
        return parse_gwangju(text);
    }
    if text.contains("대출계좌:") && text.contains("이자납부일:") {
        return parse_ibk(text);
    }
    parse_withdrawal(text)
}

fn kst() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("valid offset")
}

/// 월·일만 있는 날짜에 연도를 붙인다(미래로 가면 작년).
pub fn with_year(month: u32, day: u32, today: NaiveDate) -> Option<NaiveDate> {
    let this = NaiveDate::from_ymd_opt(today.year(), month, day)?;
    if this > today + Duration::days(1) {
        NaiveDate::from_ymd_opt(today.year() - 1, month, day)
    } else {
        Some(this)
    }
}

/// 출금 알림의 거래 내용이 이 회차(대출 상환)로 갔다고 볼 만한가. 내용에 "대출"·"CMS"가 있거나 회차 이름의 은행 이름("광주은행 …" → "광주")이 있어야 하고,
/// 본인 계좌 이체 같은 "입출금"·"이체" 내용은 아니다. 내용이 비어 있으면 알 수 없으니 아니다.
pub fn destination_ok(title: &str, desc: &str) -> bool {
    let d = desc.trim();
    if d.is_empty() || d.contains("입출금") || d.contains("이체") {
        return false;
    }
    let bank = title.split_whitespace().next().unwrap_or("").trim_end_matches("은행");
    d.contains("대출") || d.contains("CMS") || (!bank.is_empty() && d.contains(bank))
}

/// 이름에 이 글자가 든 체크리스트 회차가 그 은행의 대출이다.
fn bank_matches(bank: &str, title: &str) -> bool {
    title.contains(bank)
}

/// 회차 후보 중 이 안내가 가리키는 것: ① 같은 은행·끝자리로 전에 매칭된 제목 ② 기업은행은 제목에 든 끝 7자리 ③ 금액이 같은 유일한 회차.
async fn find_title(pool: &SqlitePool, bank: &str, loan_ref: &str, total: i64, cands: &[CheckOcc]) -> sqlx::Result<Option<String>> {
    let earlier: Option<String> = query_scalar("SELECT title_key FROM spend_notice WHERE bank = ? AND loan_ref = ? AND title_key IS NOT NULL ORDER BY due_date DESC LIMIT 1")
        .bind(bank)
        .bind(loan_ref)
        .fetch_optional(pool)
        .await?;
    if let Some(t) = earlier.filter(|t| cands.iter().any(|c| &c.title == t)) {
        return Ok(Some(t));
    }
    if loan_ref.len() >= 7 {
        if let Some(c) = cands.iter().find(|c| c.title.contains(loan_ref)) {
            return Ok(Some(c.title.clone()));
        }
    }
    let same: Vec<&CheckOcc> = cands.iter().filter(|c| c.amount == total).collect();
    Ok(if same.len() == 1 { Some(same[0].title.clone()) } else { None })
}

pub struct Outcome {
    pub kind: &'static str,
    pub message: String,
    pub matched: Vec<String>,
}

fn won(n: i64) -> String {
    format!("{}원", spend::format_won(n))
}

/// 알림 원문을 처리한다. 읽을 수 없으면 `Ok(None)`.
pub async fn apply(pool: &SqlitePool, telegram: Option<&Telegram>, text: &str, now: DateTime<Utc>) -> sqlx::Result<Option<Outcome>> {
    let Some(notice) = parse(text) else { return Ok(None) };
    let today = now.with_timezone(&kst()).date_naive();
    let json = spend::plan_json(pool).await?.unwrap_or_default();
    match notice {
        Notice::LoanDue { bank, loan_ref, due, principal, interest, total } => {
            let cands: Vec<CheckOcc> = spend::checklist_occurrences(&json, due - Duration::days(4), due + Duration::days(4)).into_iter().filter(|c| bank_matches(bank, &c.title)).collect();
            let title = find_title(pool, bank, &loan_ref, total, &cands).await?;
            query(
                "INSERT INTO spend_notice (bank, loan_ref, due_date, principal, interest, total, title_key) VALUES (?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(bank, loan_ref, due_date) DO UPDATE SET principal = excluded.principal, interest = excluded.interest, total = excluded.total, title_key = excluded.title_key",
            )
            .bind(bank)
            .bind(&loan_ref)
            .bind(due.to_string())
            .bind(principal)
            .bind(interest)
            .bind(total)
            .bind(&title)
            .execute(pool)
            .await?;
            let planned = title.as_ref().and_then(|t| cands.iter().find(|c| &c.title == t)).map(|c| c.amount);
            let message = match (&title, planned) {
                (Some(t), Some(p)) if p != total => format!("🏦 {t}\n안내 금액 {} (계획 {}, {:+}원)", won(total), won(p), total - p),
                (Some(_), Some(_)) => String::new(),
                _ => format!("🏦 {bank}은행 대출 안내를 받았지만 어느 항목인지 찾지 못했어요. 합계 {} · 출금일 {due}", won(total)),
            };
            if !message.is_empty() {
                if let Some(t) = telegram {
                    let _ = t.send(&message).await;
                }
            }
            Ok(Some(Outcome { kind: "loan_due", message, matched: title.into_iter().collect() }))
        }
        Notice::CardPayment { amount, merchant, card, cancel } => {
            let signed = if cancel { -amount } else { amount };
            // 카카오페이 알림이 우선이다. 같은 결제의 카카오페이 알림이 곧 올 수 있으므로 잠깐 기다렸다가 적는다
            // (먼저 적고 알리면 같은 결제 알림이 두 번 간다). 그 사이 같은 금액이 이미 적혔으면 건너뛴다.
            if CARD_NOTICE_DELAY_SECS > 0 {
                let (pool, telegram) = (pool.clone(), telegram.cloned());
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(CARD_NOTICE_DELAY_SECS)).await;
                    if let Err(e) = record_card(&pool, telegram.as_ref(), signed, &merchant, &card, now).await {
                        eprintln!("[spend] 카드 알림 기록 실패: {e}");
                    }
                });
                return Ok(Some(Outcome { kind: "card_pending", message: String::new(), matched: vec![] }));
            }
            Ok(Some(record_card(pool, telegram, signed, &merchant, &card, now).await?))
        }
        Notice::Withdrawal { amount, desc, month, day } => {
            let Some(date) = with_year(month, day, today) else { return Ok(Some(Outcome { kind: "ignored", message: "날짜를 읽을 수 없어요".into(), matched: vec![] })) };
            let all = spend::checklist_occurrences(&json, date - Duration::days(4), date + Duration::days(4));
            let keys: Vec<String> = all.iter().map(|o| o.key.clone()).collect();
            let approvals = spend::check_approvals(pool, &keys).await?;
            let notices = matched_amounts(pool, date - Duration::days(7), date + Duration::days(7)).await?;
            // 아직 체크 안 된 신한 입금 회차, 안내 금액이 있으면 그 금액.
            let open: Vec<(String, i64)> = all
                .iter()
                .filter(|o| (o.actual - date).num_days().abs() <= 3 && o.pay_to.as_deref().is_some_and(|p| p.starts_with("신한")) && destination_ok(&o.title, &desc))
                .filter(|o| !approvals.get(&o.key).is_some_and(|g| g.iter().any(|(a, _)| a == spend::SINGLE_CHECK_ACTOR)))
                .map(|o| (o.key.clone(), notices.iter().find(|n| n.0 == o.title && (n.1 - o.actual).num_days().abs() <= 3).map_or(o.amount, |n| n.2)))
                .collect();
            let subsets = subsets_summing(&open, amount);
            if subsets.len() != 1 {
                return Ok(Some(Outcome { kind: "withdrawal_unmatched", message: String::new(), matched: vec![] }));
            }
            let mut titles = Vec::new();
            for idx in &subsets[0] {
                let key = &open[*idx].0;
                spend::set_approval(pool, key, spend::SINGLE_CHECK_ACTOR, true).await?;
                let title = key.rsplit_once('|').map_or(key.as_str(), |(t, _)| t).to_string();
                spend::audit(pool, "시스템", "출납 자동 체크", &format!("{title} (신한 출금 알림)")).await;
                titles.push(title);
            }
            let message = format!("✅ 출금 확인 {}\n{}", won(amount), titles.join("\n"));
            if let Some(t) = telegram {
                let _ = t.send(&message).await;
            }
            Ok(Some(Outcome { kind: "withdrawal_checked", message, matched: titles }))
        }
    }
}

/// 크기 4 이하의 부분집합 중 합이 `target`인 것(인덱스 목록)들.
pub fn subsets_summing(items: &[(String, i64)], target: i64) -> Vec<Vec<usize>> {
    let n = items.len().min(12);
    let mut out = Vec::new();
    for mask in 1u32..(1 << n) {
        if mask.count_ones() > 4 {
            continue;
        }
        let idx: Vec<usize> = (0..n).filter(|i| mask & (1 << i) != 0).collect();
        if idx.iter().map(|i| items[*i].1).sum::<i64>() == target {
            out.push(idx);
        }
    }
    out
}

/// 안내가 매칭된 회차의 (제목, 출금일, 합계).
pub async fn matched_amounts(pool: &SqlitePool, from: NaiveDate, to: NaiveDate) -> sqlx::Result<Vec<(String, NaiveDate, i64)>> {
    let rows: Vec<(String, String, i64)> = query_as("SELECT title_key, due_date, total FROM spend_notice WHERE title_key IS NOT NULL AND due_date >= ? AND due_date <= ? ORDER BY notice_id")
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().filter_map(|(t, d, a)| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok().map(|d| (t, d, a))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 금액·번호는 모두 지어낸 값이다.
    const GWANGJU: &str = "[광주은행]\n유*양고객님 안녕하십니까.\n테스트론(무증빙)(1234)의 원리금 출금일은 2026년 12월 01일입니다.\n\n▶ 원금 : ￦50,000\n▶ 이자 : ￦10,000\n▶ 합계 : ￦60,000\n▶ 입금계좌 : 가은행 111***222\n\n※ 안내문";
    const IBK: &str = "[IBK기업은행_대출이자안내]\n[Web발신]\n○ 대출계좌: 000-***000-11-22222\n○ 이자납부일: 2026 .12.10\n○ 금액: 100,109원(원금: 100,000원 이자: 109원)\n○ 대출잔액(발송일기준): 1,000,000원\n○ 금리: 1％\n";
    const SHINHAN: &str = "출금\n800원 홍길동 입출금(0000)\n12.09 15:30 잔액  2,004원";

    #[test]
    fn parses_the_three_formats() {
        assert_eq!(parse(GWANGJU), Some(Notice::LoanDue { bank: "광주", loan_ref: "1234".into(), due: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), principal: Some(50_000), interest: Some(10_000), total: 60_000 }));
        assert_eq!(parse(IBK), Some(Notice::LoanDue { bank: "기업", loan_ref: "1122222".into(), due: NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(), principal: Some(100_000), interest: Some(109), total: 100_109 }));
        assert_eq!(parse(SHINHAN), Some(Notice::Withdrawal { amount: 800, desc: "홍길동 입출금(0000)".into(), month: 12, day: 9 }));
    }

    #[test]
    fn other_texts_are_not_notices() {
        assert_eq!(parse("입금\n800원 홍길동 입출금(0000)\n12.09 15:30 잔액  2,004원"), None);
        assert_eq!(parse("그냥 문자"), None);
        assert_eq!(parse("출금"), None);
        assert_eq!(parse("입출금\n800원 홍길동 입출금(0000)\n12.09 15:30 잔액  2,004원"), None);
    }

    #[test]
    fn withdrawal_title_may_have_extra_words() {
        assert!(matches!(parse("출금 안내\n800원 가은행대출관 CMS지급\n12.09 15:30 잔액  2,004원"), Some(Notice::Withdrawal { amount: 800, .. })));
    }

    #[test]
    fn destination_must_look_like_a_loan_payment() {
        assert!(destination_ok("가은행 원리금 ①", "가은행대출관 CMS지급"));
        assert!(destination_ok("신한 신규대출 이자", "대출이자"));
        assert!(destination_ok("광주은행 원리금 ①", "광주은행대출관"));
        assert!(!destination_ok("광주은행 원리금 ①", "홍길동 입출금(0000)"), "본인 이체는 아니다");
        assert!(!destination_ok("광주은행 원리금 ①", "스타벅스"));
        assert!(!destination_ok("광주은행 원리금 ①", ""), "내용이 없으면 알 수 없다");
    }

    #[test]
    fn subset_sum_finds_combinations() {
        let items = vec![("a".to_string(), 360_000), ("b".to_string(), 68_000), ("c".to_string(), 236_000)];
        assert_eq!(subsets_summing(&items, 428_000), vec![vec![0, 1]]);
        assert_eq!(subsets_summing(&items, 1), Vec::<Vec<usize>>::new());
        let dup = vec![("a".to_string(), 5), ("b".to_string(), 5)];
        assert_eq!(subsets_summing(&dup, 5).len(), 2, "같은 금액이 둘이면 모호하다");
    }

    #[test]
    fn year_is_attached_and_rolls_back_in_january() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        assert_eq!(with_year(12, 31, today), NaiveDate::from_ymd_opt(2026, 12, 31));
        assert_eq!(with_year(1, 2, today), Some(today));
    }

    #[test]
    fn kakao_card_payment_notice_is_read() {
        let n = parse("카드 결제 5,300원 체크카드(1234) | 지에스(GS)25 구로지").unwrap();
        assert_eq!(n, Notice::CardPayment { amount: 5300, merchant: "지에스(GS)25 구로지".into(), card: "카카오뱅크 체크카드(1234)".into(), cancel: false });
        // 실제 알림 모양: 제목과 본문이 따로 온다(2026-12-12 캡처)
        assert_eq!(
            parse("카드 결제 20,000원\n체크카드(1234) | 가 병원 본점"),
            Some(Notice::CardPayment { amount: 20000, merchant: "가 병원 본점".into(), card: "카카오뱅크 체크카드(1234)".into(), cancel: false })
        );
        assert!(matches!(parse("카드 결제 취소 5,300원 체크카드(1234) | 우지커피"), Some(Notice::CardPayment { cancel: true, amount: 5300, .. })));
        // 신한 출금 알림과 섞이지 않는다
        assert!(matches!(parse(SHINHAN), Some(Notice::Withdrawal { .. })));
    }
}

/// 카카오뱅크 체크카드 알림이 카카오페이 알림을 기다리는 시간(초). 테스트에서는 기다리지 않는다.
const CARD_NOTICE_DELAY_SECS: u64 = if cfg!(test) { 0 } else { 40 };

/// 지갑(애플페이) 자동화·카카오페이 알림과 같은 결제를 두 번 적지 않는다: 같은 금액이 3분 안에 이미 있으면 건너뛴다(가맹점 표기는 서로 다르다).
async fn record_card(pool: &SqlitePool, telegram: Option<&Telegram>, signed: i64, merchant: &str, card: &str, now: DateTime<Utc>) -> sqlx::Result<Outcome> {
    let recent: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = ? AND spent_at >= ? AND spent_at <= ?")
        .bind(signed)
        .bind((now - Duration::minutes(3)).format("%Y-%m-%d %H:%M:%S").to_string())
        .bind((now + Duration::minutes(3)).format("%Y-%m-%d %H:%M:%S").to_string())
        .fetch_one(pool)
        .await?;
    if recent > 0 {
        return Ok(Outcome { kind: "card_duplicate", message: String::new(), matched: vec![] });
    }
    let rec = spend::record(pool, telegram, spend::NewSpend { merchant, amount: signed, card, spent_at: now, notify: true, check_duplicate: false }).await?;
    Ok(match rec {
        spend::Outcome::Recorded(r) => Outcome { kind: "card_recorded", message: r.message, matched: vec![r.category] },
        spend::Outcome::Duplicate(_) => Outcome { kind: "card_duplicate", message: String::new(), matched: vec![] },
    })
}
