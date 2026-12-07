//! Dawn of War IV 가이드 조회 API. 전부 공개 GET이다(쓰기 API는 다음 단계 — 그때는 `AuthGuard`로 막는다).
//! 표와 시드는 `src/dow4.rs`.

use std::sync::Arc;

use poem::http::StatusCode;
use poem_openapi::{
    param::{Path, Query},
    payload::Json,
    Object, OpenApi,
};
use sqlx::{query_as, FromRow, QueryBuilder, Sqlite};

use crate::dow4::UNIT_TYPES;
use crate::models::{ApiResponse, AppState};

#[derive(Debug, FromRow, Object)]
pub struct Dow4Faction {
    pub faction_id: String,
    pub name_en: String,
    pub name_ko: String,
    pub tagline: String,
    pub summary: String,
    pub playstyle: String,
    /// 쉼표로 구분한 하위 진영(예: "Blood Ravens, Dark Angels"). 없으면 null.
    pub subfactions: Option<String>,
    pub source_url: String,
    pub unit_count: i64,
    pub building_count: i64,
}

#[derive(Debug, FromRow, Object)]
pub struct Dow4Unit {
    pub unit_id: String,
    pub faction_id: String,
    pub name_en: String,
    /// 공식 한국어 명칭이 확인되기 전까지 null.
    pub name_ko: Option<String>,
    /// infantry | walker | vehicle | beast | construct | aircraft | deployment
    pub unit_type: String,
    pub role: String,
    pub description: Option<String>,
    pub source_url: String,
    pub updated_at: String,
}

#[derive(Debug, FromRow, Object)]
pub struct Dow4UnitStat {
    pub patch_version: String,
    pub stat_key: String,
    pub stat_value: f64,
    pub source_url: String,
    pub updated_at: String,
}

#[derive(Debug, Object)]
pub struct Dow4UnitDetail {
    pub unit: Dow4Unit,
    /// 패치별 수치. 아직 공개된 수치가 없으면 빈 배열이다.
    pub stats: Vec<Dow4UnitStat>,
}

#[derive(Debug, FromRow, Object)]
pub struct Dow4Building {
    pub building_id: String,
    pub faction_id: String,
    pub name_en: String,
    pub name_ko: Option<String>,
    pub description: String,
    pub source_url: String,
}

#[derive(Debug, Object)]
pub struct Dow4FactionDetail {
    pub faction: Dow4Faction,
    pub units: Vec<Dow4Unit>,
    pub buildings: Vec<Dow4Building>,
}

#[derive(Debug, FromRow, Object)]
pub struct Dow4BuildOrder {
    pub build_id: i64,
    pub faction_id: String,
    pub vs_faction_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub patch_version: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, FromRow, Object)]
pub struct Dow4BuildStep {
    pub step_no: i64,
    /// 게임 시간(예: "0:45"). 정하지 않은 단계는 null.
    pub at_time: Option<String>,
    pub action: String,
    pub note: Option<String>,
}

#[derive(Debug, Object)]
pub struct Dow4BuildOrderDetail {
    pub build: Dow4BuildOrder,
    pub steps: Vec<Dow4BuildStep>,
}

type ApiResult<T> = poem::Result<Json<ApiResponse<T>>>;

fn ok<T>(data: T) -> ApiResult<T>
where
    T: poem_openapi::types::Type
        + poem_openapi::types::ParseFromJSON
        + poem_openapi::types::ToJSON
        + Send
        + Sync,
{
    Ok(Json(ApiResponse {
        status: true,
        data: Some(data),
        message: None,
    }))
}

fn db_error(err: sqlx::Error) -> poem::Error {
    poem::Error::from_string(
        format!("dow4 조회 실패: {err}"),
        StatusCode::INTERNAL_SERVER_ERROR,
    )
}

fn not_found(what: &str, id: &str) -> poem::Error {
    poem::Error::from_string(format!("{what}을(를) 찾을 수 없습니다: {id}"), StatusCode::NOT_FOUND)
}

