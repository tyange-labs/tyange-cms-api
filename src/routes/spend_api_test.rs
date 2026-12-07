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
    spend::Telegram,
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
    assert_eq!(body["data"]["category"], "커피");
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
    assert_eq!(body["data"]["category"], "기타");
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
    query("DELETE FROM spend_limit WHERE category = '기타'").execute(&h.pool).await.unwrap();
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
    let etc = cats.iter().find(|c| c["category"] == "기타").unwrap();
    assert_eq!(etc["month_total"], 7000);
    assert_eq!(etc["month_limit"], Value::Null);
    assert_eq!(body["data"]["week_total"], 92_000);
}

#[tokio::test]
async fn reinit_keeps_user_edits_to_limits_and_rules() {
    let h = harness(None).await;
    query("UPDATE spend_limit SET monthly_limit = 50000 WHERE category = '커피'").execute(&h.pool).await.unwrap();
    query("DELETE FROM spend_rule WHERE keyword = '다이소'").execute(&h.pool).await.unwrap();
    init_db(&h.pool).await.unwrap();
    let limit: i64 = query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = '커피'")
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
    query("UPDATE spend_limit SET monthly_limit = 55000 WHERE category = '커피'").execute(&h.pool).await.unwrap();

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
    let coffee: i64 = query_scalar("SELECT monthly_limit FROM spend_limit WHERE category = '커피'")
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
        assert_eq!(resp["data"]["category"], "기타");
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
