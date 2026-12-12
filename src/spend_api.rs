//! 소비 한도 알림 API. 로직·표는 `src/spend.rs`.
//!
//! - `POST /spend`: iPhone 단축어가 결제마다 부른다. 인증은 API 키 — 역할 `spend`(이 엔드포인트만)
//!   또는 `admin`. `user` 키·`spend` 키는 서로의 영역에 닿지 않는다(`ensure_content_writer`가 허용 목록이라
//!   `spend` 키는 글·이미지를 못 쓴다).
//! - `GET /spend/summary`: 관리자만(JWT 또는 admin 키). 이번 달 카테고리별 누적과 이번 주 합계.

use std::sync::Arc;

use chrono::Utc;
use poem::http::StatusCode;
use poem_openapi::{param::{Path, Query}, payload::Json, types::Any, Object, OpenApi};

use tyange_cms_api::auth::authorization::{ensure_dashboard, AuthGuard, AuthenticatedUser};
use crate::models::{ApiResponse, AppState};
use crate::spend_reports;
use crate::spend::{self, Level, NewSpend, Outcome, Telegram};

const MERCHANT_MAX_CHARS: usize = 200;
const CARD_MAX_CHARS: usize = 100;

pub struct SpendApi {
    pub state: Arc<AppState>,
    /// 꺼져 있으면(환경변수 없음) 기록만 하고 알림은 보내지 않는다.
    pub telegram: Option<Telegram>,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct SpendRequest {
    /// 가맹점명. 비우거나 생략하면 `가맹점 미확인`으로 기록한다(애플페이가 가맹점명을 주지 않는 경우).
    pub merchant: Option<String>,
    /// 금액. 숫자 또는 "5,000원" 같은 문자열 — 숫자만 읽는다. **앞에 `-`를 붙이면 취소·환불**로 기록해 지출에서 빼고 남은 돈에 더한다(예: "-3,000원").
    pub amount: Any<serde_json::Value>,
    /// 카드 이름(선택).
    pub card: Option<String>,
}

#[derive(Debug, Object)]
pub struct SpendResult {
    pub category: String,
    pub amount: i64,
    pub month_total: i64,
    pub month_limit: Option<i64>,
    pub week_total: i64,
    /// `normal` | `warn`(한도 80% 이상) | `over`(한도 이상)
    pub level: String,
    /// 텔레그램으로 보낸(보내려던) 알림 문구.
    pub message: String,
    /// 텔레그램 전송에 성공했는지. 결제 기록은 전송 실패와 무관하게 저장된다.
    pub notified: bool,
}

#[derive(Debug, Object)]
pub struct CategorySummary {
    pub category: String,
    pub month_total: i64,
    pub month_limit: Option<i64>,
    /// 한도 대비 정수 퍼센트(내림). 한도가 없으면 null.
    pub percent: Option<i64>,
    pub level: String,
}

#[derive(Debug, Object)]
pub struct SpendSummary {
    pub categories: Vec<CategorySummary>,
    pub week_total: i64,
}

#[derive(Debug, Object)]
pub struct SpendItem {
    pub spend_id: i64,
    /// 한국 시간 오프셋이 붙은 ISO. 예: `2026-12-07T15:43:00+09:00`
    pub spent_at: String,
    pub merchant: String,
    pub amount: i64,
    pub card: String,
    pub category: String,
}

#[derive(Debug, Object)]
pub struct SpendList {
    pub spends: Vec<SpendItem>,
}

#[derive(Debug, Object)]
pub struct LimitItem {
    pub category: String,
    /// 고정 금액 월 한도(원)
    pub monthly_limit: i64,
}

#[derive(Debug, Object)]
pub struct LimitList {
    pub limits: Vec<LimitItem>,
}

#[derive(Debug, Object)]
pub struct AuditItem {
    pub audit_id: i64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub summary: String,
}

#[derive(Debug, Object)]
pub struct AuditList {
    pub audit: Vec<AuditItem>,
}

/// 일정 한 줄. `expense`는 가용 금액에서 빼는 지출, `income`은 입금, `info`는 알림용.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Object)]
pub struct PlanItem {
    /// `YYYY-MM-DD`(한국 날짜)
    pub date: String,
    pub title: String,
    /// 입금은 +, 지출은 -
    pub amount: i64,
    /// `expense` | `income` | `info`
    pub kind: String,
    /// 미리 알림: 실제 날짜의 며칠 전에 텔레그램으로 알릴지(예: `[3, 1]`, 1~30일, 최대 3개). 없으면 알리지 않는다.
    #[serde(default)]
    pub remind_days: Option<Vec<i64>>,
    /// 영업일 보정: `next`(비영업일이면 다음 영업일 — 출금), `prev`(이전 영업일 — 급여). 알림 날짜 계산에만 쓴다.
    #[serde(default)]
    pub bizday: Option<String>,
    /// 입금해야 할 계좌(`은행명 계좌번호`). 미리 알림에 복사하기 쉽게 실린다.
    #[serde(default)]
    pub pay_to: Option<String>,
    /// 출납 체크리스트에 올릴지(반드시 내야 하는 돈). 켜면 회차마다 승인을 모은다.
    #[serde(default)]
    pub checklist: Option<bool>,
    /// 캘린더에서 어느 층(`income`·`loan`·`fixed`·`card`)에 보일지. 비우면 종류와 제목으로 추정한다. 표시 전용이라 잔액 계산에는 영향이 없다.
    #[serde(default)]
    pub layer: Option<String>,
    /// 반복: 없으면 한 번만, `monthly`면 `date`의 일(日)에 매달(짧은 달은 말일). `date`부터 시작한다.
    #[serde(default)]
    pub repeat: Option<String>,
    /// 이미 카드대금 안에 들어 있는 항목(예: 카드 할부). 예산 화면의 고정비용에는 더하지만 캘린더에서는 카드대금과 겹쳐 두 번 보이지 않게 숨긴다. 표시 전용이다.
    #[serde(default)]
    pub in_card: Option<bool>,
    /// 이 항목이 포함돼 있는 카드대금(부모)의 이름. 있으면 자식 항목이다 — 캘린더에는 부모(카드대금)만 보이고, 예산 화면은 부모 아래에 자식을 묶어 보이며, 고정비용 합에는 그대로 더한다. `in_card`를 대신한다(`in_card: true`도 계속 자식으로 본다).
    #[serde(default)]
    pub parent: Option<String>,
}

/// 사용자가 정한 돈 계획. 금액은 코드·저장소가 아니라 DB에만 둔다.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Object)]
pub struct Plan {
    /// 월급일(주기가 시작하는 날), 1~28
    pub cycle_start_day: i64,
    /// 한 주기 용돈 목표(원)
    pub allowance_target: i64,
    /// 월급에서 남기는 금액(원)
    pub kept: i64,
    /// 이미 갖고 있는 보유금(원)
    pub holding: i64,
    pub items: Vec<PlanItem>,
    pub next_kept_note: Option<String>,
    /// 대시보드가 보여 줄 기간의 첫날(`YYYY-MM-DD`, 포함). `period_end`와 함께 넣거나 함께 비운다.
    #[serde(default)]
    pub period_start: Option<String>,
    /// 기간의 마지막 날(`YYYY-MM-DD`, 포함). 시작보다 빠르면 안 되고 기간은 400일 이하.
    #[serde(default)]
    pub period_end: Option<String>,
    /// `kept`를 센 시각(RFC 3339, 예: `2026-12-07T20:45:00+09:00`). 있으면 `kept`는 그 시각의 잔액이고
    /// 화면은 그 이후의 결제·일정만 반영한다. 없으면 `kept`는 기간 시작 때 가진 돈이다.
    #[serde(default)]
    pub balance_at: Option<String>,
}

#[derive(Debug, Object)]
pub struct ApprovalItem {
    /// 승인자 표시 이름
    pub label: String,
    /// 승인한 시각(KST ISO). 아직이면 null.
    pub at: Option<String>,
}

#[derive(Debug, Object)]
pub struct ChecklistItem {
    /// 회차 키(승인·취소 때 그대로 보낸다)
    pub key: String,
    pub title: String,
    pub amount: i64,
    /// 일정에 적힌 날짜
    pub nominal: String,
    /// 영업일 보정을 거친 실제 날짜
    pub actual: String,
    pub pay_to: Option<String>,
    pub approvals: Vec<ApprovalItem>,
    /// 모든 승인자가 승인했다
    pub confirmed: bool,
    /// 지금 이 키의 주인이 이미 승인했는지
    pub approved_by_me: bool,
}

#[derive(Debug, Object)]
pub struct Checklist {
    pub items: Vec<ChecklistItem>,
    /// 이 키가 승인자인지(아니면 목록만 볼 수 있다)
    pub can_approve: bool,
    /// 이 키의 표시 이름(승인자일 때)
    pub me: Option<String>,
    /// true면 한 사람이 체크만 하는 단순 방식(승인자·2인 승인 없음)
    pub simple: bool,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct NoticeRequest {
    /// 은행 알림 원문(광주은행 알림톡, 기업은행 문자, 신한 앱 출금 알림, 카카오뱅크 체크카드 결제 알림)의 본문
    pub text: String,
    /// 알림 제목(신한 앱 출금 알림은 제목이 "출금"이고 본문이 금액 줄이다). 있으면 본문 앞에 한 줄로 붙여 읽는다.
    pub title: Option<String>,
}

#[derive(Debug, Object)]
pub struct NoticeResult {
    /// loan_due(대출 사전 안내) · withdrawal_checked(출금 알림으로 자동 체크) · withdrawal_unmatched(맞는 항목 없음) · ignored
    pub kind: String,
    pub message: String,
    pub matched: Vec<String>,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct ApproveRequest {
    pub key: String,
}

#[derive(Debug, Object)]
pub struct SectionItem {
    pub id: String,
    pub label: String,
    /// 이 키로 볼 수 있는지
    pub visible: bool,
}

/// 옛 화면용(섹션 목록). 새 화면은 `GET /spend/permissions`를 쓴다.
#[derive(Debug, Object)]
pub struct SectionList {
    pub role: String,
    pub sections: Vec<SectionItem>,
    pub can_edit_plan: bool,
}

#[derive(Debug, Object)]
pub struct PermissionItem {
    /// `자원:동작` (예: `calendar:read`)
    pub id: String,
    pub label: String,
    pub granted: bool,
}

#[derive(Debug, Object)]
pub struct PermissionList {
    /// 이 키의 역할(`admin`·`dashboard`·`partner`)
    pub role: String,
    pub permissions: Vec<PermissionItem>,
}

#[derive(Debug, Object)]
pub struct ReportSummary {
    pub report_id: i64,
    pub cycle_start: String,
    pub cycle_end: String,
    pub title: String,
    /// 저장한 시각(KST ISO)
    pub created_at: String,
}

#[derive(Debug, Object)]
pub struct ReportDetail {
    pub report_id: i64,
    pub cycle_start: String,
    pub cycle_end: String,
    pub title: String,
    /// 평가 본문(마크다운)
    pub body: String,
    pub created_at: String,
}

#[derive(Debug, Object)]
pub struct ReportList {
    pub reports: Vec<ReportSummary>,
}

#[derive(Debug, Object)]
pub struct RecommendationItem {
    pub category: String,
    /// 기준 기간의 월 환산 평균(원)
    pub average_monthly: i64,
    /// 추천 월 예산(평균 + 여유 10%, 5,000원 단위 올림). 평균이 0이면 0.
    pub suggested: i64,
    pub current_limit: Option<i64>,
}

#[derive(Debug, Object)]
pub struct Recommendations {
    pub window_start: String,
    pub window_end: String,
    /// 기준 기간 중 데이터가 덮는 날수
    pub covered_days: i64,
    pub items: Vec<RecommendationItem>,
    /// 추천 예비비(카테고리 추천 합의 10%)
    pub reserve_suggested: i64,
    pub reserve_current: Option<i64>,
    /// 필수(보호) 카테고리 이름들. 그 밖의 카테고리는 재량(한 숫자 `flex_current`)이다.
    pub essential: Vec<String>,
    /// 재량 한 숫자(월 예산). 정해 두지 않았으면 비어 있다.
    pub flex_current: Option<i64>,
}

#[derive(Debug, Object)]
pub struct EssentialUseView {
    pub category: String,
    pub limit: i64,
    pub spent: i64,
    /// 남은 한도(넘겨 쓴 만큼은 0 — 다른 데서 메우지 않는다)
    pub left: i64,
}

/// 쓸 수 있는 돈 = min(안전 잔액 − 필수 남은 한도, 재량 남은 한도).
#[derive(Debug, Object)]
pub struct SpendableView {
    pub flex_budget: Option<i64>,
    pub flex_spent: i64,
    pub flex_left: Option<i64>,
    pub essential: Vec<EssentialUseView>,
    pub essential_left: i64,
    pub safe: i64,
    pub cash_free: i64,
    pub spendable: i64,
    pub days_left: i64,
    pub per_day: i64,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct FlexRequest {
    /// 재량 한 숫자(월 예산, 원). 비우면 없앤다.
    pub flex_budget: Option<i64>,
}

#[derive(Debug, Object)]
pub struct FlexView {
    pub flex_budget: Option<i64>,
}

#[derive(Debug, Object)]
pub struct ReserveUse {
    pub category: String,
    pub amount: i64,
}

#[derive(Debug, Object)]
pub struct ReserveView {
    /// 예비비 한도가 정해져 있는지(false면 나머지는 0)
    pub set: bool,
    pub limit: i64,
    pub used: i64,
    pub remaining: i64,
    pub uses: Vec<ReserveUse>,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct LimitChange {
    pub category: String,
    /// 고정 금액 월 예산(원). 없으면 한도를 없앤다.
    pub monthly_limit: Option<i64>,
}

#[derive(Debug, serde::Deserialize, Object)]
pub struct LimitsRequest {
    pub limits: Vec<LimitChange>,
}

#[derive(Debug, Object)]
pub struct ReportNotice {
    pub report_id: i64,
    pub title: String,
    pub cycle_start: String,
    pub cycle_end: String,
}

#[derive(Debug, Object)]
pub struct NoticeList {
    /// 주기 첫날이면 직전 주기 평가 보고서(있을 때)
    pub report: Option<ReportNotice>,
    /// 매월 1일이면 true — 예산 정하기 안내
    pub budget: bool,
}

#[derive(Debug, Object)]
pub struct PlanBody {
    /// 저장된 계획. 아직 없으면 null.
    pub plan: Option<Plan>,
}

const MAX_LIST_LIMIT: i64 = 1000;
const DEFAULT_LIST_LIMIT: i64 = 200;
const MAX_PLAN_ITEMS: usize = 100;
const MAX_MONEY: i64 = 1_000_000_000;
const MAX_PERIOD_DAYS: i64 = 400;

/// `kst_day_start_utc`가 돌려주는 저장 형식(`YYYY-MM-DD HH:MM:SS`) 두 개 사이의 일수.
fn days_between_utc(from: &str, to: &str) -> i64 {
    let parse = |s: &str| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok();
    match (parse(from), parse(to)) {
        (Some(a), Some(b)) => (b - a).num_days(),
        _ => i64::MAX,
    }
}

fn valid_date(s: &str) -> bool {
    spend::kst_day_start_utc(s).is_some() && s.len() == 10
}

/// 계획 입력 검증. 틀린 곳이 있으면 사람이 읽을 메시지.
fn validate_plan(plan: &Plan) -> Result<(), String> {
    if !(1..=28).contains(&plan.cycle_start_day) {
        return Err("cycle_start_day 는 1~28 이어야 합니다.".into());
    }
    for (name, v) in [("allowance_target", plan.allowance_target), ("kept", plan.kept), ("holding", plan.holding)] {
        if !(0..=MAX_MONEY).contains(&v) {
            return Err(format!("{name} 은 0 이상 {MAX_MONEY} 이하여야 합니다."));
        }
    }
    if plan.items.len() > MAX_PLAN_ITEMS {
        return Err(format!("items 는 {MAX_PLAN_ITEMS}개 이하여야 합니다."));
    }
    for (i, item) in plan.items.iter().enumerate() {
        if !valid_date(&item.date) {
            return Err(format!("items[{i}].date 는 YYYY-MM-DD 여야 합니다."));
        }
        let title = item.title.trim();
        if title.is_empty() || title.chars().count() > 60 {
            return Err(format!("items[{i}].title 은 1~60자여야 합니다."));
        }
        if item.amount.abs() > MAX_MONEY {
            return Err(format!("items[{i}].amount 가 너무 큽니다."));
        }
        if let Some(days) = &item.remind_days {
            let mut sorted = days.clone();
            sorted.sort_unstable();
            sorted.dedup();
            if days.len() > 3 || sorted.len() != days.len() || days.iter().any(|d| !(1..=30).contains(d)) {
                return Err(format!("items[{i}].remind_days 는 1~30 사이의 서로 다른 값 최대 3개여야 합니다."));
            }
        }
        if item.bizday.as_deref().is_some_and(|b| !matches!(b, "next" | "prev")) {
            return Err(format!("items[{i}].bizday 는 비우거나 next, prev 여야 합니다."));
        }
        if item.layer.as_deref().is_some_and(|l| !matches!(l, "income" | "loan" | "fixed" | "card")) {
            return Err(format!("items[{i}].layer 는 비우거나 income, loan, fixed, card 여야 합니다."));
        }
        if item.repeat.as_deref().is_some_and(|r| r != "monthly") {
            return Err(format!("items[{i}].repeat 는 비우거나 monthly 여야 합니다."));
        }
        if !matches!(item.kind.as_str(), "expense" | "income" | "info") {
            return Err(format!("items[{i}].kind 는 expense, income, info 중 하나여야 합니다."));
        }
        if let Some(parent) = item.parent.as_deref().filter(|p| !p.trim().is_empty()) {
            if parent == item.title || !plan.items.iter().any(|o| o.title == parent && o.parent.as_deref().map_or(true, |p| p.trim().is_empty())) {
                return Err(format!("items[{i}].parent 는 같은 계획에 있는 다른 (자식이 아닌) 항목의 이름이어야 합니다."));
            }
        }
    }
    match (plan.period_start.as_deref(), plan.period_end.as_deref()) {
        (None, None) => {}
        (Some(a), Some(b)) => {
            let (Some(from), Some(to)) = (spend::kst_day_start_utc(a), spend::kst_day_start_utc(b)) else {
                return Err("period_start·period_end 는 YYYY-MM-DD 여야 합니다.".into());
            };
            if !valid_date(a) || !valid_date(b) {
                return Err("period_start·period_end 는 YYYY-MM-DD 여야 합니다.".into());
            }
            if from > to {
                return Err("period_end 는 period_start 보다 빠를 수 없습니다.".into());
            }
            if days_between_utc(&from, &to) > MAX_PERIOD_DAYS {
                return Err(format!("기간은 {MAX_PERIOD_DAYS}일 이하여야 합니다."));
            }
        }
        _ => return Err("period_start 와 period_end 는 함께 넣거나 함께 비워야 합니다.".into()),
    }
    if let Some(at) = plan.balance_at.as_deref() {
        if chrono::DateTime::parse_from_rfc3339(at).is_err() {
            return Err("balance_at 는 2026-12-07T20:45:00+09:00 같은 시각이어야 합니다.".into());
        }
    }
    if plan.next_kept_note.as_deref().is_some_and(|n| n.chars().count() > 200) {
        return Err("next_kept_note 는 200자 이하여야 합니다.".into());
    }
    Ok(())
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Normal => "normal",
        Level::Warn => "warn",
        Level::Over => "over",
    }
}

fn bad_request(message: &str) -> poem::Error {
    poem::Error::from_string(message.to_string(), StatusCode::BAD_REQUEST)
}

fn db_error(err: sqlx::Error) -> poem::Error {
    poem::Error::from_string(format!("소비 기록 실패: {err}"), StatusCode::INTERNAL_SERVER_ERROR)
}

/// `POST /spend`는 `spend` 키와 관리자만.
fn ensure_spend_writer(user: &AuthenticatedUser) -> poem::Result<()> {
    if matches!(user.role.as_str(), "spend" | "admin") {
        Ok(())
    } else {
        Err(poem::Error::from_string(
            "결제 기록 권한이 없습니다.",
            StatusCode::FORBIDDEN,
        ))
    }
}

fn amount_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// 일정이 캘린더의 어느 층인지(화면 `layerOfItem`과 같은 규칙): 지정한 `layer` → 입금=income, 알림=loan, '카드'가 든 지출=card, 나머지 지출=fixed.
fn item_layer(item: &PlanItem) -> &'static str {
    match item.layer.as_deref() {
        Some("income") => return "income",
        Some("loan") => return "loan",
        Some("fixed") => return "fixed",
        Some("card") => return "card",
        _ => {}
    }
    match item.kind.as_str() {
        "income" => "income",
        "info" => "loan",
        _ if item.title.contains("카드") => "card",
        _ => "fixed",
    }
}

impl SpendApi {
    /// 관리자·`dashboard` 키는 항상 통과. `partner` 키는 `any_of` 권한 중 하나라도 부여돼 있어야 통과. 그 밖의 역할은 403.
    async fn require(&self, user: &AuthenticatedUser, any_of: &[&str]) -> poem::Result<()> {
        match user.role.as_str() {
            "admin" | "dashboard" => Ok(()),
            "partner" => {
                let on = spend::partner_permissions(&self.state.db).await.map_err(db_error)?;
                if on.iter().any(|(id, _, v)| *v && any_of.contains(id)) {
                    Ok(())
                } else {
                    Err(poem::Error::from_string("이 화면을 볼 수 있는 권한이 없습니다.", StatusCode::FORBIDDEN))
                }
            }
            _ => Err(poem::Error::from_string("대시보드 권한이 없습니다.", StatusCode::FORBIDDEN)),
        }
    }