const FACTION_SELECT: &str = r#"
    SELECT f.faction_id, f.name_en, f.name_ko, f.tagline, f.summary, f.playstyle, f.subfactions, f.source_url,
           (SELECT COUNT(*) FROM dow4_units u WHERE u.faction_id = f.faction_id) AS unit_count,
           (SELECT COUNT(*) FROM dow4_buildings b WHERE b.faction_id = f.faction_id) AS building_count
    FROM dow4_factions f
"#;

const UNIT_SELECT: &str = r#"
    SELECT unit_id, faction_id, name_en, name_ko, unit_type, role, description, source_url,
           CAST(updated_at AS TEXT) AS updated_at
    FROM dow4_units
"#;

const BUILDING_SELECT: &str = r#"
    SELECT building_id, faction_id, name_en, name_ko, description, source_url
    FROM dow4_buildings
"#;

const BUILD_SELECT: &str = r#"
    SELECT build_id, faction_id, vs_faction_id, title, summary, patch_version,
           CAST(updated_at AS TEXT) AS updated_at
    FROM dow4_build_orders
"#;

pub struct Dow4Api {
    pub state: Arc<AppState>,
}

#[OpenApi]
impl Dow4Api {
    /// 진영 목록(유닛·건물 수 포함).
    #[oai(path = "/dow4/factions", method = "get")]
    async fn list_factions(&self) -> ApiResult<Vec<Dow4Faction>> {
        let rows = query_as::<_, Dow4Faction>(&format!("{FACTION_SELECT} ORDER BY f.sort_order"))
            .fetch_all(&self.state.db)
            .await
            .map_err(db_error)?;
        ok(rows)
    }

    /// 진영 하나와 그 진영의 유닛·건물.
    #[oai(path = "/dow4/factions/:faction_id", method = "get")]
    async fn get_faction(&self, faction_id: Path<String>) -> ApiResult<Dow4FactionDetail> {
        let db = &self.state.db;
        let faction = query_as::<_, Dow4Faction>(&format!("{FACTION_SELECT} WHERE f.faction_id = ?"))
            .bind(&faction_id.0)
            .fetch_optional(db)
            .await
            .map_err(db_error)?
            .ok_or_else(|| not_found("진영", &faction_id.0))?;
        let units = query_as::<_, Dow4Unit>(&format!("{UNIT_SELECT} WHERE faction_id = ? ORDER BY sort_order"))
            .bind(&faction_id.0)
            .fetch_all(db)
            .await
            .map_err(db_error)?;
        let buildings =
            query_as::<_, Dow4Building>(&format!("{BUILDING_SELECT} WHERE faction_id = ? ORDER BY sort_order"))
                .bind(&faction_id.0)
                .fetch_all(db)
                .await
                .map_err(db_error)?;
        ok(Dow4FactionDetail { faction, units, buildings })
    }

    /// 유닛 목록. `faction`(진영 id)과 `unit_type`으로 거를 수 있다.
    #[oai(path = "/dow4/units", method = "get")]
    async fn list_units(
        &self,
        faction: Query<Option<String>>,
        unit_type: Query<Option<String>>,
    ) -> ApiResult<Vec<Dow4Unit>> {
        if let Some(t) = unit_type.0.as_deref() {
            if !UNIT_TYPES.contains(&t) {
                return Err(poem::Error::from_string(
                    format!("unit_type 은 {} 중 하나여야 합니다.", UNIT_TYPES.join(", ")),
                    StatusCode::BAD_REQUEST,
                ));
            }
        }
        let mut qb = QueryBuilder::<Sqlite>::new(UNIT_SELECT);
        qb.push(" WHERE 1 = 1");
        if let Some(f) = faction.0 {
            qb.push(" AND faction_id = ").push_bind(f);
        }
        if let Some(t) = unit_type.0 {
            qb.push(" AND unit_type = ").push_bind(t);
        }
        qb.push(" ORDER BY sort_order");
        let rows = qb
            .build_query_as::<Dow4Unit>()
            .fetch_all(&self.state.db)
            .await
            .map_err(db_error)?;
        ok(rows)
    }

