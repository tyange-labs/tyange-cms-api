// Dawn of War IV 조회 API: 시드가 들어간 새 DB에서 서빙되는 Dow4Api를 그대로 부른다.
use std::sync::Arc;

use poem::{http::StatusCode, test::TestClient};
use poem_openapi::OpenApiService;
use serde_json::Value;
use sqlx::{query, sqlite::SqlitePoolOptions, SqlitePool};

use crate::{db::init_db, dow4_api::Dow4Api, models::AppState};

async fn setup() -> (SqlitePool, TestClient<poem::Route>) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    init_db(&pool).await.unwrap();
    let state = Arc::new(AppState::new(pool.clone()));
    let service = OpenApiService::new(Dow4Api { state }, "test", "1.0");
    (pool, TestClient::new(poem::Route::new().nest("/", service)))
}

async fn get(cli: &TestClient<poem::Route>, path: &str) -> (StatusCode, Value) {
    let resp = cli.get(path).send().await;
    let status = resp.0.status();
    let body = resp.0.into_body().into_string().await.unwrap();
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn factions_are_seeded_with_counts() {
    let (_, cli) = setup().await;
    let (status, body) = get(&cli, "/dow4/factions").await;
    assert_eq!(status, StatusCode::OK);
    let factions = body["data"].as_array().unwrap();
    let ids: Vec<&str> = factions.iter().map(|f| f["faction_id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["space-marines", "orks", "necrons", "adeptus-mechanicus"]);
    let counts: Vec<i64> = factions.iter().map(|f| f["unit_count"].as_i64().unwrap()).collect();
    assert_eq!(counts, [15, 15, 15, 14]);
    assert_eq!(factions[0]["subfactions"], "Blood Ravens, Dark Angels");
    assert_eq!(factions[1]["subfactions"], Value::Null);
}

#[tokio::test]
async fn init_db_twice_keeps_seed_and_edits() {
    let (pool, cli) = setup().await;
    query("UPDATE dow4_units SET name_ko = '인터세서' WHERE unit_id = 'intercessors'")
        .execute(&pool)
        .await
        .unwrap();
    init_db(&pool).await.unwrap();
    let (_, body) = get(&cli, "/dow4/units").await;
    assert_eq!(body["data"].as_array().unwrap().len(), 59);
    let (_, body) = get(&cli, "/dow4/units/intercessors").await;
    assert_eq!(body["data"]["unit"]["name_ko"], "인터세서");
}

#[tokio::test]
async fn faction_detail_has_units_and_buildings() {
    let (_, cli) = setup().await;
    let (status, body) = get(&cli, "/dow4/factions/necrons").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["faction"]["name_ko"], "네크론");
    assert_eq!(body["data"]["units"].as_array().unwrap().len(), 15);
    let buildings: Vec<&str> = body["data"]["buildings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["building_id"].as_str().unwrap())
        .collect();
    assert_eq!(buildings, ["tomb-citadel", "power-matrix", "resurrection-gallery", "tomb-pylon"]);

    let (status, _) = get(&cli, "/dow4/factions/tau").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn units_filter_by_faction_and_type() {
    let (_, cli) = setup().await;
    let (_, body) = get(&cli, "/dow4/units?faction=adeptus-mechanicus&unit_type=walker").await;
    let names: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["name_en"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Ironstrider Ballistarius", "Kastelan Robots", "Onager Dunecrawler", "Knight Castellan"]
    );

    let (_, body) = get(&cli, "/dow4/units?unit_type=walker").await;
    assert_eq!(body["data"].as_array().unwrap().len(), 10);

    let (status, _) = get(&cli, "/dow4/units?unit_type=titan").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unit_detail_returns_stats_by_patch() {
    let (pool, cli) = setup().await;
    let (status, body) = get(&cli, "/dow4/units/c-tan-shard-of-the-void-dragon").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["unit"]["unit_type"], "construct");
    assert_eq!(body["data"]["stats"], serde_json::json!([]));

    query(
        "INSERT INTO dow4_unit_stats (unit_id, patch_version, stat_key, stat_value, source_url)
         VALUES ('intercessors', '1.0.1', 'health', 640, 'https://example.com/patch')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_, body) = get(&cli, "/dow4/units/intercessors").await;
    let stat = &body["data"]["stats"][0];
    assert_eq!(stat["patch_version"], "1.0.1");
    assert_eq!(stat["stat_key"], "health");
    assert_eq!(stat["stat_value"], 640.0);

    let (status, _) = get(&cli, "/dow4/units/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn buildings_filter_by_faction() {
    let (_, cli) = setup().await;
    let (_, body) = get(&cli, "/dow4/buildings").await;
    assert_eq!(body["data"].as_array().unwrap().len(), 10);
    let (_, body) = get(&cli, "/dow4/buildings?faction=orks").await;
    assert_eq!(body["data"][0]["name_ko"], "와아아그! 배너");
}

#[tokio::test]
async fn only_published_builds_are_visible() {
    let (pool, cli) = setup().await;
    for (title, status) in [("공개 빌드", "published"), ("초안 빌드", "draft")] {
        query(
            "INSERT INTO dow4_build_orders (faction_id, vs_faction_id, title, status, author_id)
             VALUES ('orks', 'necrons', ?, ?, 'tyange')",
        )
        .bind(title)
        .bind(status)
        .execute(&pool)
        .await
        .unwrap();
    }
    query(
        "INSERT INTO dow4_build_steps (build_id, step_no, at_time, action) VALUES
         (1, 2, '0:40', '보이즈 두 번째 분대'), (1, 1, '0:00', '그레친으로 거점 점령')",
    )
    .execute(&pool)
    .await
    .unwrap();

    let (_, body) = get(&cli, "/dow4/builds?faction=orks").await;
    let builds = body["data"].as_array().unwrap();
    assert_eq!(builds.len(), 1);
    assert_eq!(builds[0]["title"], "공개 빌드");

    let (status, body) = get(&cli, "/dow4/builds/1").await;
    assert_eq!(status, StatusCode::OK);
    let steps = body["data"]["steps"].as_array().unwrap();
    assert_eq!(steps[0]["action"], "그레친으로 거점 점령");
    assert_eq!(steps[1]["at_time"], "0:40");

    let (status, _) = get(&cli, "/dow4/builds/2").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