    /// 이 키가 권한 하나를 가졌는가(관리자·`dashboard`는 항상 참).
    async fn has(&self, user: &AuthenticatedUser, perm: &str) -> poem::Result<bool> {
        Ok(match user.role.as_str() {
            "admin" | "dashboard" => true,
            "partner" => spend::partner_permissions(&self.state.db).await.map_err(db_error)?.iter().any(|(id, _, v)| *v && *id == perm),
            _ => false,
        })
    }

    async fn set_check(&self, user: &AuthenticatedUser, key: &str, approve: bool) -> poem::Result<Json<ApiResponse<serde_json::Value>>> {
        self.require(user, &["checklist:approve"]).await?;
        let dual = spend::checklist_dual(&self.state.db).await.map_err(db_error)?;
        let name = spend::key_name(&self.state.db, user.api_key_id).await;
        // 단순 방식은 승인자 등록이 필요 없다(권한 `checklist:approve`만). 2인 방식은 등록된 승인자만.
        let actor_key = if dual {
            let approvers = spend::approvers(&self.state.db).await.map_err(db_error)?;
            let Some(me) = name.as_ref().and_then(|n| approvers.iter().find(|a| &a.key == n)) else {
                return Err(poem::Error::from_string("승인자로 등록된 키만 승인할 수 있습니다.", StatusCode::FORBIDDEN));
            };
            me.key.clone()
        } else {
            spend::SINGLE_CHECK_ACTOR.to_string()
        };
        let audit_actor = name.clone().unwrap_or_else(|| user.user_id.clone());
        // 키는 실제 체크리스트 회차여야 한다(`제목|일정 날짜`).
        let nominal = key.rsplit_once('|').and_then(|(_, d)| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).ok_or_else(|| bad_request("key 모양이 올바르지 않습니다."))?;
        let json = spend::plan_json(&self.state.db).await.map_err(db_error)?.unwrap_or_default();
        let known = spend::checklist_occurrences(&json, nominal - chrono::Duration::days(15), nominal + chrono::Duration::days(15)).iter().any(|o| o.key == key);
        if !known {
            return Err(bad_request("체크리스트에 없는 회차입니다."));
        }
        spend::set_approval(&self.state.db, key, &actor_key, approve).await.map_err(db_error)?;
        let title = key.rsplit_once('|').map_or(key, |(t, _)| t);
        let (on, off) = if dual { ("출납 승인", "출납 승인 취소") } else { ("출납 체크", "출납 체크 해제") };
        spend::audit(&self.state.db, &format!("키:{audit_actor}"), if approve { on } else { off }, &format!("{title} {nominal}")).await;
        Ok(Json(ApiResponse { status: true, data: Some(serde_json::json!({ "key": key, "approved": approve })), message: None }))
    }
}

#[OpenApi]
impl SpendApi {
    /// 결제 1건을 기록하고 카테고리별 월 한도와 비교해 텔레그램으로 알린다.
    #[oai(path = "/spend", method = "post")]
    async fn record_spend(
        &self,
        guard: AuthGuard,
        payload: Json<SpendRequest>,
    ) -> poem::Result<Json<ApiResponse<SpendResult>>> {
        ensure_spend_writer(&guard.0)?;
        let payload = payload.0;

        let merchant = payload.merchant.unwrap_or_default().trim().to_string();
        if merchant.chars().count() > MERCHANT_MAX_CHARS {
            return Err(bad_request("merchant는 200자 이하여야 합니다."));
        }
        let merchant = if merchant.is_empty() {
            spend::UNKNOWN_MERCHANT.to_string()
        } else {
            merchant
        };
        let card = payload.card.unwrap_or_default().trim().to_string();
        if card.chars().count() > CARD_MAX_CHARS {
            return Err(bad_request("card는 100자 이하여야 합니다."));
        }
        let amount = amount_text(&payload.amount.0)
            .and_then(|raw| spend::parse_signed_amount(&raw))
            .ok_or_else(|| bad_request("amount에서 0이 아닌 금액을 읽을 수 없습니다. (취소는 앞에 -를 붙여요)"))?;

        let outcome = spend::record(
            &self.state.db,
            self.telegram.as_ref(),
            NewSpend {
                merchant: &merchant,
                amount,
                card: &card,
                spent_at: Utc::now(),
                notify: true,
                // 단축어는 같은 가게에서 같은 금액을 연달아 결제할 수 있어 중복으로 막지 않는다.
                check_duplicate: false,
            },
        )
        .await
        .map_err(db_error)?;
        let Outcome::Recorded(r) = outcome else {
            unreachable!("중복 검사를 껐다");
        };

        Ok(Json(ApiResponse {
            status: true,
            data: Some(SpendResult {
                category: r.category,
                amount: r.amount,
                month_total: r.month_total,
                month_limit: r.month_limit,
                week_total: r.week_total,
                level: level_name(r.level).to_string(),
                message: r.message,
                notified: r.notified,
            }),
            message: None,
        }))
    }