    /// 유닛 하나와 패치별 수치.
    #[oai(path = "/dow4/units/:unit_id", method = "get")]
    async fn get_unit(&self, unit_id: Path<String>) -> ApiResult<Dow4UnitDetail> {
        let db = &self.state.db;
        let unit = query_as::<_, Dow4Unit>(&format!("{UNIT_SELECT} WHERE unit_id = ?"))
            .bind(&unit_id.0)
            .fetch_optional(db)
            .await
            .map_err(db_error)?
            .ok_or_else(|| not_found("유닛", &unit_id.0))?;
        let stats = query_as::<_, Dow4UnitStat>(
            r#"
            SELECT patch_version, stat_key, stat_value, source_url, CAST(updated_at AS TEXT) AS updated_at
            FROM dow4_unit_stats
            WHERE unit_id = ?
            ORDER BY updated_at DESC, stat_key
            "#,
        )
        .bind(&unit_id.0)
        .fetch_all(db)
        .await
        .map_err(db_error)?;
        ok(Dow4UnitDetail { unit, stats })
    }

    /// 건물 목록. `faction`으로 거를 수 있다.
    #[oai(path = "/dow4/buildings", method = "get")]
    async fn list_buildings(&self, faction: Query<Option<String>>) -> ApiResult<Vec<Dow4Building>> {
        let mut qb = QueryBuilder::<Sqlite>::new(BUILDING_SELECT);
        if let Some(f) = faction.0 {
            qb.push(" WHERE faction_id = ").push_bind(f);
        }
        qb.push(" ORDER BY sort_order");
        let rows = qb
            .build_query_as::<Dow4Building>()
            .fetch_all(&self.state.db)
            .await
            .map_err(db_error)?;
        ok(rows)
    }

    /// 공개된 빌드 오더 목록(최근 수정 순). `faction`으로 거를 수 있다.
    #[oai(path = "/dow4/builds", method = "get")]
    async fn list_builds(&self, faction: Query<Option<String>>) -> ApiResult<Vec<Dow4BuildOrder>> {
        let mut qb = QueryBuilder::<Sqlite>::new(BUILD_SELECT);
        qb.push(" WHERE status = 'published'");
        if let Some(f) = faction.0 {
            qb.push(" AND faction_id = ").push_bind(f);
        }
        qb.push(" ORDER BY updated_at DESC, build_id DESC");
        let rows = qb
            .build_query_as::<Dow4BuildOrder>()
            .fetch_all(&self.state.db)
            .await
            .map_err(db_error)?;
        ok(rows)
    }

    /// 공개된 빌드 오더 하나와 단계. 초안(draft)은 404.
    #[oai(path = "/dow4/builds/:build_id", method = "get")]
    async fn get_build(&self, build_id: Path<i64>) -> ApiResult<Dow4BuildOrderDetail> {
        let db = &self.state.db;
        let build = query_as::<_, Dow4BuildOrder>(&format!(
            "{BUILD_SELECT} WHERE build_id = ? AND status = 'published'"
        ))
        .bind(build_id.0)
        .fetch_optional(db)
        .await
        .map_err(db_error)?
        .ok_or_else(|| not_found("빌드 오더", &build_id.0.to_string()))?;
        let steps = query_as::<_, Dow4BuildStep>(
            "SELECT step_no, at_time, action, note FROM dow4_build_steps WHERE build_id = ? ORDER BY step_no",
        )
        .bind(build_id.0)
        .fetch_all(db)
        .await
        .map_err(db_error)?;
        ok(Dow4BuildOrderDetail { build, steps })
    }
}
