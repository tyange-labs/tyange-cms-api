// 소비 한도 알림: 실제로 서빙되는 SpendApi를 API 키 인증·가짜 텔레그램 서버와 함께 부른다.
use std::{
    env,
    sync::{Arc, Mutex},
};

use poem::{
    endpoint::BoxEndpoint, handler, http::StatusCode, listener::TcpListener, test::TestClient,
    web::{Data, Json as PoemJson},
    post, EndpointExt, Response, Route, Server,
};
use poem_openapi::OpenApiService;
use serde_json::{json, Value};
use sqlx::{query, query_scalar, sqlite::SqlitePoolOptions, SqlitePool};
use tyange_cms_api::auth::{api_key::ApiKeyVerifier, jwt::Claims};

use crate::{
    db::init_db,
    models::AppState,
    openapi::{ApiKeysApi, PostsApi},
    spend::{self, Telegram},
    spend_api::SpendApi,
};

type Sent = Arc<Mutex<Vec<Value>>>;

#[handler]
async fn fake_sendmessage(Data(sent): Data<&Sent>, PoemJson(body): PoemJson<Value>) -> StatusCode {
    sent.lock().unwrap().push(body);
    StatusCode::OK
}

#[handler]
fn fake_telegram_down() -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

/// 127.0.0.1의 빈 포트에 가짜 텔레그램(`/bot<토큰>/sendMessage`)을 띄우고 주소를 돌려준다.
async fn fake_telegram(ok: bool) -> (String, Sent) {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);
    let sent: Sent = Arc::default();
    let app = if ok {
        Route::new()
            .at("/:bot/sendMessage", post(fake_sendmessage))
            .data(sent.clone())
            .boxed()
    } else {
        Route::new().at("/:bot/sendMessage", post(fake_telegram_down)).boxed()
    };
    tokio::spawn(Server::new(TcpListener::bind(addr.to_string())).run(app));
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    (format!("http://{addr}"), sent)
}

struct Harness {
    pool: SqlitePool,
    cli: TestClient<BoxEndpoint<'static, Response>>,
}

fn jwt(user: &str, role: &str) -> String {
    Claims::create_access_token(user, role, b"test-access-secret").unwrap()
}

async fn harness(telegram: Option<Telegram>) -> Harness {
    env::set_var("JWT_ACCESS_SECRET", "test-access-secret");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    init_db(&pool).await.unwrap();
    let state = Arc::new(AppState::new(pool.clone()));
    let service = OpenApiService::new(
        (
            PostsApi { state: state.clone() },
            ApiKeysApi { state: state.clone() },
            SpendApi { state, telegram },
        ),
        "test",
        "1.0",
    );
    Harness {
        cli: TestClient::new(
            Route::new()
                .nest("/", service)
                .data(ApiKeyVerifier::new(pool.clone()))
                .map_to_response()
                .boxed(),
        ),
        pool,
    }
}

impl Harness {
    async fn create_key(&self, role: &str) -> String {
        let response = self
            .cli
            .post("/admin/api-keys")
            .header("Authorization", jwt("admin", "admin"))
            .body_json(&json!({ "name": "shortcut", "role": role }))
            .send()
            .await;
        response.assert_status_is_ok();
        let body: Value = response.json().await.value().deserialize();
        body["data"]["key"].as_str().unwrap().to_string()
    }

    async fn spend(&self, key: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .cli
            .post("/spend")
            .header("Authorization", format!("Bearer {key}"))
            .body_json(&body)
            .send()
            .await;
        let status = response.0.status();
        let text = response.0.into_body().into_string().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn a_spend_key_records_classifies_and_notifies() {
    let (base, sent) = fake_telegram(true).await;
    let h = harness(Some(Telegram::new("SECRET".into(), "42".into(), base))).await;
    let key = h.create_key("spend").await;

    let (status, body) = h
        .spend(&key, json!({ "merchant": "GS25 강남점", "amount": "5,000원", "card": "현대카드" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let data = &body["data"];
    assert_eq!(data["category"], "편의점");
    assert_eq!(data["amount"], 5000);
    assert_eq!(data["month_total"], 5000);
    assert_eq!(data["month_limit"], 100_000);
    assert_eq!(data["level"], "normal");
    assert_eq!(data["notified"], true);

    // 숫자 금액도 받는다. 누적: 5,000 + 77,000 = 82,000 → 80% 이상 = 임박.
    let (_, body) = h.spend(&key, json!({ "merchant": "cu 역삼", "amount": 77000 })).await;
    assert_eq!(body["data"]["month_total"], 82_000);
    assert_eq!(body["data"]["level"], "warn");
    assert!(body["data"]["message"].as_str().unwrap().starts_with("⚠️ 한도 임박 편의점 77,000원 (cu 역삼)\n이번 달 82,000원 / 100,000원 (82%)"));

    // 100% 이상 = 초과.
    let (_, body) = h.spend(&key, json!({ "merchant": "세븐일레븐", "amount": "18000" })).await;
    assert_eq!(body["data"]["level"], "over");
    assert!(body["data"]["message"].as_str().unwrap().starts_with("🚨 한도 초과!"));

    // 다른 카테고리는 따로 센다.
    let (_, body) = h.spend(&key, json!({ "merchant": "스타벅스", "amount": 4500 })).await;
    assert_eq!(body["data"]["category"], "카페");
    assert_eq!(body["data"]["month_total"], 4500);
    assert_eq!(body["data"]["week_total"], 5000 + 77_000 + 18_000 + 4500);

    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[0]["chat_id"], "42");
    assert!(sent[0]["text"].as_str().unwrap().starts_with("편의점 5,000원 (GS25 강남점)"));
}

#[tokio::test]
async fn telegram_failure_still_stores_the_payment() {
    let (base, _) = fake_telegram(false).await;
    let h = harness(Some(Telegram::new("SECRET".into(), "42".into(), base))).await;
    let key = h.create_key("spend").await;
    let (status, body) = h.spend(&key, json!({ "merchant": "택시", "amount": 9800 })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["notified"], false);
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 1);
}

#[tokio::test]
async fn without_telegram_config_it_only_records() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    let (status, body) = h.spend(&key, json!({ "merchant": "알수없는상점", "amount": 12000 })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"]["category"], "미분류");
    assert_eq!(body["data"]["notified"], false);
}

#[tokio::test]
async fn only_spend_and_admin_roles_may_record() {
    let h = harness(None).await;
    let body = json!({ "merchant": "GS25", "amount": 1000 });

    let no_auth = h.cli.post("/spend").body_json(&body).send().await;
    no_auth.assert_status(StatusCode::UNAUTHORIZED);

    let user_key = h.create_key("user").await;
    assert_eq!(h.spend(&user_key, body.clone()).await.0, StatusCode::FORBIDDEN);

    let admin_key = h.create_key("admin").await;
    assert_eq!(h.spend(&admin_key, body.clone()).await.0, StatusCode::OK);

    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 1, "거부된 요청은 아무것도 저장하지 않는다");
}

#[tokio::test]
async fn a_spend_key_cannot_do_anything_else() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    let auth = format!("Bearer {key}");

    h.cli.get("/spend/summary").header("Authorization", &auth).send().await
        .assert_status(StatusCode::FORBIDDEN);
    h.cli.get("/admin/posts").header("Authorization", &auth).send().await
        .assert_status(StatusCode::FORBIDDEN);
    h.cli
        .post("/post/upload")
        .header("Authorization", &auth)
        .body_json(&json!({
            "title": "t", "description": "d", "published_at": "2026-12-01",
            "tags": [], "content": "c", "status": "draft"
        }))
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let mint = h
        .cli
        .post("/admin/api-keys")
        .header("Authorization", &auth)
        .body_json(&json!({ "name": "x", "role": "admin" }))
        .send()
        .await;
    assert_ne!(mint.0.status(), StatusCode::OK, "spend 키로 키를 만들면 안 된다");
}

#[tokio::test]
async fn bad_input_is_rejected_without_storing() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    for body in [
        json!({ "merchant": "GS25", "amount": "무료" }),
        json!({ "merchant": "GS25", "amount": 0 }),
        json!({ "merchant": "GS25", "amount": null }),
        json!({ "merchant": "가".repeat(201), "amount": 1000 }),
    ] {
        let (status, _) = h.spend(&key, body.clone()).await;
        assert!(status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY, "{body}: {status}");
    }
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn summary_lists_limits_and_unlimited_categories() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    h.spend(&key, json!({ "merchant": "GS25", "amount": 85_000 })).await;
    query("DELETE FROM spend_limit WHERE category = '예비비'").execute(&h.pool).await.unwrap();
    h.spend(&key, json!({ "merchant": "알수없는상점", "amount": 7000 })).await;

    let response = h
        .cli
        .get("/spend/summary")
        .header("Authorization", jwt("admin", "admin"))
        .send()
        .await;
    response.assert_status_is_ok();
    let body: Value = response.json().await.value().deserialize();
    let cats = body["data"]["categories"].as_array().unwrap();
    let conv = cats.iter().find(|c| c["category"] == "편의점").unwrap();
    assert_eq!(conv["month_total"], 85_000);
    assert_eq!(conv["percent"], 85);
    assert_eq!(conv["level"], "warn");
    let etc = cats.iter().find(|c| c["category"] == "미분류").unwrap();
    assert_eq!(etc["month_total"], 7000);
    assert_eq!(etc["month_limit"], Value::Null);
    assert_eq!(body["data"]["week_total"], 92_000);
}