    /// 은행 알림 원문을 읽는다. 대출 사전 안내는 체크리스트 금액을 안내 금액으로 바꾸고, 신한 출금 알림은 맞는 회차를 자동 체크한다. `spend` 키와 관리자만.
    #[oai(path = "/spend/notice", method = "post")]
    async fn post_notice(&self, guard: AuthGuard, body: Json<NoticeRequest>) -> poem::Result<Json<ApiResponse<NoticeResult>>> {
        ensure_spend_writer(&guard.0)?;
        let title = body.0.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let full = match title {
            Some(t) => format!("{t}\n{}", body.0.text),
            None => body.0.text.clone(),
        };
        if full.chars().count() > 4000 {
            return Err(bad_request("text 는 4000자 이하여야 합니다."));
        }
        let Some(out) = crate::spend_notices::apply(&self.state.db, self.telegram.as_ref(), &full, Utc::now()).await.map_err(db_error)? else {
            return Err(bad_request("읽을 수 없는 알림 형식입니다."));
        };
        Ok(Json(ApiResponse { status: true, data: Some(NoticeResult { kind: out.kind.to_string(), message: out.message, matched: out.matched }), message: None }))
    }

    /// 기간 안의 결제 목록(최신순). `from`·`to`는 한국 날짜 `YYYY-MM-DD`이고 `to`는 포함하지 않는다. 관리자·대시보드 키 전용.
    #[oai(path = "/spend", method = "get")]
    async fn list_spends(
        &self,
        guard: AuthGuard,
        from: Query<String>,
        to: Query<String>,
        limit: Query<Option<i64>>,
    ) -> poem::Result<Json<ApiResponse<SpendList>>> {
        self.require(&guard.0, &["kpi:read", "calendar:spend", "analysis:read", "payments:read"]).await?;
        let full = self.has(&guard.0, "payments:read").await?;
        let detail = full || self.has(&guard.0, "analysis:read").await?;
        let (Some(from_utc), Some(to_utc)) = (spend::kst_day_start_utc(&from.0), spend::kst_day_start_utc(&to.0)) else {
            return Err(bad_request("from·to 는 YYYY-MM-DD 여야 합니다."));
        };
        if from_utc >= to_utc {
            return Err(bad_request("from 은 to 보다 앞이어야 합니다."));
        }
        let limit = limit.0.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, MAX_LIST_LIMIT);
        let rows = spend::list_range(&self.state.db, &from_utc, &to_utc, limit).await.map_err(db_error)?;
        let spends: Vec<SpendItem> = if detail {
            rows.into_iter()
                .map(|r| SpendItem {
                    spend_id: r.spend_id,
                    spent_at: spend::kst_iso(&r.spent_at),
                    // 결제 내역 권한이 없으면 가맹점·카드는 가린다(금액·시각·분류는 분석 등에 필요하다).
                    merchant: if full { r.merchant } else { String::new() },
                    amount: r.amount,
                    card: if full { r.card } else { String::new() },
                    category: r.category,
                })
                .collect()
        } else {
            // 분석·결제 내역 권한이 없으면(캘린더·요약 카드만) 건별 시각·카테고리를 주지 않고 **날짜별 합계 한 줄**로 합친다.
            let mut by_day: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
            for r in rows {
                *by_day.entry(spend::kst_iso(&r.spent_at)[..10].to_string()).or_insert(0) += r.amount;
            }
            by_day
                .into_iter()
                .rev()
                .map(|(day, amount)| SpendItem { spend_id: 0, spent_at: format!("{day}T12:00:00+09:00"), merchant: String::new(), amount, card: String::new(), category: String::new() })
                .collect()
        };
        Ok(Json(ApiResponse { status: true, data: Some(SpendList { spends }), message: None }))
    }

