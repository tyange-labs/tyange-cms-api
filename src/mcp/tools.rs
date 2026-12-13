//! Claude가 부르는 CMS 도구. 글 저장 로직과 권한 확인은 HTTP 라우트와 같은 `crate::posts`를 쓴다.
//! 도구 결과는 Claude가 읽기 쉬운 JSON 텍스트로 돌려주고, 실패는 프로토콜 오류가 아니라 `is_error` 결과로
//! 돌려줘서 Claude가 이유를 보고 고쳐 다시 시도할 수 있게 한다.

use std::sync::Arc;

use poem::http::request::Parts;
use rmcp::handler::server::common::Extension;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::{Deserialize, Serialize};
use sqlx::{query, Row};
use tyange_cms_api::auth::api_key::{self, KeyError};
use tyange_cms_api::auth::authorization::AuthenticatedUser;

use super::images::{ImageRehoster, RehostReport};
use crate::models::{AppState, Tag, UpdatePostRequest, UploadPostRequest};
use crate::spend_reports;
use crate::spend::{self, NewSpend, Outcome, Telegram};
use crate::utils::parse_tags;

const DEFAULT_LIST_LIMIT: u32 = 20;
const MAX_LIST_LIMIT: u32 = 100;
const EXCERPT_CHARS: usize = 120;
const CONFIRM_PREVIEW_CHARS: usize = 30;

