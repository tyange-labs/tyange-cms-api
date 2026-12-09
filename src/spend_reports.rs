//! 소비 평가 보고서와 예산 추천. 평가 글은 서버가 쓰지 않는다 — Claude 스케줄러가 `get_cycle_analysis_data`로 지출을 읽고
//! `save_spend_report`로 저장한다. 여기서는 **분석에 쓸 숫자 계산**과 **저장·조회**, **카테고리 예산 추천**을 맡는다.
//!
//! - 주기: 돈 계획의 `cycle_start_day`(예: 10)일에 시작해 다음 달 같은 날 전날까지. 보고서는 주기 첫날에 직전 주기를 평가한다.
//! - 기준 데이터(`spend_baseline`): 서버에 결제 기록이 없던 기간의 카테고리별 합계(예: 예전 카드 명세서). **평균 계산에만** 쓰고
//!   결제 기록·잔액에는 섞지 않는다. 기간 안에서 고르게 쓴 것으로 보고 겹치는 날수만큼만 반영한다.

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, Utc};
use serde_json::{json, Value};
use sqlx::{query, query_as, query_scalar, SqlitePool};

use crate::spend;

/// 예산 추천의 기준 기간(일). 최근 이만큼의 소비를 월 환산한다.
pub const RECOMMEND_WINDOW_DAYS: i64 = 90;
/// 추천 예산 = 월 평균 × (1 + 여유) 를 5,000원 단위로 올림.
const RECOMMEND_MARGIN_PERCENT: i64 = 10;
const RECOMMEND_STEP: i64 = 5_000;

fn kst() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("valid offset")
}

pub fn kst_today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&kst()).date_naive()
}