#[tokio::test]
async fn reinit_keeps_user_edits_to_limits_and_rules() {
    let h = harness(None).await;
    query("UPDATE spend_limit SET monthly_limit = 50000 WHERE category = '카페'").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_rule WHERE keyword = '다이소'").execute(&h.pool).await.unwrap();
    init_db(&h.pool).await.unwrap();
    let limit: i64 = query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = '카페'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(limit, 50_000);
    let daiso: i64 = query_scalar("SELECT COUNT(*) FROM spend_rule WHERE keyword = '다이소'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(daiso, 0, "지운 규칙이 재시작마다 되살아나면 안 된다");
}

#[tokio::test]
async fn seed_v2_applies_once_to_an_already_seeded_database() {
    let h = harness(None).await;

    // 운영 DB 흉내: v1만 시드된 상태(v2 규칙·한도·버전 표시가 없다).
    query("DELETE FROM spend_rule WHERE keyword IN ('씨유', '약국', '네이버페이')").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_limit WHERE category IN ('의료', '간편결제')").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_meta").execute(&h.pool).await.unwrap();
    query("UPDATE spend_limit SET monthly_limit = 55000 WHERE category = '카페'").execute(&h.pool).await.unwrap();

    init_db(&h.pool).await.unwrap();
    let rule: i64 = query_scalar("SELECT COUNT(*) FROM spend_rule WHERE keyword IN ('씨유', '약국', '네이버페이')")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(rule, 3, "빠진 v2 규칙이 채워진다");
    let limit: i64 = query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = '의료'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(limit, 100_000);
    let coffee: i64 = query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = '카페'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(coffee, 55_000, "사용자가 고친 기존 한도는 그대로");

    // 그 뒤 사용자가 지운 규칙·한도는 재시작해도 되살아나지 않는다.
    query("DELETE FROM spend_rule WHERE keyword = '약국'").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_limit WHERE category = '의료'").execute(&h.pool).await.unwrap();
    init_db(&h.pool).await.unwrap();
    let revived: i64 = query_scalar("SELECT COUNT(*) FROM spend_rule WHERE keyword = '약국'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(revived, 0);
    let revived: i64 = query_scalar("SELECT COUNT(*) FROM spend_limit WHERE category = '의료'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(revived, 0);
}

#[tokio::test]
async fn a_blank_merchant_is_recorded_as_unknown() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    // 애플페이가 가맹점명을 비워 보내는 경우: 빈 문자열·공백·null·생략 모두 기록한다.
    for (i, body) in [
        json!({ "merchant": "", "amount": 1100 }),
        json!({ "merchant": "   ", "amount": 1200 }),
        json!({ "merchant": null, "amount": 1300 }),
        json!({ "amount": 1400 }),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, resp) = h.spend(&key, body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{i}: {body}");
        assert_eq!(resp["data"]["category"], "미분류");
    }
    let names: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE merchant = '가맹점 미확인'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(names, 4);
    // 금액이 없으면 여전히 거부한다.
    let (status, _) = h.spend(&key, json!({ "merchant": "", "amount": "무료" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

// ───────────── 대시보드용 조회·계획 API ─────────────

impl Harness {
    async fn admin_get(&self, path: &str) -> (StatusCode, Value) {
        let response = self.cli.get(path).header("Authorization", jwt("admin", "admin")).send().await;
        let status = response.0.status();
        let text = response.0.into_body().into_string().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn admin_put(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let response = self.cli.put(path).header("Authorization", jwt("admin", "admin")).body_json(&body).send().await;
        let status = response.0.status();
        let text = response.0.into_body().into_string().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

/// 저장 형식(UTC)으로 직접 넣는다. `utc`는 "YYYY-MM-DD HH:MM:SS".
async fn insert_at(h: &Harness, utc: &str, merchant: &str, amount: i64, category: &str) {
    query("INSERT INTO spend_log (spent_at, merchant, amount, card, category) VALUES (?, ?, ?, '체크', ?)")
        .bind(utc)
        .bind(merchant)
        .bind(amount)
        .bind(category)
        .execute(&h.pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn list_covers_kst_days_with_an_inclusive_start_and_exclusive_end() {
    let h = harness(None).await;
    // KST 12/10은 UTC 12/9 15:00 ~ 12/10 15:00
    insert_at(&h, "2026-12-09 14:59:59", "전날 마지막 초", 1, "미분류").await; // KST 12/9 23:59:59 → 밖
    insert_at(&h, "2026-12-09 15:00:00", "12/10 첫 초", 2, "미분류").await; // KST 12/10 00:00:00 → 안(포함)
    insert_at(&h, "2026-12-09 15:30:00", "12/10 자정 직후", 3, "카페").await; // KST 00:30
    insert_at(&h, "2026-12-10 14:59:59", "12/10 마지막 초", 4, "편의점").await; // KST 23:59:59 → 안
    insert_at(&h, "2026-12-10 15:00:00", "12/11 첫 초", 5, "미분류").await; // to=12/11 이면 밖

    let (status, body) = h.admin_get("/spend?from=2026-12-10&to=2026-12-11").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["data"]["spends"].as_array().unwrap();
    let merchants: Vec<&str> = rows.iter().map(|r| r["merchant"].as_str().unwrap()).collect();
    assert_eq!(merchants, ["12/10 마지막 초", "12/10 자정 직후", "12/10 첫 초"], "최신순, 끝 날짜는 포함하지 않는다");
    assert_eq!(rows[2]["spent_at"], "2026-12-10T00:00:00+09:00", "KST 오프셋 ISO로 돌려준다");
    assert_eq!(rows[0]["spent_at"], "2026-12-10T23:59:59+09:00");
    assert_eq!(rows[1]["category"], "카페");
}

#[tokio::test]
async fn list_respects_limit_and_rejects_bad_ranges() {
    let h = harness(None).await;
    for i in 0..5 {
        insert_at(&h, &format!("2026-12-10 0{i}:00:00"), &format!("가게{i}"), 100 + i, "미분류").await;
    }
    let (_, body) = h.admin_get("/spend?from=2026-12-01&to=2027-01-01&limit=2").await;
    assert_eq!(body["data"]["spends"].as_array().unwrap().len(), 2);
    for path in [
        "/spend?from=12/10&to=2026-12-11",
        "/spend?from=2026-12-11&to=2026-12-10",
        "/spend?from=2026-12-10&to=2026-12-10",
        "/spend?from=2026-13-40&to=2026-12-11",
    ] {
        let (status, _) = h.admin_get(path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
    }
}

#[tokio::test]
async fn dashboard_endpoints_are_admin_only() {
    let h = harness(None).await;
    let spend_key = h.create_key("spend").await;
    let user_key = h.create_key("user").await;
    for path in ["/spend?from=2026-12-01&to=2026-12-31", "/spend/limits", "/spend/plan"] {
        h.cli.get(path).send().await.assert_status(StatusCode::UNAUTHORIZED);
        for key in [&spend_key, &user_key] {
            let r = h.cli.get(path).header("Authorization", format!("Bearer {key}")).send().await;
            r.assert_status(StatusCode::FORBIDDEN);
        }
    }
    let r = h
        .cli
        .put("/spend/plan")
        .header("Authorization", format!("Bearer {spend_key}"))
        .body_json(&json!({ "cycle_start_day": 10, "allowance_target": 1, "kept": 1, "holding": 1, "items": [] }))
        .send()
        .await;
    r.assert_status(StatusCode::FORBIDDEN);
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 0, "거부된 요청은 아무것도 저장하지 않는다");
}

#[tokio::test]
async fn limits_endpoint_lists_the_seeded_and_edited_limits() {
    let h = harness(None).await;
    query("UPDATE spend_limit SET monthly_limit = 123456 WHERE category = '카페'").execute(&h.pool).await.unwrap();
    let (status, body) = h.admin_get("/spend/limits").await;
    assert_eq!(status, StatusCode::OK);
    let limits = body["data"]["limits"].as_array().unwrap();
    let coffee = limits.iter().find(|l| l["category"] == "카페").unwrap();
    assert_eq!(coffee["monthly_limit"], 123456);
    assert!(limits.iter().any(|l| l["category"] == "의료"), "시드 v2 카테고리도 보인다");
}

fn sample_plan() -> Value {
    json!({
        "cycle_start_day": 10, "allowance_target": 400000, "kept": 1430000, "holding": 300000,
        "items": [
            { "date": "2026-12-10", "title": "  월급 입금  ", "amount": 1430000, "kind": "income" },
            { "date": "2026-12-15", "title": "카드 결제", "amount": -1119204, "kind": "expense" }
        ],
        "next_kept_note": "다음 주기 남기는 금액 750,000원"
    })
}

#[tokio::test]
async fn plan_round_trips_and_trims_titles() {
    let h = harness(None).await;
    let (_, empty) = h.admin_get("/spend/plan").await;
    assert_eq!(empty["data"]["plan"], Value::Null, "저장 전에는 null");

    let (status, put) = h.admin_put("/spend/plan", sample_plan()).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["data"]["plan"]["items"][0]["title"], "월급 입금", "제목 앞뒤 공백을 지운다");

    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["kept"], 1430000);
    assert_eq!(got["data"]["plan"]["items"][1]["amount"], -1119204);
    assert_eq!(got["data"]["plan"]["next_kept_note"], "다음 주기 남기는 금액 750,000원");

    // 덮어쓰기(통째 교체)
    let mut next = sample_plan();
    next["kept"] = json!(750000);
    next["items"] = json!([]);
    h.admin_put("/spend/plan", next).await;
    let (_, again) = h.admin_get("/spend/plan").await;
    assert_eq!(again["data"]["plan"]["kept"], 750000);
    assert_eq!(again["data"]["plan"]["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn plan_validation_rejects_bad_input_without_saving() {
    let h = harness(None).await;
    let mut cases: Vec<(&str, Value)> = Vec::new();
    for (name, edit) in [
        ("월급일 0", json!({ "cycle_start_day": 0 })),
        ("월급일 29", json!({ "cycle_start_day": 29 })),
        ("음수 남기는 금액", json!({ "kept": -1 })),
        ("너무 큰 보유금", json!({ "holding": 1_000_000_001i64 })),
        ("잘못된 날짜", json!({ "items": [{ "date": "12/15", "title": "x", "amount": -1, "kind": "expense" }] })),
        ("없는 날짜", json!({ "items": [{ "date": "2026-02-31", "title": "x", "amount": -1, "kind": "expense" }] })),
        ("빈 제목", json!({ "items": [{ "date": "2026-12-15", "title": "  ", "amount": -1, "kind": "expense" }] })),
        ("알 수 없는 종류", json!({ "items": [{ "date": "2026-12-15", "title": "x", "amount": -1, "kind": "gift" }] })),
        ("긴 메모", json!({ "next_kept_note": "가".repeat(201) })),
    ] {
        let mut plan = sample_plan();
        for (k, v) in edit.as_object().unwrap() {
            plan[k] = v.clone();
        }
        cases.push((name, plan));
    }
    let many: Vec<Value> = (0..101).map(|i| json!({ "date": "2026-12-15", "title": format!("항목{i}"), "amount": -1, "kind": "info" })).collect();
    let mut over = sample_plan();
    over["items"] = json!(many);
    cases.push(("항목 101개", over));

    for (name, body) in cases {
        let (status, _) = h.admin_put("/spend/plan", body).await;
        assert!(status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY, "{name}: {status}");
    }
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 0, "검증에 실패한 계획은 저장되지 않는다");
}

fn small_plan() -> Value {
    json!({ "cycle_start_day": 10, "allowance_target": 100, "kept": 200, "holding": 50, "items": [] })
}

#[tokio::test]
async fn a_dashboard_key_reads_and_edits_the_plan_but_nothing_else() {
    let h = harness(None).await;
    let key = h.create_key("dashboard").await;
    let auth = format!("Bearer {key}");
    for path in ["/spend?from=2026-12-01&to=2026-12-31", "/spend/limits", "/spend/plan", "/spend/summary", "/spend/audit"] {
        h.cli.get(path).header("Authorization", &auth).send().await.assert_status_is_ok();
    }
    h.cli.put("/spend/plan").header("Authorization", &auth).body_json(&small_plan()).send().await.assert_status_is_ok();
    // 결제 기록(POST /spend)은 spend·admin 키만 — 대시보드 키는 안 된다.
    let r = h
        .cli
        .post("/spend")
        .header("Authorization", &auth)
        .body_json(&json!({ "amount": 1000, "merchant": "테스트" }))
        .send()
        .await;
    r.assert_status(StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn plan_edits_are_logged_with_the_key_name() {
    let h = harness(None).await;
    let key = h.create_key("dashboard").await;
    h.cli
        .put("/spend/plan")
        .header("Authorization", format!("Bearer {key}"))
        .body_json(&small_plan())
        .send()
        .await
        .assert_status_is_ok();
    let (status, body) = h.admin_get("/spend/audit").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body["data"]["audit"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["action"], "계획 저장");
    let actor = rows[0]["actor"].as_str().unwrap();
    assert!(actor.starts_with("키:"), "키로 한 일은 키 이름으로 남는다: {actor}");
    assert!(!rows[0]["summary"].as_str().unwrap().contains("200"), "금액 값은 기록에 싣지 않는다");
}

#[tokio::test]
async fn audit_is_dashboard_only_and_rejected_plans_leave_no_trace() {
    let h = harness(None).await;
    let spend_key = h.create_key("spend").await;
    h.cli.get("/spend/audit").send().await.assert_status(StatusCode::UNAUTHORIZED);
    h.cli
        .get("/spend/audit")
        .header("Authorization", format!("Bearer {spend_key}"))
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    let admin = format!("Bearer {}", jwt("admin1", "admin"));
    let bad = json!({ "cycle_start_day": 99, "allowance_target": 1, "kept": 1, "holding": 1, "items": [] });
    h.cli.put("/spend/plan").header("Authorization", &admin).body_json(&bad).send().await.assert_status(StatusCode::BAD_REQUEST);
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_audit").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 0, "거부된 편집은 기록하지 않는다");
}

#[tokio::test]
async fn plan_keeps_a_valid_period_and_old_plans_have_none() {
    let h = harness(None).await;
    // 예전 형식(기간 필드 없음)으로 저장된 계획도 읽힌다.
    query("INSERT INTO spend_meta (key, value) VALUES ('plan', ?)")
        .bind(r#"{"cycle_start_day":10,"allowance_target":0,"kept":5,"holding":0,"items":[],"next_kept_note":null}"#)
        .execute(&h.pool)
        .await
        .unwrap();
    let (_, got) = h.admin_get("/spend/plan").await;
    assert!(got["data"]["plan"]["period_start"].is_null());

    let mut plan = small_plan();
    plan["period_start"] = json!("2026-12-10");
    plan["period_end"] = json!("2027-01-09");
    let (status, _) = h.admin_put("/spend/plan", plan).await;
    assert_eq!(status, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["period_start"], "2026-12-10");
    assert_eq!(got["data"]["plan"]["period_end"], "2027-01-09");
}

#[tokio::test]
async fn bad_periods_are_rejected_without_saving() {
    let h = harness(None).await;
    let cases = [
        ("한쪽만", json!({ "period_start": "2026-12-10" })),
        ("거꾸로", json!({ "period_start": "2026-12-10", "period_end": "2026-12-09" })),
        ("날짜 아님", json!({ "period_start": "12/10", "period_end": "2026-12-20" })),
        ("너무 김", json!({ "period_start": "2026-01-01", "period_end": "2027-12-31" })),
    ];
    for (name, extra) in cases {
        let mut plan = small_plan();
        for (k, v) in extra.as_object().unwrap() {
            plan[k] = v.clone();
        }
        let (status, _) = h.admin_put("/spend/plan", plan).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 0);
    // 하루짜리 기간은 괜찮다.
    let mut ok = small_plan();
    ok["period_start"] = json!("2026-12-10");
    ok["period_end"] = json!("2026-12-10");
    assert_eq!(h.admin_put("/spend/plan", ok).await.0, StatusCode::OK);
}

#[tokio::test]
async fn plan_items_may_repeat_monthly_and_old_items_still_load() {
    let h = harness(None).await;
    query("INSERT INTO spend_meta (key, value) VALUES ('plan', ?)")
        .bind(r#"{"cycle_start_day":10,"allowance_target":0,"kept":5,"holding":0,"items":[{"date":"2026-12-20","title":"보험","amount":-10,"kind":"expense"}],"next_kept_note":null}"#)
        .execute(&h.pool)
        .await
        .unwrap();
    let (_, got) = h.admin_get("/spend/plan").await;
    assert!(got["data"]["plan"]["items"][0]["repeat"].is_null(), "예전 일정은 반복 없음");

    let mut plan = small_plan();
    plan["items"] = json!([
        { "date": "2026-12-31", "title": "월급", "amount": 10, "kind": "income", "repeat": "monthly" },
        { "date": "2026-12-20", "title": "한 번", "amount": -1, "kind": "expense" },
    ]);
    assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["items"][0]["repeat"], "monthly");
}

#[tokio::test]
async fn unknown_repeat_rules_are_rejected_without_saving() {
    let h = harness(None).await;
    for rule in ["weekly", "", "yearly"] {
        let mut plan = small_plan();
        plan["items"] = json!([{ "date": "2026-12-20", "title": "x", "amount": -1, "kind": "expense", "repeat": rule }]);
        assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::BAD_REQUEST, "{rule}");
    }
    let stored: i64 = query_scalar("SELECT COUNT(*) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn balance_at_round_trips_and_bad_values_are_rejected() {
    let h = harness(None).await;
    let mut plan = small_plan();
    plan["balance_at"] = json!("2026-12-07T20:45:00+09:00");
    assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["balance_at"], "2026-12-07T20:45:00+09:00");

    for bad in ["어제", "2026-12-07", "2026-12-07 20:45:00"] {
        let mut plan = small_plan();
        plan["balance_at"] = json!(bad);
        assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    // 예전 계획(필드 없음)은 balance_at 없이 읽힌다.
    let mut old = small_plan();
    old.as_object_mut().unwrap().remove("balance_at");
    assert_eq!(h.admin_put("/spend/plan", old).await.0, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert!(got["data"]["plan"]["balance_at"].is_null());
}

#[tokio::test]
async fn the_alert_carries_the_remaining_money_when_a_plan_exists() {
    let (base, sent) = fake_telegram(true).await;
    let h = harness(Some(Telegram::new("SECRET".into(), "42".into(), base))).await;
    let key = h.create_key("spend").await;

    // 계획이 없으면 남은 돈 줄이 없다.
    let (_, body) = h.spend(&key, json!({ "merchant": "GS25 강남점", "amount": 5000 })).await;
    assert!(!body["data"]["message"].as_str().unwrap().contains("남은 돈"));

    // 지금 시각으로 센 30만 원, 일정 없음. 기간은 오늘을 포함하는 넓은 범위.
    let now_kst = chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap());
    let mut plan = small_plan();
    plan["kept"] = json!(300_000);
    plan["period_start"] = json!((now_kst - chrono::Duration::days(2)).format("%Y-%m-%d").to_string());
    plan["period_end"] = json!((now_kst + chrono::Duration::days(20)).format("%Y-%m-%d").to_string());
    plan["balance_at"] = json!((now_kst - chrono::Duration::minutes(10)).to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::OK);

    let (_, body) = h.spend(&key, json!({ "merchant": "GS25 역삼", "amount": 7000 })).await;
    let message = body["data"]["message"].as_str().unwrap();
    assert!(
        message.contains("남은 돈 288,000원 · 안전하게 쓸 수 있는 돈 288,000원"),
        "센 시각(10분 전) 이후의 결제 5,000+7,000이 빠진다: {message}"
    );
    assert!(sent.lock().unwrap().last().unwrap()["text"].as_str().unwrap().contains("남은 돈 288,000원"), "텔레그램으로도 같은 문구가 나간다");
}

#[tokio::test]
async fn set_limit_is_a_fixed_amount_or_none_and_old_percent_budgets_are_cleared() {
    let h = harness(None).await;
    spend::set_limit(&h.pool, "카페", Some(50_000)).await.unwrap();
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), Some(50_000));
    spend::set_limit(&h.pool, "카페", Some(30_000)).await.unwrap();
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), Some(30_000));
    spend::set_limit(&h.pool, "카페", None).await.unwrap();
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), None);

    // 예전 DB에 남은 퍼센트 예산은 다시 시작할 때 한도 없음으로 되돌아간다.
    query("ALTER TABLE spend_limit ADD COLUMN limit_percent INTEGER").execute(&h.pool).await.unwrap();
    query("INSERT INTO spend_limit (category, monthly_limit, limit_percent) VALUES ('옛퍼센트', 0, 15)").execute(&h.pool).await.unwrap();
    crate::db::init_db(&h.pool).await.unwrap();
    assert_eq!(spend::month_limit(&h.pool, "옛퍼센트").await.unwrap(), None);
}

#[tokio::test]
async fn a_negative_amount_records_a_cancellation_that_reduces_totals() {
    let (base, sent) = fake_telegram(true).await;
    let h = harness(Some(Telegram::new("SECRET".into(), "42".into(), base))).await;
    let key = h.create_key("spend").await;

    let (_, body) = h.spend(&key, json!({ "merchant": "매머드익스프레스 구로", "amount": "3,000원" })).await;
    assert_eq!(body["data"]["month_total"], 3000);

    let (status, body) = h.spend(&key, json!({ "merchant": "매머드익스프레스 구로", "amount": "-3,000원" })).await;
    assert_eq!(status, StatusCode::OK);
    let data = &body["data"];
    assert_eq!(data["amount"], -3000);
    assert_eq!(data["category"], "카페", "취소도 같은 가맹점이라 같은 카테고리");
    assert_eq!(data["month_total"], 0, "취소가 이번 달 누적에서 빠진다");
    assert_eq!(data["level"], "normal");
    let message = data["message"].as_str().unwrap();
    assert!(message.starts_with("↩️ 취소 카페 -3,000원"), "{message}");
    assert!(sent.lock().unwrap().last().unwrap()["text"].as_str().unwrap().starts_with("↩️ 취소"));

    // 숫자 -500도 취소, 0과 부호만 있는 값은 거절하고 저장하지 않는다.
    assert_eq!(h.spend(&key, json!({ "merchant": "x", "amount": -500 })).await.1["data"]["amount"], -500);
    for bad in [json!("-"), json!(0), json!("-0원")] {
        assert_eq!(h.spend(&key, json!({ "merchant": "x", "amount": bad })).await.0, StatusCode::BAD_REQUEST);
    }
    let rows: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(rows, 3, "거절된 요청은 저장하지 않는다");
}

fn reminder_plan() -> Value {
    let mut plan = small_plan();
    plan["items"] = json!([
        { "date": "2026-12-10", "title": "기업은행 원리금(3400031)", "amount": 204400, "kind": "info", "repeat": "monthly", "remind_days": [3, 1], "bizday": "next" },
        { "date": "2026-12-01", "title": "광주은행 원리금", "amount": 428909, "kind": "info", "repeat": "monthly", "remind_days": [3, 1], "bizday": "next" },
    ]);
    plan
}

#[tokio::test]
async fn plan_items_keep_reminder_settings_and_bad_ones_are_rejected() {
    let h = harness(None).await;
    assert_eq!(h.admin_put("/spend/plan", reminder_plan()).await.0, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    let item = got["data"]["plan"]["items"].as_array().unwrap().iter().find(|i| i["title"] == "광주은행 원리금").unwrap().clone();
    assert_eq!(item["remind_days"], json!([3, 1]));
    assert_eq!(item["bizday"], "next");

    for (name, extra) in [
        ("0일", json!({ "remind_days": [0] })),
        ("31일", json!({ "remind_days": [31] })),
        ("4개", json!({ "remind_days": [1, 2, 3, 4] })),
        ("중복", json!({ "remind_days": [3, 3] })),
        ("이상한 보정", json!({ "bizday": "yesterday" })),
    ] {
        let mut plan = small_plan();
        let mut it = json!({ "date": "2026-12-10", "title": "x", "amount": 1, "kind": "info" });
        for (k, v) in extra.as_object().unwrap() {
            it[k] = v.clone();
        }
        plan["items"] = json!([it]);
        assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::BAD_REQUEST, "{name}");
    }
}

#[tokio::test]
async fn due_reminders_are_sent_once_and_retried_when_telegram_fails() {
    let h = harness(None).await;
    assert_eq!(h.admin_put("/spend/plan", reminder_plan()).await.0, StatusCode::OK);

    // 12/8 14:00 KST(= 05:00 UTC)에 처음 확인: 12/10 출금(남은 2일)의 3일 전 알림을 늦게나마 한 번, 광주(1/4)는 아직 이르다.
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-08T14:00:00+09:00").unwrap().with_timezone(&chrono::Utc);

    // 텔레그램이 죽어 있으면 보내지 못하고 기록도 남기지 않는다(다음에 다시 시도).
    let (down, _) = fake_telegram(false).await;
    let broken = Telegram::new("SECRET".into(), "42".into(), down);
    assert_eq!(spend::send_due_reminders(&h.pool, &broken, now).await.unwrap(), 0);
    let marks: i64 = query_scalar("SELECT COUNT(*) FROM spend_meta WHERE key LIKE 'reminder:%'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(marks, 0, "실패하면 보냈다고 기록하지 않는다");

    let (base, sent) = fake_telegram(true).await;
    let telegram = Telegram::new("SECRET".into(), "42".into(), base);
    assert_eq!(spend::send_due_reminders(&h.pool, &telegram, now).await.unwrap(), 1);
    {
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "여러 건이어도 메시지는 한 통");
        let text = sent[0]["text"].as_str().unwrap();
        assert!(text.contains("12/10(목) 기업은행 원리금(3400031) 204,400원 출금"), "{text}");
        assert!(!text.contains("광주은행"), "{text}");
    }
    // 같은 날 다시 확인해도 또 보내지 않는다.
    assert_eq!(spend::send_due_reminders(&h.pool, &telegram, now).await.unwrap(), 0);
    assert_eq!(sent.lock().unwrap().len(), 1);

    // 다음 날 아침엔 1일 전 알림이 간다("내일").
    let next = chrono::DateTime::parse_from_rfc3339("2026-12-09T09:00:00+09:00").unwrap().with_timezone(&chrono::Utc);
    assert_eq!(spend::send_due_reminders(&h.pool, &telegram, next).await.unwrap(), 1);
    assert!(sent.lock().unwrap().last().unwrap()["text"].as_str().unwrap().contains("12/10(목) 기업은행"));
    // 그 다음 날(출금 당일)에는 보낼 게 없다.
    let day = chrono::DateTime::parse_from_rfc3339("2026-12-10T09:00:00+09:00").unwrap().with_timezone(&chrono::Utc);
    assert_eq!(spend::send_due_reminders(&h.pool, &telegram, day).await.unwrap(), 0);
}

impl Harness {
    async fn named_key(&self, name: &str, role: &str) -> String {
        let response = self
            .cli
            .post("/admin/api-keys")
            .header("Authorization", jwt("admin", "admin"))
            .body_json(&json!({ "name": name, "role": role }))
            .send()
            .await;
        let body: Value = response.json().await.value().deserialize();
        body["data"]["key"].as_str().unwrap().to_string()
    }

    async fn call(&self, method: &str, path: &str, key: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = match method {
            "post" => self.cli.post(path),
            _ => self.cli.get(path),
        }
        .header("Authorization", format!("Bearer {key}"));
        let response = match body {
            Some(b) => req.body_json(&b).send().await,
            None => req.send().await,
        };
        let status = response.0.status();
        let text = response.0.into_body().into_string().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn checklist_is_confirmed_only_when_every_approver_approves() {
    let h = harness(None).await;
    let a = h.named_key("key-a", "dashboard").await;
    let b = h.named_key("key-b", "dashboard").await;
    let outsider = h.named_key("key-c", "dashboard").await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
            { "date": "2026-12-10", "title": "원리금 가", "amount": 1000, "kind": "info", "repeat": "monthly", "checklist": true, "pay_to": "은행 1" },
            { "date": "2026-12-10", "title": "체크 안 함", "amount": 5, "kind": "info" }
        ] }),
    )
    .await;
    let list = "/spend/checklist?from=2026-12-01&to=2026-12-31";

    query("INSERT INTO spend_meta (key, value) VALUES ('checklist_mode', 'dual')").execute(&h.pool).await.unwrap();
    // 승인자가 정해지기 전에는 아무도 확정할 수 없다.
    let (status, _) = h.call("post", "/spend/checklist/approve", &a, Some(json!({ "key": "원리금 가|2026-12-10" }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    query("INSERT INTO spend_meta (key, value) VALUES ('approvers', ?)")
        .bind(r#"[{"key":"key-a","label":"가"},{"key":"key-b","label":"나"}]"#)
        .execute(&h.pool)
        .await
        .unwrap();

    let (_, got) = h.call("get", list, &a, None).await;
    let items = got["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "체크리스트로 지정한 일정만");
    assert_eq!(items[0]["pay_to"], "은행 1");
    assert_eq!((got["data"]["can_approve"].as_bool(), got["data"]["me"].as_str()), (Some(true), Some("가")));
    assert_eq!(items[0]["confirmed"], false);

    // 승인자가 아닌 키는 목록은 보지만 승인은 못 한다.
    let (status, _) = h.call("post", "/spend/checklist/approve", &outsider, Some(json!({ "key": "원리금 가|2026-12-10" }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 없는 회차는 거절
    let (status, _) = h.call("post", "/spend/checklist/approve", &a, Some(json!({ "key": "없음|2026-12-10" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = h.call("post", "/spend/checklist/approve", &a, Some(json!({ "key": "원리금 가|2026-12-10" }))).await;
    assert_eq!(status, StatusCode::OK);
    let (_, got) = h.call("get", list, &b, None).await;
    assert_eq!((got["data"]["items"][0]["confirmed"].as_bool(), got["data"]["items"][0]["approved_by_me"].as_bool()), (Some(false), Some(false)));

    h.call("post", "/spend/checklist/approve", &b, Some(json!({ "key": "원리금 가|2026-12-10" }))).await;
    let (_, got) = h.call("get", list, &b, None).await;
    assert_eq!(got["data"]["items"][0]["confirmed"], true);

    // 승인을 거두면 다시 미확정
    h.call("post", "/spend/checklist/unapprove", &a, Some(json!({ "key": "원리금 가|2026-12-10" }))).await;
    let (_, got) = h.call("get", list, &a, None).await;
    assert_eq!((got["data"]["items"][0]["confirmed"].as_bool(), got["data"]["items"][0]["approved_by_me"].as_bool()), (Some(false), Some(false)));
}

#[tokio::test]
async fn target_turns_off_after_the_period_end_in_korean_time() {
    let h = harness(None).await;
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
    // 실제 시계로 읽는 조회: 종료일이 한참 지난 계획은 읽을 때 꺼진다.
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 400000, "kept": 1000, "holding": 0, "items": [], "period_start": "2020-01-10", "period_end": "2020-02-09" }),
    )
    .await;
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["allowance_target"], 0);
    // 다시 켠 뒤 시계를 맞춰 확인
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 400000, "kept": 1000, "holding": 0, "items": [], "period_start": "2026-11-10", "period_end": "2026-12-09" }),
    )
    .await;
    assert!(!spend::expire_target(&h.pool, at("2026-12-09T23:59:00+09:00")).await.unwrap());
    assert!(spend::expire_target(&h.pool, at("2026-12-10T00:00:00+09:00")).await.unwrap());
    let json = spend::plan_json(&h.pool).await.unwrap().unwrap();
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!((v["allowance_target"].as_i64(), v["kept"].as_i64()), (Some(0), Some(1000)), "목표만 끄고 나머지는 그대로");
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_audit WHERE action = '목표 잔액 끔'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 2, "실제 시계 조회에서 한 번, 시계를 맞춘 확인에서 한 번");
    // 이미 꺼져 있으면 아무것도 하지 않는다
    assert!(!spend::expire_target(&h.pool, at("2026-12-11T00:00:00+09:00")).await.unwrap());
}

#[tokio::test]
async fn plan_item_layer_is_kept_and_validated() {
    let h = harness(None).await;
    let plan = |layer: &str| json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
        { "date": "2026-12-13", "title": "통신", "amount": 1000, "kind": "info", "repeat": "monthly", "layer": layer } ] });
    let (status, _) = h.admin_put("/spend/plan", plan("fixed")).await;
    assert_eq!(status, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["items"][0]["layer"], "fixed");
    let (status, _) = h.admin_put("/spend/plan", plan("nope")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn partner_key_gets_only_the_permissions_the_admin_granted() {
    let h = harness(None).await;
    let partner = h.named_key("p", "partner").await;
    let family = h.named_key("f", "dashboard").await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 500, "kept": 1000, "holding": 7, "balance_at": "2026-12-08T07:00:00+09:00",
                "items": [{ "date": "2026-12-13", "title": "통신", "amount": 100, "kind": "info", "pay_to": "은행 1" }] }),
    )
    .await;
    insert_at(&h, "2026-12-03 01:00:00", "비밀 가맹점", 4000, "카페").await;
    let day = "/spend?from=2026-12-01&to=2026-12-31";
    let granted = |got: &Value| -> Vec<String> {
        got["data"]["permissions"].as_array().unwrap().iter().filter(|s| s["granted"] == true).map(|s| s["id"].as_str().unwrap().to_string()).collect()
    };

    // 기본: 체크리스트 보기·승인만. 나머지 데이터 API는 403.
    let (status, got) = h.call("get", "/spend/permissions", &partner, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(granted(&got), vec!["checklist:read", "checklist:approve"]);
    for path in [day, "/spend/plan", "/spend/summary", "/spend/limits", "/spend/audit"] {
        let (status, _) = h.call("get", path, &partner, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (status, _) = h.call("get", "/spend/checklist?from=2026-12-01&to=2026-12-31", &partner, None).await;
    assert_eq!(status, StatusCode::OK);

    // 캘린더만 켜면 결제·계획이 열리지만 **가맹점·카드·입금 계좌·잔액은 가려진다**.
    spend::set_partner_permission(&h.pool, "calendar:spend", true).await.unwrap();
    let (status, got) = h.call("get", day, &partner, None).await;
    assert_eq!(status, StatusCode::OK);
    let first = &got["data"]["spends"][0];
    assert_eq!((first["amount"].as_i64(), first["merchant"].as_str(), first["card"].as_str(), first["category"].as_str(), first["spend_id"].as_i64()), (Some(4000), Some(""), Some(""), Some(""), Some(0)), "캘린더만 있으면 날짜별 합계 한 줄");
    let (status, got) = h.call("get", "/spend/plan", &partner, None).await;
    assert_eq!(status, StatusCode::OK);
    let plan = &got["data"]["plan"];
    assert_eq!((plan["kept"].as_i64(), plan["holding"].as_i64(), plan["allowance_target"].as_i64()), (Some(0), Some(0), Some(0)));
    assert!(plan["balance_at"].is_null() && plan["items"][0]["pay_to"].is_null());
    assert_eq!(plan["items"].as_array().unwrap().len(), 0, "원리금(알림) 층 권한이 없으면 그 일정은 빠진다");
    for path in ["/spend/audit", "/spend/summary"] {
        let (status, _) = h.call("get", path, &partner, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }

    // 분석을 켜면 건별(카테고리 포함)이 보이되 가맹점은 여전히 가려진다.
    spend::set_partner_permission(&h.pool, "analysis:read", true).await.unwrap();
    let (_, got) = h.call("get", day, &partner, None).await;
    assert_eq!((got["data"]["spends"][0]["category"].as_str(), got["data"]["spends"][0]["merchant"].as_str()), (Some("카페"), Some("")));
    // 요약 카드·결제 내역을 켜면 각각 잔액·가맹점이 보인다.
    spend::set_partner_permission(&h.pool, "kpi:read", true).await.unwrap();
    spend::set_partner_permission(&h.pool, "payments:read", true).await.unwrap();
    let (_, got) = h.call("get", day, &partner, None).await;
    assert_eq!(got["data"]["spends"][0]["merchant"], "비밀 가맹점");
    let (_, got) = h.call("get", "/spend/plan", &partner, None).await;
    assert_eq!(got["data"]["plan"]["kept"], 1000);

    // 계획 저장은 plan:write가 있어야 한다(기본 없음).
    let body = json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 1, "holding": 0, "items": [] });
    let put = h.cli.put("/spend/plan").header("Authorization", format!("Bearer {partner}")).body_json(&body).send().await;
    assert_eq!(put.0.status(), StatusCode::FORBIDDEN);
    spend::set_partner_permission(&h.pool, "plan:write", true).await.unwrap();
    let put = h.cli.put("/spend/plan").header("Authorization", format!("Bearer {partner}")).body_json(&body).send().await;
    assert_eq!(put.0.status(), StatusCode::OK);

    // 출납 승인은 checklist:approve가 있어야 한다(승인자 등록과는 별개).
    spend::set_partner_permission(&h.pool, "checklist:approve", false).await.unwrap();
    let (status, _) = h.call("post", "/spend/checklist/approve", &partner, Some(json!({ "key": "x|2026-12-10" }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 옛 화면용 섹션 목록은 권한에서 계산되고, dashboard 키는 항상 전부.
    let (status, got) = h.call("get", "/spend/sections", &family, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(got["data"]["sections"].as_array().unwrap().iter().all(|s| s["visible"] == true) && got["data"]["can_edit_plan"] == true);
    let (_, got) = h.call("get", "/spend/sections", &partner, None).await;
    let vis: Vec<&str> = got["data"]["sections"].as_array().unwrap().iter().filter(|s| s["visible"] == true).map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(vis, vec!["kpi", "calendar", "analysis", "payments", "checklist"]);
}

#[tokio::test]
async fn legacy_partner_sections_are_read_as_permissions() {
    let h = harness(None).await;
    query("INSERT INTO spend_meta (key, value) VALUES ('partner_sections', ?)")
        .bind(r#"{"calendar":true,"checklist":true,"kpi":false}"#)
        .execute(&h.pool)
        .await
        .unwrap();
    let got: Vec<&str> = spend::partner_permissions(&h.pool).await.unwrap().into_iter().filter(|(_, _, v)| *v).map(|(i, _, _)| i).collect();
    assert_eq!(got, vec!["calendar:spend", "calendar:income", "calendar:loan", "calendar:fixed", "calendar:card", "checklist:read", "checklist:approve"]);
}

#[tokio::test]
async fn partner_with_only_the_loan_layer_sees_only_loan_items_and_no_spending() {
    let h = harness(None).await;
    let partner = h.named_key("p", "partner").await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 1000, "holding": 0, "items": [
            { "date": "2026-12-01", "title": "원리금 가", "amount": 300, "kind": "info", "repeat": "monthly", "pay_to": "은행 1" },
            { "date": "2026-12-05", "title": "월급", "amount": 9000, "kind": "income", "repeat": "monthly" },
            { "date": "2026-12-15", "title": "A카드 대금", "amount": -500, "kind": "expense" },
            { "date": "2026-12-20", "title": "통신", "amount": 100, "kind": "info", "layer": "fixed" } ] }),
    )
    .await;
    insert_at(&h, "2026-12-03 01:00:00", "비밀 가맹점", 4000, "카페").await;
    spend::set_partner_permission(&h.pool, "calendar:loan", true).await.unwrap();

    // 지출은 아예 못 받는다.
    let (status, _) = h.call("get", "/spend?from=2026-12-01&to=2026-12-31", &partner, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 계획은 원리금 층 일정만(layer로 고정비용이라 지정한 알림 일정은 빠진다), 계좌·잔액 없음.
    let (status, got) = h.call("get", "/spend/plan", &partner, None).await;
    assert_eq!(status, StatusCode::OK);
    let items = got["data"]["plan"]["items"].as_array().unwrap();
    assert_eq!(items.iter().map(|i| i["title"].as_str().unwrap()).collect::<Vec<_>>(), vec!["원리금 가"]);
    assert!(items[0]["pay_to"].is_null());
    assert_eq!(got["data"]["plan"]["kept"], 0);
    // 옛 섹션 목록에서 캘린더는 보이고 그 밖은 체크리스트뿐
    let (_, got) = h.call("get", "/spend/sections", &partner, None).await;
    let vis: Vec<&str> = got["data"]["sections"].as_array().unwrap().iter().filter(|s| s["visible"] == true).map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(vis, vec!["calendar", "checklist"]);
}

#[tokio::test]
async fn recommendation_combines_live_spends_and_baseline_and_rounds_up() {
    let h = harness(None).await;
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T12:00:00+09:00").unwrap().with_timezone(&chrono::Utc);
    // 기준 데이터: 9/1~11/24(85일)에 커피 85,000(하루 1,000), 편의점 170,000
    for (c, a) in [("카페", 85_000), ("편의점", 170_000)] {
        query("INSERT INTO spend_baseline (period_start, period_end, category, amount) VALUES ('2026-09-01', '2026-11-24', ?, ?)").bind(c).bind(a).execute(&h.pool).await.unwrap();
    }
    // 결제 기록은 11/25부터: 커피 15일 동안 15,000
    insert_at(&h, "2026-11-25 01:00:00", "카페", 15_000, "카페").await;
    let set = crate::spend_reports::recommend(&h.pool, now).await.unwrap();
    // 기준 기간은 9/11~12/9(90일). 기준 데이터는 9/11~11/24(75일)만 겹치고 결제 기록은 11/25~12/9(15일): 90일 모두 덮인다.
    assert_eq!(set.covered_days, 90);
    let coffee = set.items.iter().find(|r| r.category == "카페").unwrap();
    // 커피: 기준 85,000 × 75/85 = 75,000 + 15,000 = 90,000 / 90일 × 30 = 30,000/월 → ×1.1 = 33,000 → 35,000
    assert_eq!((coffee.average_monthly, coffee.suggested), (30_000, 35_000));
    let conv = set.items.iter().find(|r| r.category == "편의점").unwrap();
    // 편의점: 170,000 × 75/85 = 150,000 / 90 × 30 = 50,000 → ×1.1 = 55,000
    assert_eq!((conv.average_monthly, conv.suggested), (50_000, 55_000));
    assert!(set.items[0].average_monthly >= set.items[1].average_monthly, "평균이 큰 순서");
}

#[tokio::test]
async fn reports_are_saved_by_the_mcp_style_helper_and_visible_only_with_permission() {
    let h = harness(None).await;
    let partner = h.named_key("p", "partner").await;
    let (id, replaced) = crate::spend_reports::save_report(&h.pool, "2026-11-10", "2026-12-09", "11/10~12/9 소비 평가", "# 총평\n좋았다").await.unwrap();
    assert!(!replaced);
    let (id2, replaced) = crate::spend_reports::save_report(&h.pool, "2026-11-10", "2026-12-09", "수정본", "# 총평\n고쳤다").await.unwrap();
    assert_eq!((id2, replaced), (id, true), "같은 주기는 덮어쓴다");

    // 관리자는 보고, 파트너는 기본 403
    let (status, got) = h.admin_get("/spend/reports").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["data"]["reports"].as_array().unwrap().len(), 1);
    assert_eq!(got["data"]["reports"][0]["title"], "수정본");
    assert!(got["data"]["reports"][0].get("body").is_none(), "목록에는 본문이 없다");
    let (status, _) = h.call("get", &format!("/spend/reports/{id}"), &partner, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    spend::set_partner_permission(&h.pool, "reports:read", true).await.unwrap();
    let (status, got) = h.call("get", &format!("/spend/reports/{id}"), &partner, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["data"]["body"], "# 총평\n고쳤다");
    let (status, _) = h.admin_get("/spend/reports/9999").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn notices_show_the_report_on_the_cycle_start_day_and_the_budget_on_the_first() {
    let h = harness(None).await;
    h.admin_put("/spend/plan", json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [] })).await;
    crate::spend_reports::save_report(&h.pool, "2026-11-10", "2026-12-09", "보고서", "본문").await.unwrap();
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);

    let n = crate::spend_reports::notices(&h.pool, at("2026-12-10T09:30:00+09:00")).await.unwrap();
    assert_eq!(n.report.as_ref().map(|r| r.1.as_str()), Some("보고서"));
    assert!(!n.budget);
    // 주기 첫날이 아니면 없다. 같은 날 보고서가 아직 없으면 None.
    assert!(crate::spend_reports::notices(&h.pool, at("2026-12-11T09:30:00+09:00")).await.unwrap().report.is_none());
    assert!(crate::spend_reports::notices(&h.pool, at("2027-01-10T09:30:00+09:00")).await.unwrap().report.is_none());
    // 매월 1일이면 예산 안내
    assert!(crate::spend_reports::notices(&h.pool, at("2027-01-01T09:00:00+09:00")).await.unwrap().budget);
}

#[tokio::test]
async fn budgets_are_saved_in_bulk_only_with_budgets_write() {
    let h = harness(None).await;
    let partner = h.named_key("p", "partner").await;
    let body = json!({ "limits": [{ "category": "카페", "monthly_limit": 35000 }, { "category": "택시", "monthly_limit": null }] });
    let put = |key: String, b: Value| {
        let cli = &h.cli;
        async move { cli.put("/spend/limits").header("Authorization", format!("Bearer {key}")).body_json(&b).send().await.0.status() }
    };
    assert_eq!(put(partner.clone(), body.clone()).await, StatusCode::FORBIDDEN);
    spend::set_partner_permission(&h.pool, "budgets:write", true).await.unwrap();
    assert_eq!(put(partner.clone(), body.clone()).await, StatusCode::OK);
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), Some(35_000));
    assert_eq!(spend::month_limit(&h.pool, "택시").await.unwrap(), None, "금액을 비우면 한도를 없앤다");
    // 범위를 벗어난 값은 거절하고 아무것도 바꾸지 않는다.
    let bad = json!({ "limits": [{ "category": "카페", "monthly_limit": 1 }, { "category": "쇼핑", "monthly_limit": 0 }] });
    assert_eq!(put(partner.clone(), bad).await, StatusCode::BAD_REQUEST);
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), Some(35_000));
}

#[tokio::test]
async fn coffee_category_is_renamed_to_cafe_everywhere_and_v3_rules_are_seeded() {
    let h = harness(None).await;
    // 예전 DB 흉내: 커피 카테고리로 쌓인 결제·규칙·기준 데이터·한도, v2까지만 시드된 상태.
    query("DELETE FROM spend_meta").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_rule WHERE keyword IN ('코리아세븐', '우드스톤', '에프엠제이')").execute(&h.pool).await.unwrap();
    query("UPDATE spend_rule SET category = '커피' WHERE category = '카페'").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_limit WHERE category = '카페'").execute(&h.pool).await.unwrap();
    query("INSERT INTO spend_limit (category, monthly_limit) VALUES ('커피', 61000)").execute(&h.pool).await.unwrap();
    insert_at(&h, "2026-12-03 01:00:00", "옛 카페", 4000, "커피").await;
    query("INSERT INTO spend_baseline (period_start, period_end, category, amount) VALUES ('2026-09-01', '2026-09-30', '커피', 9000)").execute(&h.pool).await.unwrap();
    query("INSERT INTO spend_meta (key, value) VALUES ('seed_version', '2')").execute(&h.pool).await.unwrap();

    crate::db::init_db(&h.pool).await.unwrap();
    crate::db::init_db(&h.pool).await.unwrap(); // 여러 번 실행해도 같다

    let n = |sql: &str| {
        let pool = h.pool.clone();
        let sql = sql.to_string();
        async move { query_scalar::<_, i64>(&sql).fetch_one(&pool).await.unwrap() }
    };
    for table in ["spend_log", "spend_rule", "spend_baseline", "spend_limit"] {
        assert_eq!(n(&format!("SELECT COUNT(*) FROM {table} WHERE category = '커피'")).await, 0, "{table}에 커피가 남지 않는다");
    }
    assert_eq!(spend::month_limit(&h.pool, "카페").await.unwrap(), Some(61_000), "한도는 이름만 바뀐다");
    assert_eq!(n("SELECT COUNT(*) FROM spend_log WHERE category = '카페' AND merchant = '옛 카페'").await, 1);
    // v3 규칙: 상가정보로 확인한 가맹점
    let rules = spend::load_rules(&h.pool).await.unwrap();
    assert_eq!(spend::classify("코리아세븐구로공단점", &rules), "편의점");
    assert_eq!(spend::classify("우드스톤", &rules), "카페");
    assert_eq!(spend::classify("나이스-에프엠제이인터내셔날", &rules), "쇼핑");
    assert_eq!(spend::classify("코레일유통자판기", &rules), "미분류", "자판기는 기타로 둔다");
}

#[tokio::test]
async fn reserve_covers_category_overruns_and_unsorted_spend() {
    let h = harness(None).await;
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T12:00:00+09:00").unwrap().with_timezone(&chrono::Utc);
    insert_at(&h, "2026-12-03 01:00:00", "GS25", 130_000, "편의점").await; // 한도 10만 → 3만 초과
    insert_at(&h, "2026-12-04 01:00:00", "카페", 20_000, "카페").await; // 한도 안
    insert_at(&h, "2026-12-05 01:00:00", "문구점", 5_000, "미분류").await;
    let r = spend::reserve_status(&h.pool, now).await.unwrap().unwrap();
    assert_eq!((r.limit, r.used, r.remaining), (100_000, 35_000, 65_000));
    assert_eq!(r.uses, vec![("편의점".to_string(), 30_000), ("미분류".to_string(), 5_000)]);

    let (status, got) = h.admin_get("/spend/reserve").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["data"]["set"], true);
    assert_eq!(got["data"]["limit"], 100_000);

    // 예비비 한도가 없으면 set=false
    query("DELETE FROM spend_limit WHERE category = '예비비'").execute(&h.pool).await.unwrap();
    assert!(spend::reserve_status(&h.pool, now).await.unwrap().is_none());
    let (_, got) = h.admin_get("/spend/reserve").await;
    assert_eq!(got["data"]["set"], false);
}

#[tokio::test]
async fn reserve_is_visible_only_with_budget_permission() {
    let h = harness(None).await;
    let partner = h.named_key("p", "partner").await;
    let (status, _) = h.call("get", "/spend/reserve", &partner, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn alerts_do_not_carry_a_reserve_line() {
    let h = harness(None).await;
    let key = h.create_key("spend").await;
    let (_, body) = h.spend(&key, json!({ "merchant": "알수없는상점", "amount": 12_000 })).await;
    assert!(!body["data"]["message"].as_str().unwrap().contains("예비비"));
}

#[tokio::test]
async fn recommendation_excludes_unsorted_and_reserve_and_suggests_ten_percent_reserve() {
    let h = harness(None).await;
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T12:00:00+09:00").unwrap().with_timezone(&chrono::Utc);
    for (c, a) in [("카페", 85_000), ("편의점", 170_000), ("미분류", 30_000)] {
        query("INSERT INTO spend_baseline (period_start, period_end, category, amount) VALUES ('2026-09-01', '2026-11-24', ?, ?)").bind(c).bind(a).execute(&h.pool).await.unwrap();
    }
    let set = crate::spend_reports::recommend(&h.pool, now).await.unwrap();
    assert!(set.items.iter().all(|r| r.category != "미분류" && r.category != "예비비"));
    let sum: i64 = set.items.iter().map(|r| r.suggested).sum();
    assert_eq!(set.reserve_suggested, (sum / 10 + 4_999) / 5_000 * 5_000);
    assert_eq!(set.reserve_current, Some(100_000));
    let (_, got) = h.admin_get("/spend/budget-recommendation").await;
    assert_eq!(got["data"]["reserve_current"], 100_000);
}

#[tokio::test]
async fn old_etc_category_becomes_unsorted_and_its_limit_becomes_the_reserve() {
    let h = harness(None).await;
    query("DELETE FROM spend_limit WHERE category = '예비비'").execute(&h.pool).await.unwrap();
    query("INSERT INTO spend_limit (category, monthly_limit) VALUES ('기타', 70000)").execute(&h.pool).await.unwrap();
    insert_at(&h, "2026-12-03 01:00:00", "문구점", 2_500, "기타").await;
    query("INSERT INTO spend_rule (keyword, category) VALUES ('자판기X', '기타')").execute(&h.pool).await.unwrap();
    init_db(&h.pool).await.unwrap();
    init_db(&h.pool).await.unwrap(); // 여러 번 실행해도 같다
    let cat: String = query_scalar("SELECT category FROM spend_log WHERE merchant = '문구점'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(cat, "미분류");
    let rule: String = query_scalar("SELECT category FROM spend_rule WHERE keyword = '자판기X'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(rule, "미분류");
    assert_eq!(spend::month_limit(&h.pool, "예비비").await.unwrap(), Some(70_000));
    assert_eq!(spend::month_limit(&h.pool, "기타").await.unwrap(), None);
}

#[tokio::test]
async fn checklist_defaults_to_a_single_shared_checkbox() {
    let h = harness(None).await;
    let a = h.named_key("key-a", "dashboard").await;
    let b = h.named_key("key-b", "dashboard").await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
            { "date": "2026-12-10", "title": "원리금 가", "amount": 1000, "kind": "info", "repeat": "monthly", "checklist": true }
        ] }),
    )
    .await;
    let list = "/spend/checklist?from=2026-12-01&to=2026-12-31";
    let key = json!({ "key": "원리금 가|2026-12-10" });

    // 승인자 등록 없이도 체크할 수 있고, 한 번 체크하면 바로 확정이다.
    let (_, got) = h.call("get", list, &a, None).await;
    assert_eq!((got["data"]["simple"].as_bool(), got["data"]["can_approve"].as_bool()), (Some(true), Some(true)));
    assert_eq!(got["data"]["items"][0]["confirmed"], false);
    let (status, _) = h.call("post", "/spend/checklist/approve", &a, Some(key.clone())).await;
    assert_eq!(status, StatusCode::OK);
    // 다른 키로 봐도 같은 체크이고, 어느 쪽에서든 해제할 수 있다.
    let (_, got) = h.call("get", list, &b, None).await;
    assert_eq!((got["data"]["items"][0]["confirmed"].as_bool(), got["data"]["items"][0]["approved_by_me"].as_bool()), (Some(true), Some(true)));
    assert_eq!(got["data"]["items"][0]["approvals"].as_array().unwrap().len(), 0);
    h.call("post", "/spend/checklist/unapprove", &b, Some(key)).await;
    let (_, got) = h.call("get", list, &a, None).await;
    assert_eq!(got["data"]["items"][0]["confirmed"], false);
}

fn at(s: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc)
}

async fn notice_harness() -> Harness {
    let h = harness(None).await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
            { "date": "2026-12-01", "title": "가은행 원리금 ①", "amount": 60000, "kind": "info", "repeat": "monthly", "checklist": true, "pay_to": "신한은행 000" },
            { "date": "2026-12-01", "title": "가은행 원리금 ②", "amount": 10000, "kind": "info", "repeat": "monthly", "checklist": true, "pay_to": "신한은행 000" },
            { "date": "2026-12-10", "title": "나은행 원리금(1122222)", "amount": 100400, "kind": "info", "repeat": "monthly", "checklist": true, "pay_to": "나은행 111" },
            { "date": "2026-12-14", "title": "다 이자", "amount": 23000, "kind": "info", "repeat": "monthly", "checklist": true, "pay_to": "신한은행 000" }
        ] }),
    )
    .await;
    h
}