#[derive(Clone)]
pub struct CmsTools {
    state: Arc<AppState>,
    images: Arc<ImageRehoster>,
    /// 소비 한도 알림용. `TELEGRAM_*` 환경변수가 없으면 기록만 하고 알림은 보내지 않는다.
    telegram: Option<Telegram>,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListPostsArgs {
    /// `published`(공개), `draft`(초안), `all`(기본).
    pub status: Option<String>,
    /// 제목·본문에 이 글자가 들어간 글만.
    pub query: Option<String>,
    /// 최대 개수(기본 20, 최대 100). 최신순.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PostIdArgs {
    pub post_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TagArg {
    /// 태그 이름. 예: `rust`, `lovelog`.
    pub tag: String,
    /// 태그 분류. 예: `dev`, `general`. 기존 태그는 `list_tags`로 확인할 수 있다.
    pub category: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreatePostArgs {
    pub title: String,
    /// 마크다운 본문.
    pub content: String,
    /// 목록에 보이는 짧은 설명. 없으면 빈 문자열.
    pub description: Option<String>,
    /// `YYYY-MM-DD`. 없으면 오늘(한국 시간).
    pub published_at: Option<String>,
    pub tags: Option<Vec<TagArg>>,
    /// `draft`(기본) 또는 `published`. 사용자가 공개하라고 분명히 말했을 때만 `published`.
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdatePostArgs {
    pub post_id: String,
    /// 아래 필드는 바꿀 것만 보낸다. 보내지 않은 필드는 그대로 둔다.
    pub title: Option<String>,
    pub content: Option<String>,
    pub description: Option<String>,
    pub published_at: Option<String>,
    /// 보내면 태그 전체를 이 목록으로 바꾼다.
    pub tags: Option<Vec<TagArg>>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetStatusArgs {
    pub post_id: String,
    /// `published` 또는 `draft`.
    pub status: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeletePostArgs {
    pub post_id: String,
    /// 지울 글의 제목을 정확히. 제목이 없는 글은 본문 앞 30자를 정확히.
    pub confirm_title: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SectionKeyArgs {
    /// `meta`, `identity`, `featured_projects`, `career`, `intro`, `portfolio_pdf` 중 하나.
    pub section_key: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdateSectionArgs {
    pub section_key: String,
    /// 섹션 전체 내용(JSON). 일부만 보내면 나머지는 지워진다 — get_portfolio_section 결과를 고쳐서 통째로 보낸다.
    pub content: serde_json::Value,
    /// get_portfolio_section 이 준 updated_at 을 그대로. 그 뒤에 누가 고쳤으면 저장하지 않는다. 섹션이 아직 없으면 생략.
    pub base_updated_at: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RecordSpendArgs {
    /// 가맹점명. 예: `GS25 강남점`. 카테고리는 서버가 이 이름으로 분류한다.
    pub merchant: String,
    /// 금액(원, 1 이상 정수).
    pub amount: i64,
    /// 카드 이름. 현금이면 `현금`. 없으면 비움.
    pub card: Option<String>,
    /// 결제 시각(한국 시간). `YYYY-MM-DD HH:MM` 또는 `YYYY-MM-DD`(그날 12:00). 없으면 지금. 미래는 안 된다.
    pub spent_at: Option<String>,
    /// 텔레그램으로 한도 알림을 보낼지. 기본: 시각을 안 줬으면 보내고, 줬으면(지난 결제) 보내지 않는다.
    pub notify: Option<bool>,
    /// 같은 가맹점·같은 금액이 10분 안에 이미 있으면 기본은 저장하지 않고 알린다. 사용자가 진짜 한 번 더 쓴 거라고 확인해 주면 true.
    pub force: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RecordSpendsArgs {
    /// 등록할 결제 목록(1~100개). 각 항목은 record_spend 와 같다.
    pub items: Vec<RecordSpendArgs>,
}

const MAX_BATCH_SPENDS: usize = 100;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListSpendArgs {
    /// 가맹점명에 이 글자가 들어간 것만.
    pub query: Option<String>,
    /// 최대 개수(기본 20, 최대 100). 최신순.
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DeleteSpendArgs {
    /// list_spend 가 준 spend_id.
    pub spend_id: i64,
    /// 지울 결제의 가맹점명을 정확히(list_spend 결과 그대로).
    pub confirm_merchant: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateApiKeyArgs {
    /// 키 이름(1~50자). 어디에 쓰는 키인지 알아보게. 예: `iphone-shortcut`.
    pub name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RevokeApiKeyArgs {
    /// list_api_keys 가 준 api_key_id.
    pub api_key_id: i64,
    /// 폐기할 키의 이름을 정확히(list_api_keys 결과 그대로).
    pub confirm_name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CycleAnalysisArgs {
    /// 평가할 주기의 첫날(`YYYY-MM-DD`). 생략하면 가장 최근에 끝난 주기. 보내면 cycle_end 도 함께.
    pub cycle_start: Option<String>,
    /// 평가할 주기의 마지막 날(`YYYY-MM-DD`, 포함).
    pub cycle_end: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SaveReportArgs {
    /// 주기의 첫날(`YYYY-MM-DD`). 같은 첫날의 보고서가 있으면 덮어쓴다.
    pub cycle_start: String,
    /// 주기의 마지막 날(`YYYY-MM-DD`, 포함).
    pub cycle_end: String,
    /// 보고서 제목(1~80자). 예: `11/10~12/9 소비 평가`
    pub title: String,
    /// 평가 본문(마크다운, 1~20000자).
    pub body: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ApplyRecommendationArgs {
    /// 추천 예산을 그대로 등록할 카테고리. 생략하면 추천 금액이 있는 카테고리 전부.
    pub categories: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetPartnerPermissionArgs {
    /// 권한: kpi:read · calendar:read · analysis:read · payments:read · checklist:read · checklist:approve · history:read · plan:write (동작을 빼면 :read)
    pub permission: String,
    /// true면 부여하고 false면 거둔다.
    pub granted: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetSpendLimitArgs {
    /// 카테고리 이름. 예: `편의점`, `카페`. 없는 카테고리면 새로 만든다.
    pub category: String,
    /// 고정 금액 월 한도(원, 1 이상). 보내지 않으면 그 카테고리의 한도를 없앤다 — 알림에 "한도 없음"으로 표시된다. 예산은 고정 금액으로만 정한다.
    pub monthly_limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetCurrentBalanceArgs {
    /// 지금 가진 돈의 합(원, 0 이상). 신한·카카오뱅크처럼 쓰는 계좌들의 잔액을 더한 값.
    pub amount: i64,
    /// 이 금액을 센 시각(한국 시간) `YYYY-MM-DD HH:MM`. 거래내역서의 마지막 거래 시각이나 잔액을 본 시각. 없으면 지금. 미래는 안 된다. 이 시각 이전의 결제·일정은 이미 금액에 반영된 것으로 본다.
    pub counted_at: Option<String>,
    /// true면 바꾸지 않고 이전 값과 비교만 한다(기본 false).
    pub dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListPaymentChecksArgs {
    /// 실제 출금일 범위 시작 `YYYY-MM-DD`. 없으면 오늘−45일.
    pub from: Option<String>,
    /// 범위 끝(포함). 없으면 오늘+45일.
    pub to: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CheckPaymentArgs {
    /// list_payment_checks 가 준 key(`제목|일정 날짜`)를 그대로.
    pub key: String,
    /// 납부 확인(true, 기본) 또는 확인 취소(false).
    pub confirmed: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReconcileRow {
    /// 거래 시각(한국 시간) `YYYY-MM-DD HH:MM` 또는 `YYYY-MM-DD HH:MM:SS`.
    pub at: String,
    /// 금액(원). 출금·결제는 양수, 취소·환불은 음수.
    pub amount: i64,
    /// 가맹점·내용(답에 그대로 돌려준다).
    pub merchant: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReconcileSpendsArgs {
    /// 은행·카드 내역에서 읽은 결제 줄들(최대 300). 본인 계좌 간 이체는 빼고 보낸다.
    pub rows: Vec<ReconcileRow>,
    /// 같은 결제로 보는 시각 오차(분, 기본 3, 최대 30).
    pub tolerance_minutes: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetFlexBudgetArgs {
    /// 재량 한 숫자(월 예산, 원, 1 이상). 보내지 않으면 없앤다.
    pub flex_budget: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddSpendRuleArgs {
    /// 가맹점명에 들어 있으면 맞는 글자(대소문자 무시). 예: `씨유`. 여러 규칙이 맞으면 가장 긴 키워드가 이긴다.
    pub keyword: String,
    /// 그 가맹점을 넣을 카테고리. 한도가 있는 카테고리여야 월 한도 알림이 간다.
    pub category: String,
}

const PORTFOLIO_SECTIONS_HELP: &str = "섹션별 JSON 모양:
- meta: {\"slug\": \"dev\", \"version\": 1}
- identity: {\"name\", \"email\", \"github_url\"}
- featured_projects: [{\"slug\", \"title\", \"period\", \"body_markdown\"(설명 마크다운), \"links\": [{\"label\", \"url\"}], \"folder\"(같은 값끼리 한 묶음, 없으면 \"\")}]
- career: {\"summary_label\", \"summary_value\", \"companies\": [{\"company\", \"period\", \"employment_type\", \"role\", \"position\", \"career_items_markdown\"}]}
- intro: {\"content\"(마크다운), \"tech_stack\": [{\"name\", \"icon_url\"}]}
- portfolio_pdf: {\"theme\": {...}, \"pages\": [{\"id\", \"template\", \"dark\", \"data\"}]} (PDF 슬라이드 편집기 문서, 최대 40장·256KB)";

#[tool_router(router = tool_router)]
impl CmsTools {
    pub fn new(state: Arc<AppState>, images: Arc<ImageRehoster>) -> Self {
        Self {
            state,
            images,
            telegram: Telegram::from_env(),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "블로그 글 목록(최신순). 초안 포함. 본문 대신 앞부분(excerpt)만 준다.",
        annotations(read_only_hint = true)
    )]
    async fn list_posts(
        &self,
        Parameters(args): Parameters<ListPostsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let status = args.status.unwrap_or_else(|| "all".to_string());
        if !matches!(status.as_str(), "all" | "published" | "draft") {
            return Ok(fail("status 는 all, published, draft 중 하나입니다."));
        }
        let limit = args
            .limit
            .unwrap_or(DEFAULT_LIST_LIMIT)
            .clamp(1, MAX_LIST_LIMIT);
        let pattern = args
            .query
            .filter(|q| !q.trim().is_empty())
            .map(|q| format!("%{}%", q.trim()));

        let rows = query(
            r#"
            SELECT p.post_id, p.title, p.status, p.published_at,
                   COALESCE(strftime('%Y-%m-%dT%H:%M:%SZ', p.created_at), '') AS created_at,
                   COALESCE(substr(p.content, 1, 400), '') AS head,
                   IFNULL(GROUP_CONCAT(t.category || '::' || t.name, ','), '') AS tags
            FROM posts p
            LEFT JOIN post_tags pt ON p.post_id = pt.post_id
            LEFT JOIN tags t ON pt.tag_id = t.tag_id
            WHERE (? = 'all' OR (? = 'draft' AND p.status = 'draft') OR (? = 'published' AND p.status != 'draft'))
              AND (? IS NULL OR p.title LIKE ? OR p.content LIKE ?)
            GROUP BY p.post_id
            ORDER BY p.published_at DESC, p.created_at DESC
            LIMIT ?
            "#,
        )
        .bind(&status)
        .bind(&status)
        .bind(&status)
        .bind(&pattern)
        .bind(&pattern)
        .bind(&pattern)
        .bind(limit as i64)
        .fetch_all(&self.state.db)
        .await
        .map_err(internal)?;

        let posts: Vec<serde_json::Value> = rows
            .iter()
            .map(|row| {
                serde_json::json!({
                    "post_id": row.get::<String, _>("post_id"),
                    "title": row.get::<String, _>("title"),
                    "status": row.get::<String, _>("status"),
                    "published_at": row.get::<String, _>("published_at"),
                    "created_at": row.get::<String, _>("created_at"),
                    "tags": parse_tags(row.get::<String, _>("tags").as_str())
                        .into_iter()
                        .map(|t| serde_json::json!({ "tag": t.tag, "category": t.category }))
                        .collect::<Vec<_>>(),
                    "excerpt": first_chars(row.get::<String, _>("head").as_str(), EXCERPT_CHARS),
                })
            })
            .collect();
        Ok(ok_json(serde_json::json!({ "posts": posts })))
    }

    #[tool(
        description = "글 하나를 본문까지 가져온다.",
        annotations(read_only_hint = true)
    )]
    async fn get_post(
        &self,
        Parameters(args): Parameters<PostIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match crate::posts::find_post(&self.state.db, &args.post_id).await {
            Ok(Some(post)) => Ok(ok_json(serde_json::to_value(post).map_err(internal)?)),
            Ok(None) => Ok(fail("그 id의 글이 없습니다.")),
            Err(err) => Err(internal(err)),
        }
    }

    #[tool(
        description = "지금 쓰이는 태그를 분류별로. 새 글에 태그를 붙일 때 기존 이름·분류를 맞추려고 쓴다.",
        annotations(read_only_hint = true)
    )]
    async fn list_tags(&self) -> Result<CallToolResult, ErrorData> {
        let rows = query("SELECT category, name FROM tags ORDER BY category, name")
            .fetch_all(&self.state.db)
            .await
            .map_err(internal)?;
        let mut by_category: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for row in rows {
            by_category
                .entry(row.get("category"))
                .or_default()
                .push(row.get("name"));
        }
        Ok(ok_json(
            serde_json::to_value(by_category).map_err(internal)?,
        ))
    }

    #[tool(
        description = "새 글을 올린다. 기본은 초안(draft). 사용자가 공개하라고 분명히 말했을 때만 status 를 published 로. 본문의 외부 이미지(![](https://…), 예: Craft 이미지)는 서버가 내려받아 블로그 이미지 주소로 바꿔 저장한다 — 결과의 images.warnings 에 실패한 이미지가 있으면 사용자에게 알린다.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false
        )
    )]
    async fn create_post(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CreatePostArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let status = args.status.unwrap_or_else(|| "draft".to_string());
        if let Err(message) = check_status(&status) {
            return Ok(fail(message));
        }
        let published_at = args.published_at.unwrap_or_else(today_kst);
        if let Err(message) = check_date(&published_at) {
            return Ok(fail(message));
        }

        let (content, images) = self.images.rehost(&self.state.db, &args.content).await;
        let payload = UploadPostRequest {
            title: args.title,
            description: args.description.unwrap_or_default(),
            published_at,
            tags: to_tags(args.tags.unwrap_or_default()),
            content,
            status: status.clone(),
        };
        match crate::posts::create_post(&self.state, user, payload).await {
            Ok(post_id) => Ok(ok_json(serde_json::json!({
                "post_id": post_id,
                "status": status,
                "images": images_json(&images),
            }))),
            Err(err) => Ok(fail(err.to_string())),
        }
    }

    #[tool(
        description = "글을 고친다. 바꿀 필드만 보낸다(tags 를 보내면 태그 전체를 바꾼다).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true
        )
    )]
    async fn update_post(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<UpdatePostArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let Some(current) = crate::posts::find_post(&self.state.db, &args.post_id)
            .await
            .map_err(internal)?
        else {
            return Ok(fail("그 id의 글이 없습니다."));
        };

        let status = args.status.unwrap_or(current.status);
        if let Err(message) = check_status(&status) {
            return Ok(fail(message));
        }
        let published_at = args.published_at.unwrap_or(current.published_at);
        if let Err(message) = check_date(&published_at) {
            return Ok(fail(message));
        }
        let tags = match args.tags {
            Some(tags) => to_tags(tags),
            None => current
                .tags
                .into_iter()
                .map(|t| Tag {
                    tag: t.tag,
                    category: t.category,
                })
                .collect(),
        };

        let (content, images) = match args.content {
            Some(content) => self.images.rehost(&self.state.db, &content).await,
            None => (current.content, RehostReport::default()),
        };
        let payload = UpdatePostRequest {
            title: args.title.unwrap_or(current.title),
            description: args.description.unwrap_or(current.description),
            published_at,
            tags,
            content,
            status,
        };
        match crate::posts::update_post(&self.state, user, &args.post_id, payload).await {
            Ok(post) => Ok(ok_json(serde_json::json!({
                "post_id": post.post_id,
                "title": post.title,
                "status": post.status,
                "published_at": post.published_at,
                "images": images_json(&images),
            }))),
            Err(err) => Ok(fail(err.to_string())),
        }
    }

    #[tool(
        description = "글을 공개(published)하거나 초안(draft)으로 돌린다.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true
        )
    )]
    async fn set_post_status(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SetStatusArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        self.update_post(
            Extension(parts),
            Parameters(UpdatePostArgs {
                post_id: args.post_id,
                title: None,
                content: None,
                description: None,
                published_at: None,
                tags: None,
                status: Some(args.status),
            }),
        )
        .await
    }

    #[tool(
        description = "포트폴리오(tyange-dev) 섹션 목록과 마지막 수정 시각. 내용은 get_portfolio_section 으로 본다.",
        annotations(read_only_hint = true)
    )]
    async fn list_portfolio_sections(&self) -> Result<CallToolResult, ErrorData> {
        let sections = crate::portfolio::list_sections(&self.state.db)
            .await
            .map_err(internal)?;
        let sections: Vec<serde_json::Value> = sections
            .into_iter()
            .map(|(key, updated_at, bytes)| {
                serde_json::json!({ "section_key": key, "updated_at": updated_at, "bytes": bytes })
            })
            .collect();
        Ok(ok_json(serde_json::json!({ "sections": sections })))
    }

    #[tool(
        description = "포트폴리오 섹션 하나의 내용(JSON)과 updated_at. 고치기 전에 반드시 먼저 읽는다.",
        annotations(read_only_hint = true)
    )]
    async fn get_portfolio_section(
        &self,
        Parameters(args): Parameters<SectionKeyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match crate::portfolio::get_section(&self.state.db, &args.section_key).await {
            Ok(Some((content, updated_at))) => Ok(ok_json(serde_json::json!({
                "section_key": args.section_key,
                "updated_at": updated_at,
                "content": content,
            }))),
            Ok(None) => Ok(fail(format!(
                "{} 섹션이 아직 없습니다. {PORTFOLIO_SECTIONS_HELP}",
                args.section_key
            ))),
            Err(err) => Err(internal(err)),
        }
    }

    #[tool(
        description = "포트폴리오 섹션 하나를 통째로 바꾼다. 먼저 get_portfolio_section 으로 읽고, 그 content 를 고쳐 전체를 보내며 base_updated_at 에 읽은 updated_at 을 넣는다(그 사이 바뀌었으면 저장하지 않는다). 프로젝트 하나만 고칠 때도 featured_projects 배열 전체를 보낸다. 블로그 글과 달리 tyange-dev 사이트에는 그 사이트를 다시 배포해야 반영된다.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true
        )
    )]
    async fn update_portfolio_section(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<UpdateSectionArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(result) = user_of(&parts) {
            return Ok(result);
        }
        let current = crate::portfolio::get_section(&self.state.db, &args.section_key)
            .await
            .map_err(internal)?;
        if let Some((_, current_updated_at)) = &current {
            if args.base_updated_at.as_deref() != Some(current_updated_at.as_str()) {
                return Ok(fail(format!(
                    "저장하지 않았습니다. {} 섹션의 지금 updated_at 은 \"{}\" 입니다. get_portfolio_section 으로 최신 내용을 다시 읽고 고쳐서 그 updated_at 을 base_updated_at 으로 보내세요.",
                    args.section_key, current_updated_at
                )));
            }
        }

        match crate::portfolio::save_section(&self.state.db, &args.section_key, &args.content).await
        {
            Ok(updated_at) => Ok(ok_json(serde_json::json!({
                "section_key": args.section_key,
                "updated_at": updated_at,
            }))),
            Err(crate::portfolio::SaveError::Invalid(msg)) => {
                Ok(fail(format!("{msg}\n{PORTFOLIO_SECTIONS_HELP}")))
            }
            Err(crate::portfolio::SaveError::NoPortfolio) => Ok(fail(
                "포트폴리오 데이터가 없습니다. tyange-cms 에서 처음 한 번 만들어야 합니다.",
            )),
            Err(crate::portfolio::SaveError::Db(msg)) => Err(internal(msg)),
        }
    }

    #[tool(
        description = "글을 지운다. 되돌릴 수 없다. confirm_title 에 지울 글의 제목(제목이 없으면 본문 앞 30자)을 정확히 넣어야 지워진다. 사용자가 지우라고 분명히 말했을 때만 쓴다.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn delete_post(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<DeletePostArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let Some(current) = crate::posts::find_post(&self.state.db, &args.post_id)
            .await
            .map_err(internal)?
        else {
            return Ok(fail("그 id의 글이 없습니다."));
        };

        let expected = confirm_text(&current.title, &current.content);
        if args.confirm_title.trim() != expected {
            return Ok(fail(format!(
                "confirm_title 이 맞지 않아 지우지 않았습니다. 이 글의 확인 문구는 \"{expected}\" 입니다."
            )));
        }

        match crate::posts::delete_post(&self.state, user, &args.post_id).await {
            Ok(()) => Ok(ok_json(
                serde_json::json!({ "deleted": args.post_id, "title": current.title }),
            )),
            Err(err) => Ok(fail(err.to_string())),
        }
    }

    #[tool(
        description = "결제 1건을 소비 기록에 넣는다(현금·온라인 결제, 단축어가 놓친 결제, 소비 알림 캡처). 서버가 가맹점명으로 카테고리를 분류하고, 그 결제가 속한 달의 카테고리 누적을 월 한도와 비교한 알림 문구를 돌려준다. 시각을 안 주면 지금이고 한도 알림이 텔레그램으로 간다. 지난 결제(spent_at)는 기본으로 알림을 보내지 않는다. 같은 가맹점·금액이 10분 안에 있으면 저장하지 않고 recorded:false 로 알리니, 사용자에게 진짜 또 쓴 건지 물은 뒤 force:true 로 다시 부른다. 알림 캡처 이미지가 오면 가맹점·금액·시각(spent_at)을 읽어 등록하되, 승인취소·환불 알림은 등록하지 말고 list_spend 로 같은 기록을 찾아 지울지 사용자에게 묻는다. 숫자가 흐리게 읽히면 등록 전에 확인한다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false)
    )]
    async fn record_spend(
        &self,
        Parameters(args): Parameters<RecordSpendArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match self.record_one(args).await? {
            Ok(value) => Ok(ok_json(value)),
            Err(message) => Ok(fail(message)),
        }
    }

    #[tool(
        description = "결제 여러 건(최대 100)을 승인 한 번으로 소비 기록에 넣는다. 소비 알림 캡처에 알림이 여러 개 있거나 거래내역을 몰아서 입력할 때 쓴다. 한도 알림은 항목에 notify:true 를 명시하지 않으면 텔레그램으로 보내지 않는다(몰아 넣을 때 알림이 쏟아지지 않게). 각 항목은 record_spend 와 같은 인자(merchant, amount, card, spent_at, notify, force)이고, 결과는 항목마다 results 에 순서대로 나온다(recorded / duplicate / 오류). 일부가 실패하거나 중복이어도 나머지는 저장된다. 승인취소·환불 알림은 넣지 않는다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false)
    )]
    async fn record_spends(
        &self,
        Parameters(args): Parameters<RecordSpendsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if args.items.is_empty() || args.items.len() > MAX_BATCH_SPENDS {
            return Ok(fail(format!("items 는 1~{MAX_BATCH_SPENDS}개여야 합니다.")));
        }
        let (mut recorded, mut duplicates, mut failed) = (0, 0, 0);
        let mut results = Vec::new();
        for (index, mut item) in args.items.into_iter().enumerate() {
            // 몰아서 넣을 때는 텔레그램 알림을 기본으로 끈다.
            item.notify = item.notify.or(Some(false));
            match self.record_one(item).await? {
                Ok(mut value) => {
                    if value["recorded"] == true {
                        recorded += 1;
                    } else {
                        duplicates += 1;
                    }
                    value["index"] = serde_json::json!(index);
                    results.push(value);
                }
                Err(message) => {
                    failed += 1;
                    results.push(serde_json::json!({ "index": index, "recorded": false, "error": message }));
                }
            }
        }
        Ok(ok_json(serde_json::json!({
            "recorded": recorded,
            "duplicates": duplicates,
            "failed": failed,
            "results": results,
        })))
    }

    #[tool(
        description = "최근 소비 기록(최신순). 입력 확인이나 지울 기록을 찾을 때 쓴다. 시각은 한국 시간.",
        annotations(read_only_hint = true)
    )]
    async fn list_spend(
        &self,
        Parameters(args): Parameters<ListSpendArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let limit = args.limit.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, MAX_LIST_LIMIT);
        let rows = spend::recent(&self.state.db, limit as i64, args.query.as_deref())
            .await
            .map_err(internal)?;
        let spends: Vec<_> = rows
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "spend_id": r.spend_id,
                    "spent_at": spend::kst_text(&r.spent_at),
                    "merchant": r.merchant,
                    "amount": r.amount,
                    "card": r.card,
                    "category": r.category,
                })
            })
            .collect();
        Ok(ok_json(serde_json::json!({ "spends": spends })))
    }

