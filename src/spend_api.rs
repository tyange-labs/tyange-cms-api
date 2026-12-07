//! 소비 한도 알림 API. 로직·표는 `src/spend.rs`.
//!
//! - `POST /spend`: iPhone 단축어가 결제마다 부른다. 인증은 API 키 — 역할 `spend`(이 엔드포인트만)
//!   또는 `admin`. `user` 키·`spend` 키는 서로의 영역에 닿지 않는다(`ensure_content_writer`가 허용 목록이라
//!   `spend` 키는 글·이미지를 못 쓴다).
//! - `GET /spend/summary`: 관리자만(JWT 또는 admin 키). 이번 달 카테고리별 누적과 이번 주 합계.

use std::sync::Arc;

use chrono::Utc;
use poem::http::StatusCode;
use poem_openapi::{payload::Json, types::Any, Object, OpenApi};

use tyange_cms_api::auth::authorization::{ensure_admin, AuthGuard, AuthenticatedUser};
use crate::models::{ApiResponse, AppState};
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
    /// 금액. 숫자 또는 "5,000원" 같은 문자열 — 숫자만 읽는다.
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
            .and_then(|raw| spend::parse_amount(&raw))
            .ok_or_else(|| bad_request("amount에서 1 이상의 금액을 읽을 수 없습니다."))?;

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

    /// 이번 달(KST) 카테고리별 누적과 한도 대비 비율, 이번 주 전체 합계. 관리자 전용.
    #[oai(path = "/spend/summary", method = "get")]
    async fn spend_summary(&self, guard: AuthGuard) -> poem::Result<Json<ApiResponse<SpendSummary>>> {
        ensure_admin(&guard.0)?;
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