    /// 카테고리 월 한도 전부. 관리자·대시보드 키 전용.
    #[oai(path = "/spend/limits", method = "get")]
    async fn list_limits(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<LimitList>>> {
        self.require(&guard.0, &["kpi:read", "analysis:read"]).await?;
        let limits = spend::all_limits(&self.state.db)
            .await
            .map_err(db_error)?
            .into_iter()
            .map(|(category, monthly_limit)| LimitItem { category, monthly_limit })
            .collect();
        Ok(Json(ApiResponse { status: true, data: Some(LimitList { limits }), message: None }))
    }

    /// 저장된 돈 계획. 아직 없으면 `plan: null`. 관리자·대시보드 키 전용.
    #[oai(path = "/spend/plan", method = "get")]
    async fn get_plan(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<PlanBody>>> {
        self.require(&guard.0, &["kpi:read", "calendar:spend", "calendar:income", "calendar:loan", "calendar:fixed", "calendar:card", "plan:write"]).await?;
        spend::expire_target(&self.state.db, Utc::now()).await.map_err(db_error)?;
        let mut plan = match spend::plan_json(&self.state.db).await.map_err(db_error)? {
            Some(json) => serde_json::from_str::<Plan>(&json).ok(),
            None => None,
        };
        // 파트너에게는 권한이 있는 만큼만: 입금 계좌는 체크리스트 화면에서만, 잔액·목표는 요약 카드 권한이 있을 때만.
        if guard.0.role == "partner" {
            if let Some(p) = plan.as_mut() {
                for item in &mut p.items {
                    item.pay_to = None;
                }
                if !self.has(&guard.0, "kpi:read").await? && !self.has(&guard.0, "plan:write").await? {
                    // 잔액 계산이 필요 없는 키(캘린더만)는 **허용된 캘린더 층의 일정만** 받는다.
                    let allowed: Vec<&str> = spend::partner_permissions(&self.state.db)
                        .await
                        .map_err(db_error)?
                        .into_iter()
                        .filter(|(id, _, v)| *v && id.starts_with("calendar:"))
                        .map(|(id, _, _)| id)
                        .collect();
                    p.items.retain(|i| allowed.contains(&format!("calendar:{}", item_layer(i)).as_str()));
                    p.kept = 0;
                    p.holding = 0;
                    p.allowance_target = 0;
                    p.balance_at = None;
                    p.next_kept_note = None;
                }
            }
        }
        Ok(Json(ApiResponse { status: true, data: Some(PlanBody { plan }), message: None }))
    }

    /// 돈 계획을 통째로 저장한다(남기는 금액·보유금·일정). 관리자·대시보드 키 전용.
    #[oai(path = "/spend/plan", method = "put")]
    async fn put_plan(&self, guard: AuthGuard, body: Json<Plan>) -> poem::Result<Json<ApiResponse<PlanBody>>> {
        self.require(&guard.0, &["plan:write"]).await?;
        let mut plan = body.0;
        validate_plan(&plan).map_err(|m| bad_request(&m))?;
        for item in &mut plan.items {
            item.title = item.title.trim().to_string();
        }
        let json = serde_json::to_string(&plan).map_err(|e| {
            poem::Error::from_string(format!("계획 직렬화 실패: {e}"), StatusCode::INTERNAL_SERVER_ERROR)
        })?;
        spend::set_plan_json(&self.state.db, &json).await.map_err(db_error)?;
        let actor = spend::actor_label(&self.state.db, &guard.0.user_id, guard.0.api_key_id).await;
        let spend_items = plan.items.len();
        spend::audit(&self.state.db, &actor, "계획 저장", &format!("일정 {spend_items}건, 주기 시작일 {}일", plan.cycle_start_day)).await;
        Ok(Json(ApiResponse { status: true, data: Some(PlanBody { plan: Some(plan) }), message: None }))
    }

    /// 최근 변경 기록(최신순, 기본 50·최대 200). 누가·언제·무엇을. 금액 같은 상세 값은 싣지 않는다.
    #[oai(path = "/spend/audit", method = "get")]
    async fn list_audit(&self, guard: AuthGuard, limit: Query<Option<i64>>) -> poem::Result<Json<ApiResponse<AuditList>>> {
        self.require(&guard.0, &["history:read"]).await?;
        let limit = limit.0.unwrap_or(50).clamp(1, 200);
        let rows = spend::list_audit(&self.state.db, limit).await.map_err(db_error)?;
        let audit = rows
            .into_iter()
            .map(|r| AuditItem { audit_id: r.audit_id, at: spend::kst_iso(&r.at), actor: r.actor, action: r.action, summary: r.summary })
            .collect();
        Ok(Json(ApiResponse { status: true, data: Some(AuditList { audit }), message: None }))
    }

    /// 출납 체크리스트: `from`~`to`(양 끝 포함, 실제 출금일 기준, 기본은 이번 달)의 회차와 승인 현황. 관리자·대시보드 키 전용.
    #[oai(path = "/spend/checklist", method = "get")]
    async fn get_checklist(&self, guard: AuthGuard, from: Query<Option<String>>, to: Query<Option<String>>) -> poem::Result<Json<ApiResponse<Checklist>>> {
        self.require(&guard.0, &["checklist:read"]).await?;
        let (from, to) = spend::checklist_range(Utc::now(), from.0.as_deref(), to.0.as_deref()).map_err(|m| bad_request(&m))?;
        let json = spend::plan_json(&self.state.db).await.map_err(db_error)?.unwrap_or_default();
        let mut occ = spend::checklist_occurrences(&json, from, to);
        // 대출 사전 안내가 온 회차는 계획 금액 대신 안내 금액(실제 금액)을 쓴다.
        let notices = crate::spend_notices::matched_amounts(&self.state.db, from - chrono::Duration::days(7), to + chrono::Duration::days(7)).await.map_err(db_error)?;
        for o in occ.iter_mut() {
            if let Some(n) = notices.iter().rev().find(|n| n.0 == o.title && (n.1 - o.actual).num_days().abs() <= 3) {
                o.amount = n.2;
            }
        }
        let keys: Vec<String> = occ.iter().map(|o| o.key.clone()).collect();
        let approvals = spend::check_approvals(&self.state.db, &keys).await.map_err(db_error)?;
        if !spend::checklist_dual(&self.state.db).await.map_err(db_error)? {
            // 단순 방식: 체크 한 줄(누가 체크해도 같은 줄), 확정 = 체크됨.
            let can = self.has(&guard.0, "checklist:approve").await?;
            let items = occ
                .into_iter()
                .map(|o| {
                    let checked = approvals.get(&o.key).is_some_and(|g| g.iter().any(|(actor, _)| actor == spend::SINGLE_CHECK_ACTOR));
                    ChecklistItem { key: o.key, title: o.title, amount: o.amount, nominal: o.nominal.to_string(), actual: o.actual.to_string(), pay_to: o.pay_to, approvals: vec![], confirmed: checked, approved_by_me: checked }
                })
                .collect();
            return Ok(Json(ApiResponse { status: true, data: Some(Checklist { items, can_approve: can, me: None, simple: true }), message: None }));
        }
        let approvers = spend::approvers(&self.state.db).await.map_err(db_error)?;
        let me_actor = spend::key_name(&self.state.db, guard.0.api_key_id).await;
        let me = me_actor.as_ref().and_then(|n| approvers.iter().find(|a| &a.key == n));
        let items = occ
            .into_iter()
            .map(|o| {
                let given = approvals.get(&o.key).cloned().unwrap_or_default();
                let list: Vec<ApprovalItem> = approvers
                    .iter()
                    .map(|a| ApprovalItem { label: a.label.clone(), at: given.iter().find(|(actor, _)| actor == &a.key).map(|(_, at)| spend::kst_iso(at)) })
                    .collect();
                let confirmed = !approvers.is_empty() && list.iter().all(|a| a.at.is_some());
                let approved_by_me = me.is_some_and(|m| given.iter().any(|(actor, _)| actor == &m.key));
                ChecklistItem { key: o.key, title: o.title, amount: o.amount, nominal: o.nominal.to_string(), actual: o.actual.to_string(), pay_to: o.pay_to, approvals: list, confirmed, approved_by_me }
            })
            .collect();
        Ok(Json(ApiResponse { status: true, data: Some(Checklist { items, can_approve: me.is_some(), me: me.map(|m| m.label.clone()), simple: false }), message: None }))
    }

    /// 회차 하나에 내 승인을 남긴다(이미 했으면 그대로). 승인자로 등록된 키만 할 수 있다.
    #[oai(path = "/spend/checklist/approve", method = "post")]
    async fn approve_checklist(&self, guard: AuthGuard, body: Json<ApproveRequest>) -> poem::Result<Json<ApiResponse<serde_json::Value>>> {
        self.set_check(&guard.0, &body.0.key, true).await
    }

    /// 내 승인을 거둔다.
    #[oai(path = "/spend/checklist/unapprove", method = "post")]
    async fn unapprove_checklist(&self, guard: AuthGuard, body: Json<ApproveRequest>) -> poem::Result<Json<ApiResponse<serde_json::Value>>> {
        self.set_check(&guard.0, &body.0.key, false).await
    }

    /// 소비 평가 보고서 목록(주기 시작일 최신순). 본문은 싣지 않는다.
    #[oai(path = "/spend/reports", method = "get")]
    async fn list_reports(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<ReportList>>> {
        self.require(&guard.0, &["reports:read"]).await?;
        let rows = spend_reports::list_reports(&self.state.db).await.map_err(db_error)?;
        let reports = rows
            .into_iter()
            .map(|r| ReportSummary { report_id: r.report_id, cycle_start: r.cycle_start, cycle_end: r.cycle_end, title: r.title, created_at: spend::kst_iso(&r.created_at) })
            .collect();
        Ok(Json(ApiResponse { status: true, data: Some(ReportList { reports }), message: None }))
    }

    /// 보고서 한 건(본문 포함).
    #[oai(path = "/spend/reports/:id", method = "get")]
    async fn get_report(&self, guard: AuthGuard, id: Path<i64>) -> poem::Result<Json<ApiResponse<ReportDetail>>> {
        self.require(&guard.0, &["reports:read"]).await?;
        let Some(r) = spend_reports::get_report(&self.state.db, id.0).await.map_err(db_error)? else {
            return Err(poem::Error::from_string("보고서를 찾을 수 없습니다.", StatusCode::NOT_FOUND));
        };
        Ok(Json(ApiResponse {
            status: true,
            data: Some(ReportDetail { report_id: r.report_id, cycle_start: r.cycle_start, cycle_end: r.cycle_end, title: r.title, body: r.body, created_at: spend::kst_iso(&r.created_at) }),
            message: None,
        }))
    }

    /// 이번 달 예비비 현황(한도·사용·잔여와 충당한 내역).
    #[oai(path = "/spend/reserve", method = "get")]
    async fn get_reserve(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<ReserveView>>> {
        self.require(&guard.0, &["budgets:read", "budgets:write"]).await?;
        let view = match spend::reserve_status(&self.state.db, Utc::now()).await.map_err(db_error)? {
            Some(r) => ReserveView { set: true, limit: r.limit, used: r.used, remaining: r.remaining, uses: r.uses.into_iter().map(|(category, amount)| ReserveUse { category, amount }).collect() },
            None => ReserveView { set: false, limit: 0, used: 0, remaining: 0, uses: vec![] },
        };
        Ok(Json(ApiResponse { status: true, data: Some(view), message: None }))
    }

    /// 최근 90일 소비로 카테고리별 월 예산을 추천한다(결제 기록 + 기준 데이터).
    #[oai(path = "/spend/budget-recommendation", method = "get")]
    async fn get_recommendation(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<Recommendations>>> {
        self.require(&guard.0, &["budgets:read", "budgets:write"]).await?;
        let set = spend_reports::recommend(&self.state.db, Utc::now()).await.map_err(db_error)?;
        let items = set
            .items
            .into_iter()
            .map(|r| RecommendationItem { category: r.category, average_monthly: r.average_monthly, suggested: r.suggested, current_limit: r.current_limit })
            .collect();
        Ok(Json(ApiResponse {
            status: true,
            data: Some(Recommendations { window_start: set.window_start.to_string(), window_end: set.window_end.to_string(), covered_days: set.covered_days, items, reserve_suggested: set.reserve_suggested, reserve_current: set.reserve_current, essential: spend::ESSENTIAL_CATEGORIES.iter().map(|c| c.to_string()).collect(), flex_current: spend::flex_budget(&self.state.db).await.map_err(db_error)? }),
            message: None,
        }))
    }

    /// 지금 쓸 수 있는 돈과 하루 한도(필수는 보호하고 재량은 한 숫자로 본다). 돈 계획이 없으면 `data`가 비어 있다.
    #[oai(path = "/spend/spendable", method = "get")]
    async fn get_spendable(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<SpendableView>>> {
        self.require(&guard.0, &["kpi:read", "budgets:read", "budgets:write"]).await?;
        let data = spend::spendable(&self.state.db, Utc::now()).await.map_err(db_error)?.map(|s| SpendableView {
            flex_budget: s.flex_budget,
            flex_spent: s.flex_spent,
            flex_left: s.flex_left,
            essential: s.essential.into_iter().map(|e| EssentialUseView { category: e.category, limit: e.limit, spent: e.spent, left: e.left }).collect(),
            essential_left: s.essential_left,
            safe: s.safe,
            cash_free: s.cash_free,
            spendable: s.spendable,
            days_left: s.days_left,
            per_day: s.per_day,
        });
        Ok(Json(ApiResponse { status: true, data, message: None }))
    }

    /// 재량 한 숫자(월 예산)를 정한다. 비우면 없앤다.
    #[oai(path = "/spend/flex", method = "put")]
    async fn put_flex(&self, guard: AuthGuard, body: Json<FlexRequest>) -> poem::Result<Json<ApiResponse<FlexView>>> {
        self.require(&guard.0, &["budgets:write"]).await?;
        if body.0.flex_budget.is_some_and(|m| !(1..=spend::MAX_MONTHLY_LIMIT).contains(&m)) {
            return Err(bad_request("flex_budget 은 1 이상의 원 단위 정수여야 합니다."));
        }
        spend::set_flex_budget(&self.state.db, body.0.flex_budget).await.map_err(db_error)?;
        let actor = spend::actor_label(&self.state.db, &guard.0.user_id, guard.0.api_key_id).await;
        spend::audit(&self.state.db, &actor, "재량 예산 저장", if body.0.flex_budget.is_some() { "재량 한 숫자 변경" } else { "재량 한 숫자 해제" }).await;
        Ok(Json(ApiResponse { status: true, data: Some(FlexView { flex_budget: body.0.flex_budget }), message: None }))
    }

    /// 카테고리 예산(고정 금액)을 여러 개 한 번에 정한다. `monthly_limit`를 비우면 그 카테고리 한도를 없앤다.
    #[oai(path = "/spend/limits", method = "put")]
    async fn put_limits(&self, guard: AuthGuard, body: Json<LimitsRequest>) -> poem::Result<Json<ApiResponse<LimitList>>> {
        self.require(&guard.0, &["budgets:write"]).await?;
        if body.0.limits.is_empty() || body.0.limits.len() > 50 {
            return Err(bad_request("limits 는 1~50개여야 합니다."));
        }
        for l in &body.0.limits {
            let c = l.category.trim();
            if c.is_empty() || c.chars().count() > spend::CATEGORY_MAX_CHARS {
                return Err(bad_request(&format!("category 는 1~{}자여야 합니다.", spend::CATEGORY_MAX_CHARS)));
            }
            if l.monthly_limit.is_some_and(|m| !(1..=spend::MAX_MONTHLY_LIMIT).contains(&m)) {
                return Err(bad_request("monthly_limit 은 1 이상의 원 단위 정수여야 합니다."));
            }
        }
        for l in &body.0.limits {
            spend::set_limit(&self.state.db, l.category.trim(), l.monthly_limit).await.map_err(db_error)?;
        }
        let actor = spend::actor_label(&self.state.db, &guard.0.user_id, guard.0.api_key_id).await;
        spend::audit(&self.state.db, &actor, "예산 저장", &format!("카테고리 {}건", body.0.limits.len())).await;
        let limits = spend::all_limits(&self.state.db).await.map_err(db_error)?.into_iter().map(|(category, monthly_limit)| LimitItem { category, monthly_limit }).collect();
        Ok(Json(ApiResponse { status: true, data: Some(LimitList { limits }), message: None }))
    }

    /// 메인 화면 알림: 주기 첫날의 직전 주기 보고서, 매월 1일의 예산 안내. 권한이 없는 쪽은 비운다.
    #[oai(path = "/spend/notices", method = "get")]
    async fn get_notices(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<NoticeList>>> {
        let user = &guard.0;
        if !matches!(user.role.as_str(), "admin" | "dashboard" | "partner") {
            return Err(poem::Error::from_string("대시보드 권한이 없습니다.", StatusCode::FORBIDDEN));
        }
        let n = spend_reports::notices(&self.state.db, Utc::now()).await.map_err(db_error)?;
        let report = if self.has(user, "reports:read").await? {
            n.report.map(|(report_id, title, cycle_start, cycle_end)| ReportNotice { report_id, title, cycle_start, cycle_end })
        } else {
            None
        };
        let budget = n.budget && (self.has(user, "budgets:read").await? || self.has(user, "budgets:write").await?);
        Ok(Json(ApiResponse { status: true, data: Some(NoticeList { report, budget }), message: None }))
    }

    /// 이 키가 가진 권한 전부(`자원:동작`). 화면이 메뉴·블록·버튼을 정하는 데 쓰고 로그인 확인에도 쓴다. 대시보드 계열 키 모두 호출할 수 있다.
    #[oai(path = "/spend/permissions", method = "get")]
    async fn get_permissions(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<PermissionList>>> {
        let user = &guard.0;
        if !matches!(user.role.as_str(), "admin" | "dashboard" | "partner") {
            return Err(poem::Error::from_string("대시보드 권한이 없습니다.", StatusCode::FORBIDDEN));
        }
        let all = user.role != "partner";
        let rows = spend::partner_permissions(&self.state.db).await.map_err(db_error)?;
        let permissions = rows.into_iter().map(|(id, label, v)| PermissionItem { id: id.to_string(), label: label.to_string(), granted: all || v }).collect();
        Ok(Json(ApiResponse { status: true, data: Some(PermissionList { role: user.role.clone(), permissions }), message: None }))
    }

    /// 옛 화면용 섹션 목록(= 권한에서 계산). 배포 순서 때문에 한동안 유지한다.
    #[oai(path = "/spend/sections", method = "get")]
    async fn get_sections(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<SectionList>>> {
        let user = &guard.0;
        if !matches!(user.role.as_str(), "admin" | "dashboard" | "partner") {
            return Err(poem::Error::from_string("대시보드 권한이 없습니다.", StatusCode::FORBIDDEN));
        }
        let all = user.role != "partner";
        let rows = spend::partner_permissions(&self.state.db).await.map_err(db_error)?;
        let on = |p: &str| all || rows.iter().any(|(id, _, v)| *id == p && *v);
        let sections = [("kpi", "kpi:read"), ("calendar", "calendar:loan"), ("analysis", "analysis:read"), ("payments", "payments:read"), ("checklist", "checklist:read"), ("history", "history:read")]
            .into_iter()
            .map(|(id, perm)| SectionItem {
                id: id.to_string(),
                label: spend::permission_label(perm).unwrap_or(id).to_string(),
                // 캘린더는 층 권한 중 하나라도 있으면 보인다.
                visible: if id == "calendar" { spend::CALENDAR_PERMISSIONS.iter().any(|c| on(c)) } else { on(perm) },
            })
            .collect();
        Ok(Json(ApiResponse { status: true, data: Some(SectionList { role: user.role.clone(), sections, can_edit_plan: on("plan:write") }), message: None }))
    }

    /// 이번 달(KST) 카테고리별 누적과 한도 대비 비율, 이번 주 전체 합계. 관리자·대시보드 키 전용.
    #[oai(path = "/spend/summary", method = "get")]
    async fn spend_summary(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<SpendSummary>>> {
        self.require(&guard.0, &["kpi:read", "analysis:read"]).await?;
        let (rows, week_total) = spend::summary(&self.state.db, Utc::now()).await.map_err(db_error)?;
        let categories = rows
            .into_iter()
            .map(|r| CategorySummary {
                category: r.category,
                month_total: r.month_total,
                month_limit: r.month_limit,
                percent: r.percent,
                level: level_name(r.level).to_string(),
            })
            .collect();
        Ok(Json(ApiResponse {
            status: true,
            data: Some(SpendSummary { categories, week_total }),
            message: None,
        }))
    }
}