    #[tool(
        description = "이번 달(한국 시간) 카테고리별 소비 누적, 월 한도 대비 퍼센트·단계(normal/warn/over), 이번 주(월요일 시작) 전체 합계.",
        annotations(read_only_hint = true)
    )]
    async fn get_spend_summary(&self) -> Result<CallToolResult, ErrorData> {
        let (rows, week_total) = spend::summary(&self.state.db, chrono::Utc::now())
            .await
            .map_err(internal)?;
        let categories: Vec<_> = rows
            .into_iter()
            .map(|r| {
                serde_json::json!({
                    "category": r.category,
                    "month_total": r.month_total,
                    "month_limit": r.month_limit,
                    "percent": r.percent,
                    "level": match r.level {
                        spend::Level::Normal => "normal",
                        spend::Level::Warn => "warn",
                        spend::Level::Over => "over",
                    },
                })
            })
            .collect();
        Ok(ok_json(
            serde_json::json!({ "categories": categories, "week_total": week_total }),
        ))
    }

    #[tool(
        description = "소비 기록 1건을 지운다. 되돌릴 수 없다. confirm_merchant 에 그 기록의 가맹점명을 정확히 넣어야 지워진다. 사용자가 지우라고 분명히 말했을 때만 쓴다.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn delete_spend(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<DeleteSpendArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(row) = spend::find(&self.state.db, args.spend_id).await.map_err(internal)? else {
            return Ok(fail("그 spend_id 의 기록이 없습니다."));
        };
        if args.confirm_merchant.trim() != row.merchant {
            return Ok(fail(format!(
                "confirm_merchant 가 맞지 않아 지우지 않았습니다. 이 기록의 가맹점명은 \"{}\" 입니다.",
                row.merchant
            )));
        }
        spend::delete(&self.state.db, row.spend_id).await.map_err(internal)?;
        if let Ok(user) = user_of(&parts) {
            let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
            spend::audit(&self.state.db, &format!("MCP {actor}"), "결제 삭제", &format!("{} (id {})", row.merchant, row.spend_id)).await;
        }
        Ok(ok_json(serde_json::json!({
            "deleted": row.spend_id,
            "merchant": row.merchant,
            "amount": row.amount,
            "spent_at": spend::kst_text(&row.spent_at),
        })))
    }

    #[tool(
        description = "결제 기록 전용(spend) API 키를 만든다. iPhone 단축어가 POST /spend 로 결제를 보낼 때 쓴다. 이 키로는 결제 기록만 되고 글·이미지·관리 API·키 관리는 안 된다. 키 원문(key)은 이 응답에서 한 번만 볼 수 있으니 사용자에게 그대로 전하고 저장하라고 알린다 — 다시 조회할 수 없다. 사용자가 키를 만들라고 분명히 말했을 때만 쓴다. 다른 역할(admin·user) 키는 이 도구로 만들 수 없다(tyange-cms 의 /api-keys 화면).",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false)
    )]
    async fn create_api_key(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CreateApiKeyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        match api_key::create_key(&self.state.db, &user.user_id, &args.name, "spend").await {
            Ok(k) => Ok(ok_json(serde_json::json!({
                "api_key_id": k.api_key_id,
                "name": k.name,
                "role": k.role,
                "key": k.plaintext,
                "created_at": k.created_at,
                "note": "키 원문은 지금만 볼 수 있습니다. 단축어 헤더는 Authorization: Bearer <key>.",
            }))),
            Err(err) => Ok(fail(key_error_text(err))),
        }
    }

    #[tool(
        description = "소비 대시보드(spend.tyange.com) 전용 API 키를 만든다. 대시보드의 결제·한도·돈 계획 조회와 계획 편집, 변경 기록 조회만 되고 글·이미지·관리 API·키 관리는 안 된다. 가족(예: 와이프)에게 줄 키는 이름에 사람을 적는다. 키 원문(key)은 이 응답에서 한 번만 볼 수 있으니 사용자에게 그대로 전하고 저장하라고 알린다 — 다시 조회할 수 없다. 사용자가 키를 만들라고 분명히 말했을 때만 쓴다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = false)
    )]
    async fn create_dashboard_key(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CreateApiKeyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        match api_key::create_key(&self.state.db, &user.user_id, &args.name, "dashboard").await {
            Ok(k) => {
                let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
                spend::audit(&self.state.db, &format!("MCP {actor}"), "대시보드 키 발급", &format!("이름: {}", k.name)).await;
                Ok(ok_json(serde_json::json!({
                    "api_key_id": k.api_key_id,
                    "name": k.name,
                    "role": k.role,
                    "key": k.plaintext,
                    "created_at": k.created_at,
                    "note": "키 원문은 지금만 볼 수 있습니다. spend.tyange.com 로그인 화면에 그대로 붙여넣으세요.",
                })))
            }
            Err(err) => Ok(fail(key_error_text(err))),
        }
    }

    #[tool(
        description = "주기(월급일 기준, 보통 10일~다음 달 9일) 하나의 소비를 평가하는 데 쓸 숫자를 한 번에 돌려준다: 카테고리별 합계·건수·비중·예산 대비, 일별 합계, 요일별, 큰 결제 10건, 3번 이상 간 가맹점, 앞의 두 주기와 비교(결제 기록 + 예전 카드 명세서 기준 데이터), 카테고리별 예산 추천. 평가를 쓰기 전에 먼저 부른다. cycle_start·cycle_end 를 생략하면 가장 최근에 끝난 주기다.",
        annotations(read_only_hint = true)
    )]
    async fn get_cycle_analysis_data(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CycleAnalysisArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Err(result) = user_of(&parts) {
            return Ok(result);
        }
        let now = chrono::Utc::now();
        let today = spend_reports::kst_today(now);
        let start_day = spend_reports::cycle_start_day(&self.state.db).await;
        let (start, end) = match (&args.cycle_start, &args.cycle_end) {
            (Some(s), Some(e)) => match (chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d"), chrono::NaiveDate::parse_from_str(e, "%Y-%m-%d")) {
                (Ok(s), Ok(e)) if s <= e && (e - s).num_days() <= 400 => (s, e),
                _ => return Ok(fail("cycle_start·cycle_end 는 YYYY-MM-DD 이고 시작 ≤ 끝(최대 400일)이어야 합니다.")),
            },
            (None, None) => spend_reports::last_ended_cycle(today, start_day),
            _ => return Ok(fail("cycle_start 와 cycle_end 는 함께 보내야 합니다.")),
        };
        let data = spend_reports::cycle_analysis(&self.state.db, start, end, now).await.map_err(internal)?;
        Ok(ok_json(data))
    }

    #[tool(
        description = "소비 평가 보고서를 저장한다(같은 cycle_start 가 있으면 덮어씀). 웹의 '평가 보고서' 목록·상세 화면에 나온다. 본문은 마크다운: 한 줄 총평, 카테고리별 해석, 이전 주기와 비교, 눈에 띄는 결제, 예산 대비, 다음 주기에 해 볼 일 순서를 권장한다. get_cycle_analysis_data 의 숫자만 근거로 쓰고 없는 값을 지어내지 않는다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn save_spend_report(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SaveReportArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let (Ok(s), Ok(e)) = (chrono::NaiveDate::parse_from_str(&args.cycle_start, "%Y-%m-%d"), chrono::NaiveDate::parse_from_str(&args.cycle_end, "%Y-%m-%d")) else {
            return Ok(fail("cycle_start·cycle_end 는 YYYY-MM-DD 여야 합니다."));
        };
        if s > e || (e - s).num_days() > 400 {
            return Ok(fail("기간은 시작 ≤ 끝, 최대 400일이어야 합니다."));
        }
        let title = args.title.trim();
        if title.is_empty() || title.chars().count() > 80 {
            return Ok(fail("title 은 1~80자여야 합니다."));
        }
        let body = args.body.trim();
        if body.is_empty() || body.chars().count() > 20_000 {
            return Ok(fail("body 는 1~20000자여야 합니다."));
        }
        let (id, replaced) = spend_reports::save_report(&self.state.db, &s.to_string(), &e.to_string(), title, body).await.map_err(internal)?;
        let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
        spend::audit(&self.state.db, &format!("MCP {actor}"), if replaced { "평가 보고서 수정" } else { "평가 보고서 저장" }, &format!("{s} ~ {e}")).await;
        Ok(ok_json(serde_json::json!({ "report_id": id, "replaced": replaced, "cycle_start": s.to_string(), "cycle_end": e.to_string() })))
    }

    #[tool(
        description = "저장된 소비 평가 보고서 목록(주기 시작일 최신순). 본문은 싣지 않는다.",
        annotations(read_only_hint = true)
    )]
    async fn list_spend_reports(&self, Extension(parts): Extension<Parts>) -> Result<CallToolResult, ErrorData> {
        if let Err(result) = user_of(&parts) {
            return Ok(result);
        }
        let rows = spend_reports::list_reports(&self.state.db).await.map_err(internal)?;
        let reports: Vec<_> = rows.into_iter().map(|r| serde_json::json!({ "report_id": r.report_id, "cycle_start": r.cycle_start, "cycle_end": r.cycle_end, "title": r.title })).collect();
        Ok(ok_json(serde_json::json!({ "reports": reports })))
    }

    #[tool(
        description = "최근 90일 소비(결제 기록 + 예전 카드 명세서 기준 데이터)로 카테고리별 월 예산을 추천한다: 월 환산 평균, 추천 예산(평균 + 10% 여유, 5,000원 단위 올림), 지금 한도, 데이터가 덮는 날수. reserve 는 예비비(카테고리 추천 합의 10%)의 추천액과 지금 한도다.",
        annotations(read_only_hint = true)
    )]
    async fn get_budget_recommendation(&self, Extension(parts): Extension<Parts>) -> Result<CallToolResult, ErrorData> {
        if let Err(result) = user_of(&parts) {
            return Ok(result);
        }
        let set = spend_reports::recommend(&self.state.db, chrono::Utc::now()).await.map_err(internal)?;
        let items: Vec<_> = set.items.iter().map(|r| serde_json::json!({ "category": r.category, "average_monthly": r.average_monthly, "suggested": r.suggested, "current_limit": r.current_limit })).collect();
        Ok(ok_json(serde_json::json!({ "window": { "start": set.window_start.to_string(), "end": set.window_end.to_string(), "covered_days": set.covered_days }, "reserve": { "suggested": set.reserve_suggested, "current_limit": set.reserve_current }, "items": items })))
    }

    #[tool(
        description = "추천 예산(get_budget_recommendation 의 suggested)을 그대로 카테고리 예산으로 등록한다. categories 를 생략하면 추천 금액이 있는 카테고리 전부와 예비비(카테고리 추천 합의 10%, categories 에 `예비비`를 넣어도 된다). 이전 한도를 함께 돌려준다. 사용자가 추천대로 등록하라고 분명히 말했을 때만 쓴다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn apply_budget_recommendation(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ApplyRecommendationArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let set = spend_reports::recommend(&self.state.db, chrono::Utc::now()).await.map_err(internal)?;
        let mut changes = Vec::new();
        for r in set.items.iter().filter(|r| r.suggested > 0) {
            if args.categories.as_ref().is_some_and(|c| !c.iter().any(|x| x.trim() == r.category)) {
                continue;
            }
            let before = spend::set_limit(&self.state.db, &r.category, Some(r.suggested)).await.map_err(internal)?;
            changes.push(serde_json::json!({ "category": r.category, "previous": before, "limit": r.suggested }));
        }
        if set.reserve_suggested > 0 && args.categories.as_ref().is_none_or(|c| c.iter().any(|x| x.trim() == spend::RESERVE_CATEGORY)) {
            let before = spend::set_limit(&self.state.db, spend::RESERVE_CATEGORY, Some(set.reserve_suggested)).await.map_err(internal)?;
            changes.push(serde_json::json!({ "category": spend::RESERVE_CATEGORY, "previous": before, "limit": set.reserve_suggested }));
        }
        let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
        spend::audit(&self.state.db, &format!("MCP {actor}"), "추천 예산 등록", &format!("카테고리 {}건", changes.len())).await;
        Ok(ok_json(serde_json::json!({ "applied": changes })))
    }

    #[tool(
        description = "파트너(`partner` 역할 키, 예: 와이프)에게 부여된 권한 목록을 돌려준다. 권한은 자원:동작 — kpi:read(요약 카드)·캘린더 층별 calendar:spend(지출 합계)/calendar:income(수입)/calendar:loan(원리금)/calendar:fixed(고정비용)/calendar:card(카드대금)·analysis:read(분석)·payments:read(결제 내역, 가맹점·카드 포함)·checklist:read(체크리스트 보기)·checklist:approve(출납 승인)·history:read(변경 기록)·plan:write(돈 계획 저장). 관리자는 항상 전부 가진다.",
        annotations(read_only_hint = true)
    )]
    async fn list_partner_permissions(&self, Extension(parts): Extension<Parts>) -> Result<CallToolResult, ErrorData> {
        if let Err(result) = user_of(&parts) {
            return Ok(result);
        }
        let rows = spend::partner_permissions(&self.state.db).await.map_err(internal)?;
        let permissions: Vec<_> = rows.into_iter().map(|(id, label, granted)| serde_json::json!({ "id": id, "label": label, "granted": granted })).collect();
        Ok(ok_json(serde_json::json!({ "partner_permissions": permissions })))
    }

    #[tool(
        description = "파트너(`partner` 역할 키)에게 권한 하나를 주거나(granted=true) 거둔다(false). 화면에서 메뉴·블록이 나타나거나 사라지고 서버도 그 데이터 요청을 403으로 막는다. permission 은 kpi:read·calendar:spend·calendar:income·calendar:loan·calendar:fixed·calendar:card·analysis:read·payments:read·checklist:read·checklist:approve·history:read·plan:write 중 하나다. `calendar`(또는 calendar:all)는 캘린더 층 다섯 개 전부, `원리금만`처럼 일부만 열려면 calendar:loan 처럼 층 권한을 하나씩. 이전 값을 돌려준다. 사용자가 어떤 권한을 주거나 거두라고 분명히 말했을 때만 쓴다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn set_partner_permission(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SetPartnerPermissionArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let ids = spend::expand_permission(&args.permission);
        if ids.is_empty() {
            return Ok(fail("permission 은 kpi:read, calendar:spend/income/loan/fixed/card(또는 calendar 전체), analysis:read, payments:read, checklist:read, checklist:approve, history:read, plan:write 중 하나여야 합니다."));
        }
        let mut changes = Vec::new();
        for id in &ids {
            let before = spend::set_partner_permission(&self.state.db, id, args.granted).await.map_err(internal)?;
            changes.push(serde_json::json!({ "permission": id, "label": spend::permission_label(id).unwrap_or(id), "previous": before }));
        }
        let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
        let names: Vec<&str> = ids.iter().map(|i| spend::permission_label(i).unwrap_or(i)).collect();
        spend::audit(&self.state.db, &format!("MCP {actor}"), "파트너 권한 변경", &format!("{}: {}", names.join(", "), if args.granted { "허용" } else { "거둠" })).await;
        Ok(ok_json(serde_json::json!({ "granted": args.granted, "changed": changes })))
    }

    #[tool(
        description = "내 API 키 목록(폐기한 것 포함, 최신순). 키 원문은 나오지 않고 이름·역할·앞부분(key_prefix)·마지막 사용 시각만 보인다.",
        annotations(read_only_hint = true)
    )]
    async fn list_api_keys(
        &self,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        match api_key::list_keys(&self.state.db, &user.user_id).await {
            Ok(keys) => {
                let keys: Vec<_> = keys
                    .into_iter()
                    .map(|k| {
                        serde_json::json!({
                            "api_key_id": k.api_key_id,
                            "name": k.name,
                            "role": k.role,
                            "key_prefix": k.key_prefix,
                            "created_at": k.created_at,
                            "last_used_at": k.last_used_at,
                            "revoked_at": k.revoked_at,
                        })
                    })
                    .collect();
                Ok(ok_json(serde_json::json!({ "keys": keys })))
            }
            Err(err) => Ok(fail(key_error_text(err))),
        }
    }

    #[tool(
        description = "API 키를 폐기한다. 폐기하면 그 키를 쓰는 곳(단축어 등)이 바로 막히고 되돌릴 수 없다. confirm_name 에 그 키의 이름을 정확히 넣어야 폐기된다. 사용자가 폐기하라고 분명히 말했을 때만 쓴다.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false
        )
    )]
    async fn revoke_api_key(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<RevokeApiKeyArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = match user_of(&parts) {
            Ok(user) => user,
            Err(result) => return Ok(result),
        };
        let keys = match api_key::list_keys(&self.state.db, &user.user_id).await {
            Ok(keys) => keys,
            Err(err) => return Ok(fail(key_error_text(err))),
        };
        let Some(key) = keys
            .iter()
            .find(|k| k.api_key_id == args.api_key_id && k.revoked_at.is_none())
        else {
            return Ok(fail("폐기할 수 있는 그 api_key_id 의 키가 없습니다."));
        };
        if args.confirm_name.trim() != key.name {
            return Ok(fail(format!(
                "confirm_name 이 맞지 않아 폐기하지 않았습니다. 이 키의 이름은 \"{}\" 입니다.",
                key.name
            )));
        }
        match api_key::revoke_key(&self.state.db, &user.user_id, key.api_key_id).await {
            Ok(true) => Ok(ok_json(serde_json::json!({
                "revoked": key.api_key_id,
                "name": key.name,
                "role": key.role,
            }))),
            Ok(false) => Ok(fail("이미 폐기된 키입니다.")),
            Err(err) => Ok(fail(key_error_text(err))),
        }
    }

    #[tool(
        description = "지금 가진 돈(계좌 잔액의 합)을 새로 센 값으로 앱의 '지금 남은 돈'을 바꾼다. 은행 거래내역서·앱 화면에서 읽은 잔액을 합쳐 amount 로, 그 잔액의 시각을 counted_at 으로 준다. 센 시각 이전의 결제·일정은 이미 반영된 것으로 취급된다. 이전 값을 함께 돌려주니 dry_run:true 로 먼저 비교해 사용자에게 보여 주고, 사용자가 맞다고 한 뒤에 쓴다(운영 계획을 바꾼다).",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn set_current_balance(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SetCurrentBalanceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let now = chrono::Utc::now();
        let kst = chrono::FixedOffset::east_opt(9 * 3600).expect("valid offset");
        let at = match args.counted_at.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            Some(raw) => match spend::parse_spent_at(raw) {
                Some(t) if t <= now + chrono::Duration::minutes(5) => t.with_timezone(&kst),
                Some(_) => return Ok(fail("counted_at 은 미래일 수 없습니다.")),
                None => return Ok(fail("counted_at 은 `YYYY-MM-DD HH:MM`(한국 시간) 형식이어야 합니다.")),
            },
            None => now.with_timezone(&kst),
        };
        if !(0..=spend::MAX_BALANCE).contains(&args.amount) {
            return Ok(fail(format!("amount 는 0 이상 {} 이하여야 합니다.", spend::MAX_BALANCE)));
        }
        if args.dry_run.unwrap_or(false) {
            let Some(json) = spend::plan_json(&self.state.db).await.map_err(internal)? else { return Ok(fail("저장된 돈 계획이 없습니다.")) };
            let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
            return Ok(ok_json(serde_json::json!({
                "dry_run": true,
                "previous_amount": v["kept"].as_i64(),
                "previous_counted_at": v["balance_at"].as_str(),
                "new_amount": args.amount,
                "new_counted_at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
                "difference": args.amount - v["kept"].as_i64().unwrap_or(0),
            })));
        }
        match spend::set_current_balance(&self.state.db, args.amount, at).await {
            Ok((prev, prev_at)) => {
                if let Ok(user) = user_of(&parts) {
                    let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
                    spend::audit(&self.state.db, &format!("MCP {actor}"), "지금 남은 돈 갱신", "금액 새로 셈").await;
                }
                Ok(ok_json(serde_json::json!({ "amount": args.amount, "counted_at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, false), "previous_amount": prev, "previous_counted_at": prev_at })))
            }
            Err(message) => Ok(fail(message)),
        }
    }

    #[tool(
        description = "출납 체크 대상 회차(보험료·원리금 같은 정기 출금)와 납부 확인 여부를 날짜순으로 돌려준다. 각 회차의 key 는 check_payment 에 그대로 쓴다. 거래내역에서 이미 나간 것을 찾으면 그 회차를 확인(check_payment)하면 된다.",
        annotations(read_only_hint = true)
    )]
    async fn list_payment_checks(&self, Parameters(args): Parameters<ListPaymentChecksArgs>) -> Result<CallToolResult, ErrorData> {
        let today = chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).expect("valid offset")).date_naive();
        let parse = |s: &Option<String>| s.as_deref().and_then(|t| chrono::NaiveDate::parse_from_str(t.trim(), "%Y-%m-%d").ok());
        let from = parse(&args.from).unwrap_or(today - chrono::Duration::days(45));
        let to = parse(&args.to).unwrap_or(today + chrono::Duration::days(45));
        if from > to || (to - from).num_days() > 400 {
            return Ok(fail("from·to 는 YYYY-MM-DD 이고 from ≤ to, 범위는 400일 이하여야 합니다."));
        }
        let list = spend::payment_checks(&self.state.db, from, to).await.map_err(internal)?;
        let items: Vec<_> = list.into_iter().map(|c| serde_json::json!({ "key": c.key, "title": c.title, "amount": c.amount, "due": c.actual.to_string(), "scheduled": c.nominal.to_string(), "confirmed": c.confirmed })).collect();
        Ok(ok_json(serde_json::json!({ "payments": items })))
    }

    #[tool(
        description = "출납 체크 회차 하나의 납부 확인을 켜거나(confirmed 생략·true) 끈다(false). key 는 list_payment_checks 가 준 값. 확인하면 그 돈이 '예정 지출'에서 '나간 돈'으로 옮겨져 지금 남은 돈에서 빠진다(기간 끝 예상 잔액은 같다). 거래내역에서 실제 출금을 확인했거나 사용자가 냈다고 했을 때만 쓴다. 2인 승인 방식이면 거절한다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn check_payment(&self, Extension(parts): Extension<Parts>, Parameters(args): Parameters<CheckPaymentArgs>) -> Result<CallToolResult, ErrorData> {
        let today = chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).expect("valid offset")).date_naive();
        let confirmed = args.confirmed.unwrap_or(true);
        match spend::check_payment(&self.state.db, args.key.trim(), confirmed, today).await {
            Ok(()) => {
                if let Ok(user) = user_of(&parts) {
                    let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
                    spend::audit(&self.state.db, &format!("MCP {actor}"), if confirmed { "납부 확인" } else { "납부 확인 취소" }, args.key.split('|').next().unwrap_or("")).await;
                }
                Ok(ok_json(serde_json::json!({ "key": args.key, "confirmed": confirmed })))
            }
            Err(message) => Ok(fail(message)),
        }
    }

    #[tool(
        description = "은행·카드 거래내역에서 읽은 결제 줄들을 앱의 결제 기록과 맞춰 본다(읽기 전용). 금액이 같고 시각이 tolerance_minutes(기본 3분) 안이면 같은 결제로 보고, 짝이 없는 줄을 missing 으로 돌려준다. missing 은 사용자에게 보여 주고 확인을 받은 뒤 record_spends 로 등록한다. 본인 계좌 간 이체는 rows 에서 뺀다.",
        annotations(read_only_hint = true)
    )]
    async fn reconcile_spends(&self, Parameters(args): Parameters<ReconcileSpendsArgs>) -> Result<CallToolResult, ErrorData> {
        if args.rows.is_empty() || args.rows.len() > 300 {
            return Ok(fail("rows 는 1~300개여야 합니다."));
        }
        let tol = args.tolerance_minutes.unwrap_or(3).clamp(0, 30);
        let mut rows = Vec::with_capacity(args.rows.len());
        for r in &args.rows {
            let Some(at) = spend::parse_spent_at(&r.at) else { return Ok(fail(format!("시각을 읽을 수 없습니다: {}", r.at))) };
            rows.push(spend::BankRow { at, amount: r.amount, merchant: r.merchant.clone().unwrap_or_default() });
        }
        let (matched, missing) = spend::reconcile_spends(&self.state.db, &rows, tol).await.map_err(internal)?;
        let show = |idx: &Vec<usize>| -> Vec<serde_json::Value> { idx.iter().map(|i| serde_json::json!({ "at": args.rows[*i].at, "amount": args.rows[*i].amount, "merchant": rows[*i].merchant })).collect() };
        Ok(ok_json(serde_json::json!({ "matched": matched.len(), "missing": show(&missing), "tolerance_minutes": tol })))
    }

    #[tool(
        description = "재량 한 숫자(필수가 아닌 카테고리 전체를 합친 월 예산)를 정하거나(flex_budget, 원) 없앤다(생략). 이전 값을 돌려준다. 사용자가 금액을 분명히 말했을 때만 쓴다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn set_flex_budget(&self, Extension(parts): Extension<Parts>, Parameters(args): Parameters<SetFlexBudgetArgs>) -> Result<CallToolResult, ErrorData> {
        if let Some(v) = args.flex_budget {
            if !(1..=spend::MAX_MONTHLY_LIMIT).contains(&v) {
                return Ok(fail("flex_budget 은 1 이상의 원 단위 정수여야 합니다."));
            }
        }
        let before = spend::set_flex_budget(&self.state.db, args.flex_budget).await.map_err(internal)?;
        if let Ok(user) = user_of(&parts) {
            let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
            spend::audit(&self.state.db, &format!("MCP {actor}"), "재량 예산 저장", if args.flex_budget.is_some() { "재량 한 숫자 변경" } else { "재량 한 숫자 해제" }).await;
        }
        Ok(ok_json(serde_json::json!({ "flex_budget": args.flex_budget, "previous": before })))
    }

    #[tool(
        description = "소비 카테고리의 월 예산(고정 금액)을 정하거나 바꾼다. monthly_limit(원)를 생략하면 한도를 없앤다. 이전 고정 금액을 돌려준다. 이미 기록된 결제의 카테고리는 바뀌지 않고, 이후 알림부터 새 한도로 비교한다. 사용자가 금액을 분명히 말했을 때만 쓴다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn set_spend_limit(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SetSpendLimitArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let category = args.category.trim();
        if category.is_empty() || category.chars().count() > spend::CATEGORY_MAX_CHARS {
            return Ok(fail(format!("category 는 1~{}자여야 합니다.", spend::CATEGORY_MAX_CHARS)));
        }
        if let Some(limit) = args.monthly_limit {
            if !(1..=spend::MAX_MONTHLY_LIMIT).contains(&limit) {
                return Ok(fail("monthly_limit 은 1 이상의 원 단위 정수여야 합니다."));
            }
        }
        let before = spend::set_limit(&self.state.db, category, args.monthly_limit)
            .await
            .map_err(internal)?;
        if let Ok(user) = user_of(&parts) {
            let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
            let summary = match args.monthly_limit {
                Some(_) => format!("한도 설정: {category}"),
                None => format!("한도 해제: {category}"),
            };
            spend::audit(&self.state.db, &format!("MCP {actor}"), "한도 변경", &summary).await;
        }
        Ok(ok_json(serde_json::json!({
            "category": category,
            "monthly_limit": args.monthly_limit,
            "previous_limit": before,
        })))
    }

    #[tool(
        description = "가맹점 분류 규칙을 더한다. 가맹점명에 keyword 가 들어 있으면 category 로 분류된다. 같은 키워드가 이미 있으면 카테고리를 바꾸고 이전 카테고리를 돌려준다. 이미 기록된 결제는 다시 분류하지 않는다.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true)
    )]
    async fn add_spend_rule(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<AddSpendRuleArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let keyword = args.keyword.trim();
        let category = args.category.trim();
        if keyword.is_empty() || keyword.chars().count() > spend::KEYWORD_MAX_CHARS {
            return Ok(fail(format!("keyword 는 1~{}자여야 합니다.", spend::KEYWORD_MAX_CHARS)));
        }
        if category.is_empty() || category.chars().count() > spend::CATEGORY_MAX_CHARS {
            return Ok(fail(format!("category 는 1~{}자여야 합니다.", spend::CATEGORY_MAX_CHARS)));
        }
        let before = spend::upsert_rule(&self.state.db, keyword, category)
            .await
            .map_err(internal)?;
        if let Ok(user) = user_of(&parts) {
            let actor = spend::actor_label(&self.state.db, &user.user_id, user.api_key_id).await;
            spend::audit(&self.state.db, &format!("MCP {actor}"), "분류 규칙", &format!("{keyword} → {category}")).await;
        }
        let has_limit = spend::month_limit(&self.state.db, category).await.map_err(internal)?.is_some();
        Ok(ok_json(serde_json::json!({
            "keyword": keyword,
            "category": category,
            "previous_category": before,
            "category_has_limit": has_limit,
        })))
    }
}