const N_GWANGJU: &str = "[가은행]\n고객님 안녕하십니까.\n테스트론(1234)의 원리금 출금일은 2026년 12월 01일입니다.\n▶ 원금 : ￦50,000\n▶ 이자 : ￦11,000\n▶ 합계 : ￦61,000\n";

#[tokio::test]
async fn loan_notice_replaces_the_planned_amount_with_the_notice_amount() {
    let h = notice_harness().await;
    // 광주은행 형식은 "광주은행" 글자가 필요해 같은 이름으로 만든다.
    let text = N_GWANGJU.replace("[가은행]", "[광주은행]");
    // 계획 항목 이름에 "광주"가 있어야 은행 후보가 되므로 계획의 이름을 맞춘다.
    query("UPDATE spend_meta SET value = replace(value, '가은행', '광주은행') WHERE key = 'plan'").execute(&h.pool).await.unwrap();
    let out = crate::spend_notices::apply(&h.pool, None, &text, at("2026-11-29T09:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(out.kind, "loan_due");
    // 금액 61,000은 계획의 어느 항목과도 같지 않아 처음엔 못 찾는다 → 안내 금액과 같은 항목을 계획에 두고 다시.
    assert!(out.matched.is_empty());
    query("UPDATE spend_meta SET value = replace(value, '\"amount\":60000', '\"amount\":61000') WHERE key = 'plan'").execute(&h.pool).await.unwrap();
    let out = crate::spend_notices::apply(&h.pool, None, &text, at("2026-11-29T09:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(out.matched, vec!["광주은행 원리금 ①".to_string()]);
    // 다음 달 안내는 금액이 달라도 끝자리로 같은 대출을 찾는다.
    let (_, got) = h.admin_get("/spend/checklist?from=2026-12-01&to=2026-12-31").await;
    let items = got["data"]["items"].as_array().unwrap();
    let a = items.iter().find(|i| i["title"] == "광주은행 원리금 ①").unwrap();
    assert_eq!(a["amount"], 61_000);
}

#[tokio::test]
async fn ibk_notice_matches_by_the_loan_number_and_overrides_the_amount() {
    let h = notice_harness().await;
    let text = "[IBK기업은행_대출이자안내]\n○ 대출계좌: 000-***000-11-22222\n○ 이자납부일: 2026 .12.10\n○ 금액: 100,109원(원금: 100,000원 이자: 109원)\n";
    query("UPDATE spend_meta SET value = replace(value, '나은행', '기업은행') WHERE key = 'plan'").execute(&h.pool).await.unwrap();
    let out = crate::spend_notices::apply(&h.pool, None, text, at("2026-12-08T09:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(out.matched, vec!["기업은행 원리금(1122222)".to_string()]);
    let (_, got) = h.admin_get("/spend/checklist?from=2026-12-01&to=2026-12-31").await;
    let i = got["data"]["items"].as_array().unwrap().iter().find(|i| i["title"].as_str().unwrap().starts_with("기업은행")).unwrap().clone();
    assert_eq!(i["amount"], 100_109);
}

#[tokio::test]
async fn shinhan_withdrawal_checks_exactly_the_matching_items_and_nothing_else() {
    let h = notice_harness().await;
    let w = |amount: &str| format!("출금\n{amount}원 가은행대출관 CMS지급\n12.01 09:30 잔액  5,000원");
    // 합이 맞는 조합이 없으면 아무것도 하지 않는다.
    let out = crate::spend_notices::apply(&h.pool, None, &w("12,345"), at("2026-12-01T10:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!((out.kind, out.matched.len()), ("withdrawal_unmatched", 0));
    // 12/1 두 항목(60,000 + 10,000)의 합과 같으면 둘 다 체크한다. 12/14 항목은 건드리지 않는다.
    let out = crate::spend_notices::apply(&h.pool, None, &w("70,000"), at("2026-12-01T10:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(out.kind, "withdrawal_checked");
    let (_, got) = h.admin_get("/spend/checklist?from=2026-12-01&to=2026-12-31").await;
    let items = got["data"]["items"].as_array().unwrap();
    let confirmed: Vec<&str> = items.iter().filter(|i| i["confirmed"] == true).map(|i| i["title"].as_str().unwrap()).collect();
    assert_eq!(confirmed, vec!["가은행 원리금 ①", "가은행 원리금 ②"]);
    // 같은 알림이 또 와도 이미 체크된 항목은 후보가 아니라서 더 하지 않는다.
    let again = crate::spend_notices::apply(&h.pool, None, &w("70,000"), at("2026-12-01T10:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(again.kind, "withdrawal_unmatched");
    // 다른 은행(입금 계좌가 신한이 아닌) 항목은 금액이 같아도 후보가 아니다.
    let none = crate::spend_notices::apply(&h.pool, None, &w("100,400"), at("2026-12-10T10:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!(none.kind, "withdrawal_unmatched");
}

#[tokio::test]
async fn notice_endpoint_is_for_spend_keys_and_rejects_unknown_text() {
    let h = notice_harness().await;
    let spend_key = h.create_key("spend").await;
    let dash = h.named_key("d", "dashboard").await;
    let (status, _) = h.call("post", "/spend/notice", &dash, Some(json!({ "text": "x" }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.call("post", "/spend/notice", &spend_key, Some(json!({ "text": "그냥 문자" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn shinhan_withdrawal_matches_a_single_item_even_when_the_bank_debits_a_couple_of_days_early() {
    let h = notice_harness().await;
    // "다 이자"는 12/14(월)로 계획돼 있고 은행이 12/11(금)에 먼저 뺐다.
    let text = "출금\n23,000원 대출이자\n12.11 06:02 잔액  5,000원";
    let out = crate::spend_notices::apply(&h.pool, None, text, at("2026-12-11T07:00:00+09:00")).await.unwrap().unwrap();
    assert_eq!((out.kind, out.matched), ("withdrawal_checked", vec!["다 이자".to_string()]));
}

#[tokio::test]
async fn shinhan_withdrawal_with_the_right_amount_but_the_wrong_destination_is_not_checked() {
    let h = notice_harness().await;
    // 금액은 "다 이자"(23,000원)와 같지만 받는 곳이 본인 이체·가맹점이면 체크하지 않는다.
    for desc in ["홍길동 입출금(0000)", "스타벅스", ""] {
        let text = format!("출금\n23,000원 {desc}\n12.14 06:02 잔액  5,000원");
        let out = crate::spend_notices::apply(&h.pool, None, &text, at("2026-12-14T07:00:00+09:00")).await.unwrap().unwrap();
        assert_eq!(out.kind, "withdrawal_unmatched", "desc={desc:?}");
    }
    let (_, got) = h.admin_get("/spend/checklist?from=2026-12-01&to=2026-12-31").await;
    assert!(got["data"]["items"].as_array().unwrap().iter().all(|i| i["confirmed"] == false));
}

#[tokio::test]
async fn notice_endpoint_joins_a_separate_title_with_the_body() {
    let h = notice_harness().await;
    let key = h.create_key("spend").await;
    // 본문만 보내면 "출금" 줄이 없어 읽을 수 없지만, 제목을 따로 보내면 읽는다(맞는 항목이 없어도 400이 아니다).
    let body_only = json!({ "text": "23,000원 대출이자\n12.14 06:02 잔액  5,000원" });
    let (status, _) = h.call("post", "/spend/notice", &key, Some(body_only.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, got) = h.call("post", "/spend/notice", &key, Some(json!({ "title": "출금", "text": "23,000원 대출이자\n12.14 06:02 잔액  5,000원" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(got["data"]["kind"].as_str().unwrap().starts_with("withdrawal"));
}

#[tokio::test]
async fn period_rolls_to_the_current_cycle_when_it_has_ended_and_the_balance_time_is_known() {
    let h = harness(None).await;
    let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc);
    let set = |extra: Value| {
        let mut p = json!({ "cycle_start_day": 10, "allowance_target": 400000, "kept": 500000, "holding": 0, "items": [], "period_start": "2026-11-10", "period_end": "2026-12-09" });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    // 기준 시각이 있으면 종료일 다음 날 새 주기로 넘어가고 목표는 꺼진다. 잔액 등 나머지는 그대로.
    h.admin_put("/spend/plan", set(json!({ "balance_at": "2026-12-09T08:00:00+09:00" }))).await;
    assert!(!spend::expire_target(&h.pool, at("2026-12-09T23:59:00+09:00")).await.unwrap(), "종료일 당일까지는 그대로");
    assert!(spend::expire_target(&h.pool, at("2026-12-10T00:00:00+09:00")).await.unwrap());
    let v: Value = serde_json::from_str(&spend::plan_json(&h.pool).await.unwrap().unwrap()).unwrap();
    assert_eq!((v["period_start"].as_str(), v["period_end"].as_str()), (Some("2026-12-10"), Some("2027-01-09")));
    assert_eq!((v["kept"].as_i64(), v["allowance_target"].as_i64()), (Some(500000), Some(0)));
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_audit WHERE action = '기간 자동 이동'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
    // 새 기간 안에서는 더 하지 않는다. 몇 주기를 건너뛰어도 오늘이 속한 주기로 간다.
    assert!(!spend::expire_target(&h.pool, at("2026-12-20T09:00:00+09:00")).await.unwrap());
    assert!(spend::expire_target(&h.pool, at("2027-03-15T09:00:00+09:00")).await.unwrap());
    let v: Value = serde_json::from_str(&spend::plan_json(&h.pool).await.unwrap().unwrap()).unwrap();
    assert_eq!((v["period_start"].as_str(), v["period_end"].as_str()), (Some("2027-03-10"), Some("2027-04-09")));

    // 기준 시각이 없으면 kept가 "기간 시작 때 가진 돈"이라 기간을 옮기지 않는다.
    h.admin_put("/spend/plan", set(json!({}))).await;
    spend::expire_target(&h.pool, at("2026-12-10T00:00:00+09:00")).await.unwrap();
    let v: Value = serde_json::from_str(&spend::plan_json(&h.pool).await.unwrap().unwrap()).unwrap();
    assert_eq!((v["period_start"].as_str(), v["period_end"].as_str()), (Some("2026-11-10"), Some("2026-12-09")));
}

#[tokio::test]
async fn plan_item_keeps_the_in_card_flag() {
    let h = harness(None).await;
    h.admin_put(
        "/spend/plan",
        json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
            { "date": "2026-12-15", "title": "가 할부", "amount": 1000, "kind": "info", "repeat": "monthly", "layer": "fixed", "in_card": true },
            { "date": "2026-12-15", "title": "나 구독", "amount": 500, "kind": "info", "repeat": "monthly", "layer": "fixed" }
        ] }),
    )
    .await;
    let (_, got) = h.admin_get("/spend/plan").await;
    let items = got["data"]["plan"]["items"].as_array().unwrap();
    assert_eq!(items[0]["in_card"], true);
    assert!(items[1].get("in_card").is_none() || items[1]["in_card"].is_null());
}

#[tokio::test]
async fn plan_item_parent_must_name_another_top_level_item() {
    let h = harness(None).await;
    let plan = |parent: &str| json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 0, "holding": 0, "items": [
        { "date": "2026-12-15", "title": "가카드 대금", "amount": -5000, "kind": "expense", "repeat": "monthly" },
        { "date": "2026-12-15", "title": "가 할부", "amount": 1000, "kind": "info", "repeat": "monthly", "layer": "fixed", "parent": parent }
    ] });
    let (status, _) = h.admin_put("/spend/plan", plan("없는 카드")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = h.admin_put("/spend/plan", plan("가 할부")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "자기 자신은 부모가 될 수 없다");
    let (status, _) = h.admin_put("/spend/plan", plan("가카드 대금")).await;
    assert_eq!(status, StatusCode::OK);
    let (_, got) = h.admin_get("/spend/plan").await;
    assert_eq!(got["data"]["plan"]["items"][1]["parent"], "가카드 대금");
}

#[tokio::test]
async fn flex_budget_roundtrip_and_spendable_endpoint() {
    let h = harness(None).await;
    // 정해 두기 전: 없음. 계획이 없으면 spendable 은 비어 있다.
    let (_, rec) = h.admin_get("/spend/budget-recommendation").await;
    assert!(rec["data"]["flex_current"].is_null());
    assert!(rec["data"]["essential"].as_array().unwrap().iter().any(|c| c == "교통"));
    assert!(!rec["data"]["essential"].as_array().unwrap().iter().any(|c| c == "쇼핑"));
    let (_, none) = h.admin_get("/spend/spendable").await;
    assert!(none["data"].is_null());

    assert_eq!(h.admin_put("/spend/flex", json!({ "flex_budget": 0 })).await.0, StatusCode::BAD_REQUEST);
    let (status, put) = h.admin_put("/spend/flex", json!({ "flex_budget": 150_000 })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(put["data"]["flex_budget"], 150_000);
    let (_, rec) = h.admin_get("/spend/budget-recommendation").await;
    assert_eq!(rec["data"]["flex_current"], 150_000);

    // 계획이 있으면 쓸 수 있는 돈이 나온다(지금 시각으로 센 30만 원, 일정 없음)
    let now_kst = chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap());
    let mut plan = small_plan();
    plan["kept"] = json!(300_000);
    plan["period_start"] = json!((now_kst - chrono::Duration::days(2)).format("%Y-%m-%d").to_string());
    plan["period_end"] = json!((now_kst + chrono::Duration::days(20)).format("%Y-%m-%d").to_string());
    plan["balance_at"] = json!((now_kst - chrono::Duration::minutes(10)).to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::OK);
    let (status, sp) = h.admin_get("/spend/spendable").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sp["data"]["flex_budget"], 150_000);
    assert_eq!(sp["data"]["flex_left"], 150_000);
    assert!(sp["data"]["spendable"].as_i64().unwrap() <= 150_000);
    assert!(sp["data"]["days_left"].as_i64().unwrap() >= 20);

    // 해제
    let (_, cleared) = h.admin_put("/spend/flex", json!({})).await;
    assert!(cleared["data"]["flex_budget"].is_null());
}

#[tokio::test]
async fn kakaobank_card_payment_notice_records_a_spend_once() {
    let h = notice_harness().await;
    let key = h.create_key("spend").await;
    let notice = json!({ "title": "카드 결제 5,300원", "text": "체크카드(1234) | 지에스(GS)25 구로지" });
    // 실제 알림 캡처(가맹점이 잘려 있어도 규칙으로 분류된다)
    let (status, real) = h.call("post", "/spend/notice", &key, Some(json!({ "title": "카드 결제 20,000원", "text": "체크카드(1234) | 가 병원 본점" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(real["data"]["kind"], "card_recorded");
    let (cat, card): (String, String) = sqlx::query_as("SELECT category, card FROM spend_log WHERE amount = 20000").fetch_one(&h.pool).await.unwrap();
    assert_eq!((cat.as_str(), card.as_str()), ("의료", "카카오뱅크 체크카드(1234)"));
    let (status, got) = h.call("post", "/spend/notice", &key, Some(notice.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["data"]["kind"], "card_recorded");
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = 5300 AND merchant LIKE '%GS%'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
    // 같은 결제를 지갑 자동화가 먼저 적었거나 알림이 다시 와도 두 번 적지 않는다
    let (_, again) = h.call("post", "/spend/notice", &key, Some(notice)).await;
    assert_eq!(again["data"]["kind"], "card_duplicate");
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = 5300").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
    // 취소는 음수로 기록된다(금액이 다르므로 중복이 아니다)
    let (_, cancel) = h.call("post", "/spend/notice", &key, Some(json!({ "text": "카드 결제 취소 5,300원 체크카드(1234) | 지에스(GS)25 구로지" }))).await;
    assert_eq!(cancel["data"]["kind"], "card_recorded");
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = -5300").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn checking_a_fixed_payment_moves_it_out_of_upcoming_in_the_balance() {
    let h = harness(None).await;
    let now_kst = chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap());
    let day = |d: i64| (now_kst + chrono::Duration::days(d)).format("%Y-%m-%d").to_string();
    let plan = json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 500_000, "holding": 0,
        "period_start": day(-3), "period_end": day(20),
        "balance_at": (now_kst - chrono::Duration::days(2)).to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        "items": [{ "date": day(-1), "title": "보험", "amount": 60_000, "kind": "expense", "repeat": null, "checklist": true }] });
    assert_eq!(h.admin_put("/spend/plan", plan).await.0, StatusCode::OK);
    let now = chrono::Utc::now();
    // 확인 전: 날짜(어제)가 지났어도 아직 앞으로 나갈 돈
    let v = spend::plan_view(&h.pool, now).await.unwrap().unwrap();
    assert_eq!((v.balance.now, v.balance.safe), (500_000, 440_000));
    // 확인 후: 나간 돈이 되어 지금 남은 돈이 줄고, 예상(safe)은 그대로
    let key = format!("보험|{}", day(-1));
    spend::set_approval(&h.pool, &key, spend::SINGLE_CHECK_ACTOR, true).await.unwrap();
    let v = spend::plan_view(&h.pool, now).await.unwrap().unwrap();
    assert_eq!((v.balance.now, v.balance.safe), (440_000, 440_000));
}

#[tokio::test]
async fn kakaopay_record_replaces_the_bank_card_notice_of_the_same_payment() {
    let h = notice_harness().await;
    let key = h.create_key("spend").await;
    // 카카오뱅크 알림이 먼저 와서 기록됨
    let (_, first) = h.call("post", "/spend/notice", &key, Some(json!({ "title": "카드 결제 3,600원", "text": "체크카드(1234) | 가 카페 본점" }))).await;
    assert_eq!(first["data"]["kind"], "card_recorded");
    // 같은 결제의 카카오페이 기록이 뒤따르면 카드 줄은 지워지고 카카오페이 한 줄만 남는다
    let (status, _) = h.spend(&key, json!({ "amount": 3600, "merchant": "가카페본점", "card": "카카오페이" })).await;
    assert_eq!(status, StatusCode::OK);
    let rows: Vec<(String,)> = sqlx::query_as("SELECT card FROM spend_log WHERE amount = 3600").fetch_all(&h.pool).await.unwrap();
    assert_eq!(rows, vec![("카카오페이".to_string(),)]);
    // 카카오페이가 먼저면 뒤늦은 카카오뱅크 알림은 무시된다
    let (_, later) = h.call("post", "/spend/notice", &key, Some(json!({ "title": "카드 결제 3,600원", "text": "체크카드(1234) | 가 카페 본점" }))).await;
    assert_eq!(later["data"]["kind"], "card_duplicate");
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = 3600").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
    // 금액이 다르면 지우지 않는다
    let (_, other) = h.call("post", "/spend/notice", &key, Some(json!({ "title": "카드 결제 7,000원", "text": "체크카드(1234) | 가 편의점" }))).await;
    assert_eq!(other["data"]["kind"], "card_recorded");
    h.spend(&key, json!({ "amount": 3600, "merchant": "다른곳", "card": "카카오페이" })).await;
    let n: i64 = query_scalar("SELECT COUNT(*) FROM spend_log WHERE amount = 7000").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 1);
}