fn d(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// 저장 형식(UTC) `[from, to)`로 바꾼 한국 날짜 구간(양 끝 포함 `start..=end`).
fn utc_range(start: NaiveDate, end: NaiveDate) -> Option<(String, String)> {
    let from = spend::kst_day_start_utc(&start.to_string())?;
    let to = spend::kst_day_start_utc(&(end + Duration::days(1)).to_string())?;
    Some((from, to))
}

/// 월급 주기 시작일(1~28). 돈 계획이 없으면 10일.
pub async fn cycle_start_day(pool: &SqlitePool) -> i64 {
    let json = spend::plan_json(pool).await.ok().flatten();
    json.and_then(|j| serde_json::from_str::<Value>(&j).ok())
        .and_then(|v| v.get("cycle_start_day").and_then(|d| d.as_i64()))
        .map_or(10, |n| n.clamp(1, 28))
}

/// `today`가 속한 주기 `[시작, 끝]`(양 끝 포함).
pub fn cycle_containing(today: NaiveDate, start_day: i64) -> (NaiveDate, NaiveDate) {
    let (start, next) = spend::cycle_of(today, start_day);
    (start, next - Duration::days(1))
}

/// 가장 최근에 끝난 주기(= 오늘이 속한 주기의 바로 앞 주기).
pub fn last_ended_cycle(today: NaiveDate, start_day: i64) -> (NaiveDate, NaiveDate) {
    let (start, _) = cycle_containing(today, start_day);
    cycle_containing(start - Duration::days(1), start_day)
}

pub async fn category_totals(pool: &SqlitePool, from: &str, to: &str) -> sqlx::Result<Vec<(String, i64, i64)>> {
    query_as("SELECT category, SUM(amount), COUNT(*) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY category ORDER BY SUM(amount) DESC")
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await
}

/// 기준 데이터를 `[start, end]`와 겹치는 날수 비율로 환산해 카테고리별로 합친다. `before`(KST 날짜)가 있으면 그 전 날짜만 인정한다.
pub async fn baseline_totals(pool: &SqlitePool, start: NaiveDate, end: NaiveDate, before: Option<NaiveDate>) -> sqlx::Result<Vec<(String, i64)>> {
    let rows: Vec<(String, String, String, i64)> = query_as("SELECT period_start, period_end, category, amount FROM spend_baseline").fetch_all(pool).await?;
    let mut map: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for (ps, pe, category, amount) in rows {
        let (Some(ps), Some(pe)) = (d(&ps), d(&pe)) else { continue };
        let pe = before.map_or(pe, |b| pe.min(b - Duration::days(1)));
        let lo = ps.max(start);
        let hi = pe.min(end);
        if hi < lo || pe < ps {
            continue;
        }
        let total_days = ((pe - ps).num_days() + 1) as f64;
        let overlap = ((hi - lo).num_days() + 1) as f64;
        *map.entry(category).or_insert(0.0) += amount as f64 * overlap / total_days;
    }
    Ok(map.into_iter().map(|(c, v)| (c, v.round() as i64)).collect())
}

/// 결제 기록이 있는 첫 날(KST). 기록이 없으면 `None`.
async fn live_from(pool: &SqlitePool) -> sqlx::Result<Option<NaiveDate>> {
    let first: Option<String> = query_scalar("SELECT date(MIN(spent_at), '+9 hours') FROM spend_log").fetch_one(pool).await?;
    Ok(first.as_deref().and_then(d))
}

/// 기준 데이터가 덮는 날수(겹치는 부분만, `live_from` 이전).
async fn baseline_days(pool: &SqlitePool, start: NaiveDate, end: NaiveDate, before: Option<NaiveDate>) -> sqlx::Result<i64> {
    let rows: Vec<(String, String)> = query_as("SELECT DISTINCT period_start, period_end FROM spend_baseline").fetch_all(pool).await?;
    let mut spans: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    for (ps, pe) in rows {
        let (Some(ps), Some(pe)) = (d(&ps), d(&pe)) else { continue };
        let pe = before.map_or(pe, |b| pe.min(b - Duration::days(1)));
        let (lo, hi) = (ps.max(start), pe.min(end));
        if hi >= lo {
            spans.push((lo, hi));
        }
    }
    spans.sort();
    let mut days = 0;
    let mut cur_end: Option<NaiveDate> = None;
    for (lo, hi) in spans {
        let lo = match cur_end {
            Some(e) if lo <= e => e + Duration::days(1),
            _ => lo,
        };
        if hi >= lo {
            days += (hi - lo).num_days() + 1;
            cur_end = Some(hi);
        }
    }
    Ok(days)
}

/// 구간 `[start, end]`의 카테고리별 소비(결제 기록 + 기준 데이터 환산)와 그 구간에서 데이터가 덮는 날수.
pub async fn combined_totals(pool: &SqlitePool, start: NaiveDate, end: NaiveDate) -> sqlx::Result<(std::collections::BTreeMap<String, i64>, i64)> {
    let mut map: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let live = live_from(pool).await?;
    if let Some((from, to)) = utc_range(start, end) {
        for (c, t, _) in category_totals(pool, &from, &to).await? {
            *map.entry(c).or_insert(0) += t;
        }
    }
    for (c, t) in baseline_totals(pool, start, end, live).await? {
        *map.entry(c).or_insert(0) += t;
    }
    let live_days = live.map_or(0, |lf| if end >= lf { (end - start.max(lf)).num_days() + 1 } else { 0 }).max(0);
    let covered = live_days + baseline_days(pool, start, end, live).await?;
    Ok((map, covered))
}

fn ceil_to(n: i64, step: i64) -> i64 {
    (n + step - 1) / step * step
}

pub struct Recommendation {
    pub category: String,
    /// 최근 기간의 월 환산 평균(원)
    pub average_monthly: i64,
    /// 추천 월 예산(평균 + 여유, 5,000원 단위 올림)
    pub suggested: i64,
    /// 지금 정해 둔 한도
    pub current_limit: Option<i64>,
}

pub struct RecommendationSet {
    pub window_start: NaiveDate,
    pub window_end: NaiveDate,
    /// 그 기간 중 데이터가 덮는 날수(90에 가까울수록 믿을 만하다)
    pub covered_days: i64,
    pub items: Vec<Recommendation>,
    /// 추천 예비비 = 카테고리 추천 예산 합의 `RESERVE_PERCENT`%(5,000원 단위 올림). 합이 0이면 0.
    pub reserve_suggested: i64,
    /// 지금 정해 둔 예비비 한도
    pub reserve_current: Option<i64>,
}

/// 최근 `RECOMMEND_WINDOW_DAYS`일의 소비로 카테고리별 월 예산을 추천한다.
pub async fn recommend(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<RecommendationSet> {
    let end = kst_today(now);
    let start = end - Duration::days(RECOMMEND_WINDOW_DAYS - 1);
    let (totals, covered) = combined_totals(pool, start, end).await?;
    let limits: std::collections::BTreeMap<String, i64> = spend::all_limits(pool).await?.into_iter().collect();
    let mut cats: std::collections::BTreeSet<String> = totals.keys().cloned().collect();
    cats.extend(limits.keys().cloned());
    // 미분류는 정리할 대상이고 예비비는 카테고리가 아니라서 카테고리 추천에서 뺀다.
    cats.remove(spend::DEFAULT_CATEGORY);
    cats.remove(spend::RESERVE_CATEGORY);
    let mut items = Vec::new();
    for category in cats {
        let total = totals.get(&category).copied().unwrap_or(0);
        let average = if covered > 0 { (total as f64 * 30.0 / covered as f64).round() as i64 } else { 0 };
        let suggested = if average > 0 { ceil_to(average * (100 + RECOMMEND_MARGIN_PERCENT) / 100, RECOMMEND_STEP).max(RECOMMEND_STEP) } else { 0 };
        items.push(Recommendation { category: category.clone(), average_monthly: average, suggested, current_limit: limits.get(&category).copied() });
    }
    items.sort_by(|a, b| b.average_monthly.cmp(&a.average_monthly).then_with(|| a.category.cmp(&b.category)));
    let sum: i64 = items.iter().map(|i| i.suggested).sum();
    let reserve_suggested = if sum > 0 { ceil_to(sum * spend::RESERVE_PERCENT / 100, RECOMMEND_STEP).max(RECOMMEND_STEP) } else { 0 };
    Ok(RecommendationSet { window_start: start, window_end: end, covered_days: covered, items, reserve_suggested, reserve_current: limits.get(spend::RESERVE_CATEGORY).copied() })
}

/// 주기 하나를 평가하는 데 필요한 숫자를 한 번에 모은다(Claude가 읽고 평가를 쓴다). 금액은 원 단위 정수.
pub async fn cycle_analysis(pool: &SqlitePool, start: NaiveDate, end: NaiveDate, now: DateTime<Utc>) -> sqlx::Result<Value> {
    let start_day = cycle_start_day(pool).await;
    let (from, to) = utc_range(start, end).unwrap_or_default();
    let days = (end - start).num_days() + 1;

    // 서버 결제 기록 + 기준 데이터(예전 카드 명세서를 일할로 환산한 근사치). 결제 기록이 시작되기 전 구간만 기준 데이터로 채운다.
    let recorded = category_totals(pool, &from, &to).await?;
    let live = live_from(pool).await?;
    let baseline = baseline_totals(pool, start, end, live).await?;
    let recorded_days = live.map_or(0, |lf| if end >= lf { (end - start.max(lf)).num_days() + 1 } else { 0 }).max(0);
    let baseline_covered_days = baseline_days(pool, start, end, live).await?;
    let mut merged: std::collections::BTreeMap<String, (i64, i64, i64)> = std::collections::BTreeMap::new(); // (기록, 근사, 기록 건수)
    for (c, t, n) in &recorded {
        let e = merged.entry(c.clone()).or_insert((0, 0, 0));
        e.0 += t;
        e.2 += n;
    }
    for (c, t) in &baseline {
        merged.entry(c.clone()).or_insert((0, 0, 0)).1 += t;
    }
    let mut totals: Vec<(String, i64, i64, i64)> = merged.into_iter().map(|(c, (r, b, n))| (c, r, b, n)).collect();
    totals.sort_by(|a, b| (b.1 + b.2).cmp(&(a.1 + a.2)));
    let recorded_total: i64 = totals.iter().map(|(_, r, _, _)| *r).sum();
    let baseline_total: i64 = totals.iter().map(|(_, _, b, _)| *b).sum();
    let total = recorded_total + baseline_total;
    let count: i64 = totals.iter().map(|(_, _, _, n)| *n).sum();
    let limits: std::collections::BTreeMap<String, i64> = spend::all_limits(pool).await?.into_iter().collect();
    // 예비비: 한도를 넘긴 카테고리의 초과분과 미분류 지출이 예비비에서 나간 것으로 본다(이 주기 기준).
    let reserve = limits.get(spend::RESERVE_CATEGORY).map(|reserve_limit| {
        let mut uses: Vec<(String, i64)> = totals
            .iter()
            .filter_map(|(c, r, b, _)| {
                let t = r + b;
                let over = if c == spend::DEFAULT_CATEGORY {
                    t
                } else if c == spend::RESERVE_CATEGORY {
                    0
                } else {
                    limits.get(c).map_or(0, |l| t - l)
                };
                (over > 0).then(|| (c.clone(), over))
            })
            .collect();
        uses.sort_by(|a, b| b.1.cmp(&a.1));
        let used: i64 = uses.iter().map(|u| u.1).sum();
        json!({ "limit": reserve_limit, "used": used, "remaining": reserve_limit - used, "uses": uses.iter().map(|(c, a)| json!({ "category": c, "amount": a })).collect::<Vec<_>>() })
    });
    let categories: Vec<Value> = totals
        .iter()
        .map(|(c, r, b, n)| {
            let t = r + b;
            let limit = limits.get(c).copied();
            json!({
                "category": c, "total": t, "recorded": r, "baseline_estimate": b, "recorded_count": n,
                "share_percent": if total > 0 { t * 100 / total } else { 0 },
                "monthly_limit": limit,
                "limit_used_percent": limit.filter(|l| *l > 0).map(|l| t * 100 / l),
            })
        })
        .collect();

    let daily: Vec<(String, i64, i64)> = query_as("SELECT date(spent_at, '+9 hours'), SUM(amount), COUNT(*) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY 1 ORDER BY 1")
        .bind(&from)
        .bind(&to)
        .fetch_all(pool)
        .await?;
    let spend_days = daily.len() as i64;
    let weekday: Vec<(String, i64, i64)> = query_as("SELECT strftime('%w', spent_at, '+9 hours'), SUM(amount), COUNT(*) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY 1 ORDER BY 1")
        .bind(&from)
        .bind(&to)
        .fetch_all(pool)
        .await?;
    let names = ["일", "월", "화", "수", "목", "금", "토"];
    let top: Vec<(String, i64, String, String)> = query_as("SELECT merchant, amount, datetime(spent_at, '+9 hours'), category FROM spend_log WHERE spent_at >= ? AND spent_at < ? AND amount > 0 ORDER BY amount DESC LIMIT 10")
        .bind(&from)
        .bind(&to)
        .fetch_all(pool)
        .await?;
    let repeats: Vec<(String, i64, i64, String)> = query_as("SELECT merchant, COUNT(*), SUM(amount), MIN(category) FROM spend_log WHERE spent_at >= ? AND spent_at < ? GROUP BY merchant HAVING COUNT(*) >= 3 ORDER BY SUM(amount) DESC LIMIT 10")
        .bind(&from)
        .bind(&to)
        .fetch_all(pool)
        .await?;
    // 분류 규칙에 걸리지 않아 `미분류`로 들어간 가맹점(이름과 횟수만 — 금액은 싣지 않는다). Claude가 규칙 추가를 제안하는 데 쓴다.
    let uncategorized: Vec<(String, i64)> = query_as("SELECT merchant, COUNT(*) FROM spend_log WHERE spent_at >= ? AND spent_at < ? AND category = ? GROUP BY merchant ORDER BY COUNT(*) DESC, merchant LIMIT 30")
        .bind(&from)
        .bind(&to)
        .bind(spend::DEFAULT_CATEGORY)
        .fetch_all(pool)
        .await?;
    let refunds: (i64, i64) = query_as("SELECT COALESCE(SUM(-amount), 0), COUNT(*) FROM spend_log WHERE spent_at >= ? AND spent_at < ? AND amount < 0").bind(&from).bind(&to).fetch_one(pool).await?;

    // 앞의 두 주기(결제 기록 + 기준 데이터)와 비교한다.
    let mut previous = Vec::new();
    let (mut ps, mut pe) = (start, end);
    for _ in 0..2 {
        let (s2, e2) = cycle_containing(ps - Duration::days(1), start_day);
        (ps, pe) = (s2, e2);
        let (map, covered) = combined_totals(pool, ps, pe).await?;
        let sum: i64 = map.values().sum();
        previous.push(json!({
            "start": ps.to_string(), "end": pe.to_string(), "covered_days": covered, "total": sum,
            "by_category": map.iter().map(|(c, t)| json!({ "category": c, "total": t })).collect::<Vec<_>>(),
        }));
    }
    let rec = recommend(pool, now).await?;

    Ok(json!({
        "cycle": { "start": start.to_string(), "end": end.to_string(), "days": days },
        "totals": { "spent": total, "recorded": recorded_total, "baseline_estimate": baseline_total, "payments": count, "spend_days": spend_days, "daily_average": if days > 0 { total / days } else { 0 }, "refunded": { "amount": refunds.0, "count": refunds.1 } },
        "coverage": { "cycle_days": days, "recorded_days": recorded_days, "baseline_days": baseline_covered_days, "uncovered_days": (days - recorded_days - baseline_covered_days).max(0) },
        "categories": categories,
        "reserve": reserve,
        "daily": daily.iter().map(|(day, t, n)| json!({ "date": day, "total": t, "count": n })).collect::<Vec<_>>(),
        "weekday": weekday.iter().map(|(w, t, n)| json!({ "weekday": names[w.parse::<usize>().unwrap_or(0) % 7], "total": t, "count": n })).collect::<Vec<_>>(),
        "largest_payments": top.iter().map(|(m, a, at, c)| json!({ "merchant": m, "amount": a, "at": at, "category": c })).collect::<Vec<_>>(),
        "repeat_merchants": repeats.iter().map(|(m, n, t, c)| json!({ "merchant": m, "count": n, "total": t, "category": c })).collect::<Vec<_>>(),
        "uncategorized_merchants": uncategorized.iter().map(|(m, n)| json!({ "merchant": m, "count": n })).collect::<Vec<_>>(),
        "previous_cycles": previous,
        "budget_recommendation": {
            "window": { "start": rec.window_start.to_string(), "end": rec.window_end.to_string(), "covered_days": rec.covered_days },
            "reserve": { "suggested": rec.reserve_suggested, "current_limit": rec.reserve_current },
            "items": rec.items.iter().map(|r| json!({ "category": r.category, "average_monthly": r.average_monthly, "suggested": r.suggested, "current_limit": r.current_limit })).collect::<Vec<_>>(),
        },
        "notes": "totals.spent 는 서버 결제 기록(recorded)과, 결제 기록이 없던 구간을 채운 기준 데이터(baseline_estimate, 예전 카드 명세서를 기간 안에서 고르게 쓴 것으로 일할 환산한 근사치)의 합이다. 건별 정보(daily·weekday·largest_payments·repeat_merchants)는 결제 기록 구간만 담긴다. coverage 의 uncovered_days 는 어느 쪽도 데이터가 없는 날수다. previous_cycles 는 결제 기록과 기준 데이터(예전 카드 명세서의 카테고리별 합계, 기간 안에서 고르게 쓴 것으로 환산)를 합친 값이고 covered_days 가 그 주기 중 데이터가 덮는 날수다. 예산(monthly_limit)은 월 단위이고 한 주기는 한 달쯤이다.",
    }))
}

// ───────────── 보고서 저장·조회 ─────────────

pub struct ReportRow {
    pub report_id: i64,
    pub cycle_start: String,
    pub cycle_end: String,
    pub title: String,
    pub body: String,
    pub created_at: String,
}

pub async fn save_report(pool: &SqlitePool, start: &str, end: &str, title: &str, body: &str) -> sqlx::Result<(i64, bool)> {
    let existed: Option<i64> = query_scalar("SELECT report_id FROM spend_report WHERE cycle_start = ?").bind(start).fetch_optional(pool).await?;
    query(
        "INSERT INTO spend_report (cycle_start, cycle_end, title, body) VALUES (?, ?, ?, ?)
         ON CONFLICT(cycle_start) DO UPDATE SET cycle_end = excluded.cycle_end, title = excluded.title, body = excluded.body, updated_at = CURRENT_TIMESTAMP",
    )
    .bind(start)
    .bind(end)
    .bind(title)
    .bind(body)
    .execute(pool)
    .await?;
    let id: i64 = query_scalar("SELECT report_id FROM spend_report WHERE cycle_start = ?").bind(start).fetch_one(pool).await?;
    Ok((id, existed.is_some()))
}

pub async fn list_reports(pool: &SqlitePool) -> sqlx::Result<Vec<ReportRow>> {
    query_as_report("SELECT report_id, cycle_start, cycle_end, title, '' as body, created_at FROM spend_report ORDER BY cycle_start DESC", pool, None).await
}

pub async fn get_report(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<ReportRow>> {
    Ok(query_as_report("SELECT report_id, cycle_start, cycle_end, title, body, created_at FROM spend_report WHERE report_id = ?", pool, Some(id)).await?.into_iter().next())
}

async fn query_as_report(sql: &str, pool: &SqlitePool, id: Option<i64>) -> sqlx::Result<Vec<ReportRow>> {
    let q = query_as::<_, (i64, String, String, String, String, String)>(sql);
    let rows = match id {
        Some(id) => q.bind(id).fetch_all(pool).await?,
        None => q.fetch_all(pool).await?,
    };
    Ok(rows.into_iter().map(|(report_id, cycle_start, cycle_end, title, body, created_at)| ReportRow { report_id, cycle_start, cycle_end, title, body, created_at }).collect())
}

/// 메인 화면 알림: 주기 첫날이면 직전 주기 보고서, 매월 1일이면 예산 안내.
pub struct Notices {
    pub report: Option<(i64, String, String, String)>,
    pub budget: bool,
}

pub async fn notices(pool: &SqlitePool, now: DateTime<Utc>) -> sqlx::Result<Notices> {
    let today = kst_today(now);
    let start_day = cycle_start_day(pool).await;
    let report = if today.day() as i64 == start_day {
        let (s, e) = last_ended_cycle(today, start_day);
        let row: Option<(i64, String, String, String)> = query_as("SELECT report_id, title, cycle_start, cycle_end FROM spend_report WHERE cycle_start = ?").bind(s.to_string()).fetch_optional(pool).await?;
        let _ = e;
        row
    } else {
        None
    };
    Ok(Notices { report, budget: today.day() == 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn cycles_start_on_the_start_day_and_the_last_ended_one_precedes_today() {
        assert_eq!(cycle_containing(dt("2026-12-09"), 10), (dt("2026-11-10"), dt("2026-12-09")));
        assert_eq!(cycle_containing(dt("2026-12-10"), 10), (dt("2026-12-10"), dt("2027-01-09")));
        assert_eq!(last_ended_cycle(dt("2026-12-10"), 10), (dt("2026-11-10"), dt("2026-12-09")));
        assert_eq!(last_ended_cycle(dt("2027-01-05"), 10), (dt("2026-11-10"), dt("2026-12-09")));
        assert_eq!(last_ended_cycle(dt("2027-01-10"), 10), (dt("2026-12-10"), dt("2027-01-09")));
    }

    #[test]
    fn rounds_budgets_up_to_five_thousand() {
        assert_eq!(ceil_to(31_000, 5_000), 35_000);
        assert_eq!(ceil_to(35_000, 5_000), 35_000);
        assert_eq!(ceil_to(1, 5_000), 5_000);
    }
}