impl CmsTools {
    /// 결제 1건 검증·기록. 검증 오류는 `Ok(Err(메시지))`, 저장 오류는 `Err`.
    async fn record_one(&self, args: RecordSpendArgs) -> Result<Result<serde_json::Value, String>, ErrorData> {
        let merchant = args.merchant.trim();
        if merchant.is_empty() || merchant.chars().count() > 200 {
            return Ok(Err("merchant 는 1~200자여야 합니다.".to_string()));
        }
        if args.amount <= 0 {
            return Ok(Err("amount 는 1 이상의 정수(원)여야 합니다.".to_string()));
        }
        let card = args.card.unwrap_or_default();
        if card.trim().chars().count() > 100 {
            return Ok(Err("card 는 100자 이하여야 합니다.".to_string()));
        }
        let now = chrono::Utc::now();
        let spent_at = match args.spent_at.as_deref() {
            None => now,
            Some(raw) => match spend::parse_spent_at(raw) {
                Some(at) if spend::is_in_future(at, now) => {
                    return Ok(Err("spent_at 이 미래입니다.".to_string()));
                }
                Some(at) => at,
                None => {
                    return Ok(Err(
                        "spent_at 은 `YYYY-MM-DD HH:MM` 또는 `YYYY-MM-DD`(한국 시간) 모양이어야 합니다.".to_string(),
                    ));
                }
            },
        };
        let outcome = spend::record(
            &self.state.db,
            self.telegram.as_ref(),
            NewSpend {
                merchant,
                amount: args.amount,
                card: card.trim(),
                spent_at,
                notify: default_notify(args.spent_at.is_some(), args.notify),
                check_duplicate: !args.force.unwrap_or(false),
            },
        )
        .await
        .map_err(internal)?;
        Ok(Ok(match outcome {
            Outcome::Recorded(r) => serde_json::json!({
                "recorded": true,
                "spend_id": r.spend_id,
                "category": r.category,
                "amount": r.amount,
                "merchant": merchant,
                "month_total": r.month_total,
                "month_limit": r.month_limit,
                "week_total": r.week_total,
                "level": match r.level {
                    spend::Level::Normal => "normal",
                    spend::Level::Warn => "warn",
                    spend::Level::Over => "over",
                },
                "message": r.message,
                "telegram_sent": r.notified,
            }),
            Outcome::Duplicate(d) => serde_json::json!({
                "recorded": false,
                "reason": "같은 가맹점·금액의 결제가 10분 안에 이미 있어 저장하지 않았습니다. 사용자가 진짜 한 번 더 쓴 거라고 하면 force:true 로 다시 부르세요.",
                "requested": { "merchant": merchant, "amount": args.amount },
                "existing": {
                    "spend_id": d.spend_id,
                    "spent_at": d.spent_at,
                    "merchant": d.merchant,
                    "amount": d.amount,
                },
            }),
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for CmsTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("tyange-cms", env!("CARGO_PKG_VERSION")))
            .with_instructions(
            "tyange 블로그 CMS. 글 목록·조회·작성·수정·공개 전환·삭제, 포트폴리오(tyange-dev) 섹션 조회·수정, 소비 기록(결제 입력·일괄 입력·조회·삭제·월 요약·한도·분류 규칙), 결제 기록 전용 API 키 발급·조회·폐기를 한다. 소비 알림 캡처 이미지가 오면 가맹점·금액·시각을 읽어 record_spend/record_spends 로 등록한다(승인취소·환불은 등록하지 않는다). 거래내역 동기화(Claude Code가 아닌 곳에서도): Gmail 커넥터로 최신 은행·카드 거래내역(카카오뱅크·신한 등)을 읽고(암호화된 첨부는 사용자가 비밀번호를 줘야 하고, 열 수 없으면 앱 화면 캡처나 사용자가 불러 주는 잔액·내역을 쓴다), 이 서버로 반영한다: reconcile_spends 로 앱에 없는 결제를 찾아 record_spends 로 등록, list_payment_checks·check_payment 로 이미 나간 정기 출금을 납부 확인, set_current_balance 로 계좌 잔액의 합을 지금 남은 돈으로(dry_run 으로 비교해 사용자가 맞다고 한 뒤). 쓰기 전에는 무엇을 바꿀지 사용자에게 알리고 확인을 받는다. 새 글은 사용자가 공개하라고 하지 않는 한 draft 로 올린다. 포트폴리오는 섹션을 먼저 읽고 고친 전체를 보낸다.",
        )
    }
}

fn user_of(parts: &Parts) -> Result<&AuthenticatedUser, CallToolResult> {
    parts
        .extensions
        .get::<AuthenticatedUser>()
        .ok_or_else(|| fail("인증된 사용자 정보가 없습니다."))
}

/// 삭제 확인 문구: 제목, 제목이 비었으면 본문 앞 30자(공백 정리).
pub fn confirm_text(title: &str, content: &str) -> String {
    let title = title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    first_chars(content.trim(), CONFIRM_PREVIEW_CHARS)
}

/// 한도 알림을 보낼지. 결제 시각을 따로 줬으면(지난 결제) 기본은 보내지 않고, 명시하면 그 값을 따른다.
pub fn default_notify(spent_at_given: bool, notify: Option<bool>) -> bool {
    notify.unwrap_or(!spent_at_given)
}

fn key_error_text(err: KeyError) -> String {
    match err {
        KeyError::BadName => format!("이름은 1~{}자여야 합니다.", api_key::MAX_API_KEY_NAME_CHARS),
        KeyError::BadRole => "허용되지 않는 역할입니다.".to_string(),
        KeyError::LimitReached => format!(
            "키는 최대 {}개까지 만들 수 있습니다. 안 쓰는 키를 폐기하세요.",
            api_key::MAX_ACTIVE_API_KEYS
        ),
        KeyError::Db(e) => format!("키 처리 실패: {e}"),
    }
}

fn first_chars(text: &str, n: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(n)
        .collect()
}

fn check_status(status: &str) -> Result<(), &'static str> {
    if matches!(status, "draft" | "published") {
        Ok(())
    } else {
        Err("status 는 draft 또는 published 입니다.")
    }
}

fn check_date(date: &str) -> Result<(), &'static str> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|_| ())
        .map_err(|_| "published_at 은 YYYY-MM-DD 모양이어야 합니다.")
}

fn today_kst() -> String {
    (chrono::Utc::now() + chrono::Duration::hours(9))
        .format("%Y-%m-%d")
        .to_string()
}

fn to_tags(tags: Vec<TagArg>) -> Vec<Tag> {
    tags.into_iter()
        .filter(|t| !t.tag.trim().is_empty())
        .map(|t| Tag {
            tag: t.tag.trim().to_string(),
            category: t.category.trim().to_string(),
        })
        .collect()
}

fn images_json(report: &RehostReport) -> serde_json::Value {
    serde_json::json!({ "rehosted": report.rehosted, "warnings": report.warnings })
}

fn ok_json(value: serde_json::Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string_pretty(&value).unwrap_or_default(),
    )])
}

fn fail(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn internal(err: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(err.to_string(), None)
}

#[cfg(test)]
mod spend_tool_tests {
    use super::default_notify;

    #[test]
    fn past_payments_do_not_notify_unless_asked() {
        assert!(default_notify(false, None));
        assert!(!default_notify(true, None));
        assert!(default_notify(true, Some(true)));
        assert!(!default_notify(false, Some(false)));
    }
}
