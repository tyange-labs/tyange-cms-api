use std::{env, sync::Arc};

use poem::{http::StatusCode, test::TestClient, EndpointExt, Response, Route};
use serde_json::{json, Value};
use sqlx::{query, query_scalar, sqlite::SqlitePoolOptions, SqlitePool};
use tyange_cms_api::auth::jwt::Claims;

use super::{add_routes_with, images::ImageRehoster, oauth::pkce_challenge, tokens, McpConfig};
use crate::{db::init_db, models::AppState};

const PUBLIC_URL: &str = "https://mcp.example.com";
const CLIENT_ID: &str = "claude-test";
const REDIRECT: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "verifier-0123456789-0123456789-0123456789-0123456789";

struct Harness {
    pool: SqlitePool,
    cli: TestClient<poem::endpoint::BoxEndpoint<'static, Response>>,
}

async fn harness() -> Harness {
    harness_with(ImageRehoster::new(
        env::temp_dir(),
        "https://cms.example.com",
    ))
    .await
}

async fn harness_with(images: ImageRehoster) -> Harness {
    env::set_var("JWT_ACCESS_SECRET", "test-access-secret");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    init_db(&pool).await.unwrap();
    for (user, role) in [("admin", "admin"), ("writer", "user")] {
        query("INSERT INTO users (user_id, user_role) VALUES (?, ?)")
            .bind(user)
            .bind(role)
            .execute(&pool)
            .await
            .unwrap();
    }
    let passkeys =
        crate::passkey::PasskeyService::build("example.com", PUBLIC_URL, "test").unwrap();
    let state = Arc::new(AppState::new_with_passkeys(pool.clone(), passkeys));
    let config = Arc::new(McpConfig::new(PUBLIC_URL, CLIENT_ID).unwrap());
    let app = add_routes_with(Route::new(), state.clone(), config, Arc::new(images))
        .data(state)
        .map_to_response()
        .boxed();
    Harness {
        pool,
        cli: TestClient::new(app),
    }
}

fn jwt(user: &str, role: &str) -> String {
    Claims::create_access_token(user, role, b"test-access-secret").unwrap()
}

fn authorize_params() -> Vec<(&'static str, String)> {
    vec![
        ("response_type", "code".into()),
        ("client_id", CLIENT_ID.into()),
        ("redirect_uri", REDIRECT.into()),
        ("code_challenge", pkce_challenge(VERIFIER)),
        ("code_challenge_method", "S256".into()),
        ("state", "xyz".into()),
        ("resource", format!("{PUBLIC_URL}/mcp")),
        ("scope", "cms".into()),
    ]
}

fn authorize_url(params: impl IntoIterator<Item = (&'static str, String)>) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        q.append_pair(k, &v);
    }
    format!("/oauth/authorize?{}", q.finish())
}

fn query_of(url: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

impl Harness {
    async fn approve(&self, login_jwt: &str) -> (StatusCode, Value) {
        let mut body = json!({ "access_token": login_jwt });
        for (key, value) in authorize_params() {
            body[key] = json!(value);
        }
        let resp = self
            .cli
            .post("/oauth/authorize/approve")
            .body_json(&body)
            .send()
            .await;
        let status = resp.0.status();
        let text = resp.0.into_body().into_string().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn token(&self, form: &[(&str, &str)]) -> (StatusCode, Value) {
        let resp = self.cli.post("/oauth/token").form(&form).send().await;
        let status = resp.0.status();
        let text = resp.0.into_body().into_string().await.unwrap();
        (status, serde_json::from_str(&text).unwrap())
    }

    /// 승인부터 토큰 발급까지 한 번에. (access, refresh)
    async fn login(&self) -> (String, String) {
        let (status, body) = self.approve(&jwt("admin", "admin")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let code = query_of(body["redirect"].as_str().unwrap())["code"].clone();
        let (status, body) = self
            .token(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT),
                ("client_id", CLIENT_ID),
                ("code_verifier", VERIFIER),
                ("resource", &format!("{PUBLIC_URL}/mcp")),
            ])
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (
            body["access_token"].as_str().unwrap().to_string(),
            body["refresh_token"].as_str().unwrap().to_string(),
        )
    }

    async fn rpc(
        &self,
        token: Option<&str>,
        method: &str,
        params: Value,
    ) -> (StatusCode, Value, String) {
        let mut req = self
            .cli
            .post("/mcp")
            .header("Host", "mcp.example.com")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25")
            .content_type("application/json")
            .body_json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        if let Some(token) = token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let resp = req.send().await;
        let status = resp.0.status();
        let www = resp
            .0
            .headers()
            .get("WWW-Authenticate")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let text = resp.0.into_body().into_string().await.unwrap();
        let json_text = text
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .unwrap_or(&text)
            .to_string();
        (
            status,
            serde_json::from_str(&json_text).unwrap_or(Value::String(text)),
            www,
        )
    }

    /// 도구를 불러 (is_error, 텍스트) 를 돌려준다.
    async fn call(&self, token: &str, name: &str, args: Value) -> (bool, String) {
        let (status, body, _) = self
            .rpc(
                Some(token),
                "tools/call",
                json!({ "name": name, "arguments": args }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let result = &body["result"];
        (
            result["isError"].as_bool().unwrap_or(false),
            result["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        )
    }
}

#[tokio::test]
async fn mcp_without_token_asks_for_oauth() {
    let h = harness().await;
    let (status, _, www) = h.rpc(None, "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(www.contains(&format!(
        "resource_metadata=\"{PUBLIC_URL}/.well-known/oauth-protected-resource/mcp\""
    )));

    let (status, _, www) = h.rpc(Some("mcpa_nope"), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(www.contains("invalid_token"));
}

#[tokio::test]
async fn metadata_points_claude_to_this_server() {
    let h = harness().await;
    let prm: Value = h
        .cli
        .get("/.well-known/oauth-protected-resource/mcp")
        .send()
        .await
        .json()
        .await
        .value()
        .deserialize();
    assert_eq!(prm["resource"], json!(format!("{PUBLIC_URL}/mcp")));
    assert_eq!(prm["authorization_servers"], json!([PUBLIC_URL]));

    let asm: Value = h
        .cli
        .get("/.well-known/oauth-authorization-server")
        .send()
        .await
        .json()
        .await
        .value()
        .deserialize();
    assert_eq!(asm["issuer"], json!(PUBLIC_URL));
    assert_eq!(asm["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        asm["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    assert_eq!(
        asm["token_endpoint"],
        json!(format!("{PUBLIC_URL}/oauth/token"))
    );
}

#[tokio::test]
async fn authorize_page_rejects_unknown_client_or_redirect_without_redirecting() {
    let h = harness().await;
    let ok = h.cli.get(authorize_url(authorize_params())).send().await;
    ok.assert_status_is_ok();

    for (key, bad) in [
        ("client_id", "someone-else"),
        ("redirect_uri", "https://evil.example/cb"),
    ] {
        let params = authorize_params()
            .into_iter()
            .map(|(k, v)| (k, if k == key { bad.to_string() } else { v }));
        let resp = h.cli.get(authorize_url(params)).send().await;
        resp.assert_status(StatusCode::BAD_REQUEST);
        assert!(resp.0.headers().get("Location").is_none(), "{key}");
    }

    let params = authorize_params().into_iter().map(|(k, v)| {
        (
            k,
            if k == "code_challenge_method" {
                "plain".to_string()
            } else {
                v
            },
        )
    });
    let resp = h.cli.get(authorize_url(params)).send().await;
    resp.assert_status(StatusCode::FOUND);
    let location = resp.0.headers().get("Location").unwrap().to_str().unwrap();
    let q = query_of(location);
    assert_eq!(q["error"], "invalid_request");
    assert_eq!(q["state"], "xyz");
}

#[tokio::test]
async fn only_an_admin_login_can_approve() {
    let h = harness().await;
    let (status, _) = h.approve(&jwt("writer", "user")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h.approve("not-a-jwt").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = h.approve(&jwt("admin", "admin")).await;
    assert_eq!(status, StatusCode::OK);
    let q = query_of(body["redirect"].as_str().unwrap());
    assert!(body["redirect"].as_str().unwrap().starts_with(REDIRECT));
    assert_eq!(q["state"], "xyz");
    assert_eq!(q["iss"], PUBLIC_URL);
    assert!(q["code"].starts_with("mcpc_"));
}

#[tokio::test]
async fn code_needs_the_right_verifier_and_works_only_once() {
    let h = harness().await;
    let (_, body) = h.approve(&jwt("admin", "admin")).await;
    let code = query_of(body["redirect"].as_str().unwrap())["code"].clone();

    let form = |verifier: &'static str| {
        vec![
            ("grant_type", "authorization_code"),
            ("redirect_uri", REDIRECT),
            ("client_id", CLIENT_ID),
            ("code_verifier", verifier),
        ]
    };
    let mut wrong = form("wrong-verifier");
    wrong.push(("code", &code));
    let (status, body) = h.token(&wrong).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");

    let (_, body) = h.approve(&jwt("admin", "admin")).await;
    let code = query_of(body["redirect"].as_str().unwrap())["code"].clone();
    let mut right = form(VERIFIER);
    right.push(("code", &code));
    let (status, body) = h.token(&right).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["expires_in"], tokens::ACCESS_TTL_SECS);

    let (status, body) = h.token(&right).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
}

#[tokio::test]
async fn refresh_token_rotates() {
    let h = harness().await;
    let (_, refresh) = h.login().await;
    let pairs = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh.as_str()),
        ("client_id", CLIENT_ID),
    ];
    let (status, body) = h.token(&pairs).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let new_access = body["access_token"].as_str().unwrap().to_string();

    let (status, body) = h.token(&pairs).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "쓴 리프레시 토큰은 다시 못 쓴다"
    );
    assert_eq!(body["error"], "invalid_grant");

    let (status, _, _) = h.rpc(Some(&new_access), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn token_for_another_resource_or_non_admin_is_rejected() {
    let h = harness().await;
    let other = tokens::issue_pair(&h.pool, "admin", CLIENT_ID, "https://other.example/mcp")
        .await
        .unwrap();
    let (status, _, _) = h
        .rpc(Some(&other.access_token), "tools/list", json!({}))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let writer = tokens::issue_pair(&h.pool, "writer", CLIENT_ID, &format!("{PUBLIC_URL}/mcp"))
        .await
        .unwrap();
    let (status, _, _) = h
        .rpc(Some(&writer.access_token), "tools/list", json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn tools_list_has_the_cms_tools_and_marks_delete_destructive() {
    let h = harness().await;
    let (access, _) = h.login().await;
    let (status, body, _) = h.rpc(Some(&access), "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tools = body["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for name in [
        "list_posts",
        "get_post",
        "list_tags",
        "create_post",
        "update_post",
        "set_post_status",
        "delete_post",
        "list_portfolio_sections",
        "get_portfolio_section",
        "update_portfolio_section",
    ] {
        assert!(names.contains(&name), "{name} 없음: {names:?}");
    }
    let delete = tools.iter().find(|t| t["name"] == "delete_post").unwrap();
    assert_eq!(delete["annotations"]["destructiveHint"], json!(true));
    let section = tools
        .iter()
        .find(|t| t["name"] == "update_portfolio_section")
        .unwrap();
    assert_eq!(section["annotations"]["destructiveHint"], json!(true));
    let list = tools.iter().find(|t| t["name"] == "list_posts").unwrap();
    assert_eq!(list["annotations"]["readOnlyHint"], json!(true));
}

#[tokio::test]
async fn create_update_publish_and_delete_through_tools() {
    let h = harness().await;
    let (access, _) = h.login().await;

    let (is_error, text) = h
        .call(
            &access,
            "create_post",
            json!({
                "title": "아이폰에서 쓴 글",
                "content": "본문입니다.",
                "tags": [{ "tag": "lovelog", "category": "general" }],
            }),
        )
        .await;
    assert!(!is_error, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap();
    let post_id = created["post_id"].as_str().unwrap().to_string();
    assert_eq!(created["status"], "draft", "기본은 초안");

    let (status, writer, published_at): (String, String, String) =
        sqlx::query_as("SELECT status, writer_id, published_at FROM posts WHERE post_id = ?")
            .bind(&post_id)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(status, "draft");
    assert_eq!(writer, "admin");
    assert_eq!(published_at.len(), 10);

    let (is_error, text) = h
        .call(
            &access,
            "update_post",
            json!({ "post_id": post_id, "content": "고친 본문" }),
        )
        .await;
    assert!(!is_error, "{text}");
    let (title, content): (String, String) =
        sqlx::query_as("SELECT title, content FROM posts WHERE post_id = ?")
            .bind(&post_id)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(title, "아이폰에서 쓴 글", "보내지 않은 필드는 그대로");
    assert_eq!(content, "고친 본문");
    let tag_count: i64 = query_scalar("SELECT COUNT(*) FROM post_tags WHERE post_id = ?")
        .bind(&post_id)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(tag_count, 1, "tags 를 안 보내면 태그도 그대로");

    let (is_error, text) = h
        .call(
            &access,
            "set_post_status",
            json!({ "post_id": post_id, "status": "published" }),
        )
        .await;
    assert!(!is_error, "{text}");

    let (is_error, text) = h
        .call(
            &access,
            "list_posts",
            json!({ "status": "published", "query": "아이폰" }),
        )
        .await;
    assert!(!is_error, "{text}");
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed["posts"].as_array().unwrap().len(), 1);

    let (is_error, text) = h
        .call(
            &access,
            "delete_post",
            json!({ "post_id": post_id, "confirm_title": "다른 제목" }),
        )
        .await;
    assert!(is_error, "확인 문구가 틀리면 안 지운다: {text}");
    assert!(text.contains("아이폰에서 쓴 글"));
    let still: i64 = query_scalar("SELECT COUNT(*) FROM posts WHERE post_id = ?")
        .bind(&post_id)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(still, 1);

    let (is_error, text) = h
        .call(
            &access,
            "delete_post",
            json!({ "post_id": post_id, "confirm_title": "아이폰에서 쓴 글" }),
        )
        .await;
    assert!(!is_error, "{text}");
    let gone: i64 = query_scalar("SELECT COUNT(*) FROM posts WHERE post_id = ?")
        .bind(&post_id)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(gone, 0);
}

#[tokio::test]
async fn bad_tool_input_comes_back_as_a_tool_error() {
    let h = harness().await;
    let (access, _) = h.login().await;
    let (is_error, text) = h
        .call(
            &access,
            "create_post",
            json!({ "title": "t", "content": "c", "status": "public" }),
        )
        .await;
    assert!(is_error);
    assert!(text.contains("draft 또는 published"));

    let (is_error, text) = h
        .call(
            &access,
            "create_post",
            json!({ "title": "t", "content": "c", "published_at": "2026/11/27" }),
        )
        .await;
    assert!(is_error);
    assert!(text.contains("YYYY-MM-DD"));
}

#[test]
fn delete_confirmation_uses_title_or_the_start_of_the_body() {
    assert_eq!(super::tools::confirm_text("  제목 ", "본문"), "제목");
    assert_eq!(
        super::tools::confirm_text(
            "",
            "  오늘은\n\n 맑았다. 산책을 했다. 길에서 고양이를 만났다. 귀여웠다."
        ),
        "오늘은 맑았다. 산책을 했다. 길에서 고양이를 만났다."
    );
}

// ── 이미지 옮겨 저장 ─────────────────────────────────────────────────────────

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1,
];

#[poem::handler]
fn fake_png(hits: poem::web::Data<&Arc<std::sync::atomic::AtomicUsize>>) -> Vec<u8> {
    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    PNG.to_vec()
}

#[poem::handler]
fn fake_text() -> &'static str {
    "그림이 아님"
}

/// (포트, cat.png 요청 횟수)
async fn image_server() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    use poem::{get, listener::TcpAcceptor, Server};
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = Route::new()
        .at("/cat.png", get(fake_png))
        .at("/text", get(fake_text))
        .data(hits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(Server::new_with_acceptor(TcpAcceptor::from_tokio(listener).unwrap()).run(app));
    (port, hits)
}

#[tokio::test]
async fn create_post_moves_external_images_to_this_server() {
    let (port, hits) = image_server().await;
    let dir = env::temp_dir().join(format!("mcp-images-{}", uuid::Uuid::new_v4()));
    let h = harness_with(
        ImageRehoster::new(dir.clone(), "https://cms.example.com/").allowing_insecure_loopback(),
    )
    .await;
    let (access, _) = h.login().await;

    let cat = format!("http://127.0.0.1:{port}/cat.png");
    let text = format!("http://127.0.0.1:{port}/text");
    let ours = "https://cms.example.com/images/old.png";
    let content =
        format!("![a]({cat})\n\n![b]({cat} \"같은 그림\")\n\n![c]({text})\n\n![d]({ours})");
    let (is_error, out) = h
        .call(
            &access,
            "create_post",
            json!({ "title": "그림 글", "content": content }),
        )
        .await;
    assert!(!is_error, "{out}");
    let out: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(out["images"]["rehosted"], 1, "{out}");
    assert_eq!(
        out["images"]["warnings"].as_array().unwrap().len(),
        1,
        "{out}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "같은 주소는 한 번만 받는다"
    );

    let saved: String = query_scalar("SELECT content FROM posts WHERE post_id = ?")
        .bind(out["post_id"].as_str().unwrap())
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert!(!saved.contains(&cat), "{saved}");
    assert!(
        saved.contains(&text),
        "실패한 그림은 원래 주소를 둔다: {saved}"
    );
    assert!(saved.contains(ours), "이미 우리 주소면 그대로: {saved}");
    let new_url = saved
        .split("](")
        .nth(1)
        .unwrap()
        .split(')')
        .next()
        .unwrap()
        .to_string();
    assert!(
        new_url.starts_with("https://cms.example.com/images/"),
        "{new_url}"
    );
    assert_eq!(saved.matches(&new_url).count(), 2, "두 군데 모두 바뀐다");
    let file = dir.join(new_url.rsplit('/').next().unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), PNG);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn production_policy_refuses_http_and_internal_addresses() {
    let (port, hits) = image_server().await;
    let h = harness().await;
    let rehoster = ImageRehoster::new(env::temp_dir(), "https://cms.example.com");
    for (url, expected) in [
        (format!("http://127.0.0.1:{port}/cat.png"), "https 주소만"),
        (format!("https://127.0.0.1:{port}/cat.png"), "내부망"),
        ("https://localhost/cat.png".to_string(), "내부망"),
    ] {
        let (out, report) = rehoster.rehost(&h.pool, &format!("![x]({url})")).await;
        assert_eq!(out, format!("![x]({url})"));
        assert_eq!(report.rehosted, 0);
        assert!(
            report.warnings[0].contains(expected),
            "{url}: {:?}",
            report.warnings
        );
    }
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "요청 자체를 보내지 않는다"
    );
}

#[test]
fn loopback_redirects_are_allowed_for_native_clients() {
    use super::oauth::is_allowed_redirect;
    for ok in [
        "https://claude.ai/api/mcp/auth_callback",
        "https://claude.com/api/mcp/auth_callback",
        "http://localhost:8765/callback",
        "http://127.0.0.1:51234/callback",
        "http://[::1]:9000/cb",
        "http://localhost/callback",
    ] {
        assert!(is_allowed_redirect(ok), "{ok}");
    }
    for bad in [
        "https://evil.example/cb",
        "http://localhost.evil.example/callback",
        "http://evil.example/localhost",
        "https://localhost:8765/callback",
        "http://user@localhost:8765/callback",
        "http://localhost:8765/callback#x",
        "http://10.0.0.1:8765/callback",
        "javascript:alert(1)",
        "",
    ] {
        assert!(!is_allowed_redirect(bad), "{bad}");
    }
}

#[tokio::test]
async fn claude_code_can_finish_oauth_through_a_loopback_redirect() {
    let h = harness().await;
    let loopback = "http://localhost:8765/callback";
    let mut body = json!({ "access_token": jwt("admin", "admin") });
    for (key, value) in authorize_params() {
        body[key] = json!(if key == "redirect_uri" {
            loopback.to_string()
        } else {
            value
        });
    }
    let resp = h
        .cli
        .post("/oauth/authorize/approve")
        .body_json(&body)
        .send()
        .await;
    resp.assert_status_is_ok();
    let body: Value = resp.json().await.value().deserialize();
    let redirect = body["redirect"].as_str().unwrap();
    assert!(redirect.starts_with(loopback), "{redirect}");
    let code = query_of(redirect)["code"].clone();

    let (status, body) = h
        .token(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", loopback),
            ("client_id", CLIENT_ID),
            ("code_verifier", VERIFIER),
        ])
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, body) = h.approve(&jwt("admin", "admin")).await;
    let code = query_of(body["redirect"].as_str().unwrap())["code"].clone();
    let (status, body) = h
        .token(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", loopback),
            ("client_id", CLIENT_ID),
            ("code_verifier", VERIFIER),
        ])
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "승인 때와 다른 redirect_uri 로는 코드를 못 바꾼다"
    );
    assert_eq!(body["error"], "invalid_grant");
}

#[tokio::test]
async fn initialize_names_the_server() {
    let h = harness().await;
    let (access, _) = h.login().await;
    let (status, body, _) = h
        .rpc(
            Some(&access),
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["serverInfo"]["name"], "tyange-cms");
}

// ── 비밀번호 없는 admin 패스키 등록 ─────────────────────────────────────────

async fn setup_post(h: &Harness, path: &str, body: Value) -> (StatusCode, Value) {
    let resp = h.cli.post(path).body_json(&body).send().await;
    let status = resp.0.status();
    let text = resp.0.into_body().into_string().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

#[tokio::test]
async fn setup_code_lets_the_admin_register_a_passkey_once() {
    use webauthn_authenticator_rs::{softpasskey::SoftPasskey, WebauthnAuthenticator};
    use webauthn_rs::prelude::{RegisterPublicKeyCredential, Url};
    use webauthn_rs_proto::CreationChallengeResponse;

    let h = harness().await;
    let code = tokens::store_setup_code(&h.pool, "admin").await.unwrap();

    let (status, start) =
        setup_post(&h, "/oauth/passkey-setup/start", json!({ "code": code })).await;
    assert_eq!(status, StatusCode::OK, "{start}");
    let options: CreationChallengeResponse =
        serde_json::from_value(start["options"].clone()).unwrap();
    let mut authenticator = WebauthnAuthenticator::new(SoftPasskey::new(true));
    let credential: RegisterPublicKeyCredential = authenticator
        .do_registration(Url::parse(PUBLIC_URL).unwrap(), options)
        .unwrap();

    let (status, body) = setup_post(
        &h,
        "/oauth/passkey-setup/finish",
        json!({ "code": code, "challenge_id": start["challenge_id"], "label": "Claude 커넥터", "credential": credential }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (owner, label): (String, String) = sqlx::query_as("SELECT user_id, label FROM passkeys")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(owner, "admin");
    assert_eq!(label, "Claude 커넥터");

    let (status, _) = setup_post(&h, "/oauth/passkey-setup/start", json!({ "code": code })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "쓴 코드는 다시 못 쓴다");
}

#[tokio::test]
async fn setup_code_must_be_known_unexpired_and_belong_to_an_admin() {
    let h = harness().await;
    let (status, _) = setup_post(
        &h,
        "/oauth/passkey-setup/start",
        json!({ "code": "mcps_unknown" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    query("INSERT INTO mcp_passkey_setup_codes (code_hash, user_id, expires_at) VALUES (?, 'admin', ?)")
        .bind(tokens::hash("mcps_expired"))
        .bind(tokens::now() - 1)
        .execute(&h.pool)
        .await
        .unwrap();
    let (status, _) = setup_post(
        &h,
        "/oauth/passkey-setup/start",
        json!({ "code": "mcps_expired" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "만료된 코드");

    let writer_code = tokens::store_setup_code(&h.pool, "writer").await.unwrap();
    let (status, _) = setup_post(
        &h,
        "/oauth/passkey-setup/start",
        json!({ "code": writer_code }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "admin 이 아닌 계정");

    let (status, _) = setup_post(
        &h,
        "/oauth/passkey-setup/finish",
        json!({ "code": writer_code, "challenge_id": "x", "credential": {} }),
    )
    .await;
    assert!(
        status.is_client_error(),
        "finish 도 코드 주인을 다시 확인한다: {status}"
    );
    let count: i64 = query_scalar("SELECT COUNT(*) FROM passkeys")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn approval_is_passkey_only() {
    let page = super::oauth::AUTHORIZE_HTML;
    assert!(page.contains("/passkeys/login/start"));
    assert!(!page.contains("'/login'"), "비밀번호 로그인은 없다");
    assert!(!page.contains("type=\"password\""));
    let setup = super::oauth::SETUP_HTML;
    assert!(setup.contains("/oauth/passkey-setup/start"));
    assert!(setup.contains("/oauth/passkey-setup/finish"));
}

// ── 포트폴리오 ──────────────────────────────────────────────────────────────

async fn seed_portfolio(pool: &SqlitePool) {
    query("INSERT INTO portfolio (slug) VALUES ('dev')")
        .execute(pool)
        .await
        .unwrap();
    query(
        r#"INSERT INTO portfolio_section (portfolio_id, section_key, content, created_at, updated_at)
           VALUES ((SELECT portfolio_id FROM portfolio WHERE slug = 'dev'), 'featured_projects', ?, '2026-01-01 00:00:00', '2026-01-01 00:00:00')"#,
    )
    .bind(r#"[{"slug":"cms","title":"CMS","period":"2026","body_markdown":"설명","links":[],"folder":""}]"#)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn portfolio_section_can_be_read_then_replaced_with_the_latest_updated_at() {
    let h = harness().await;
    seed_portfolio(&h.pool).await;
    let (access, _) = h.login().await;

    let (is_error, text) = h.call(&access, "list_portfolio_sections", json!({})).await;
    assert!(!is_error, "{text}");
    assert!(text.contains("featured_projects"));

    let (is_error, text) = h
        .call(
            &access,
            "get_portfolio_section",
            json!({ "section_key": "featured_projects" }),
        )
        .await;
    assert!(!is_error, "{text}");
    let got: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(got["updated_at"], "2026-01-01 00:00:00");
    let mut projects = got["content"].clone();
    projects.as_array_mut().unwrap().push(json!({
        "slug": "poketry", "title": "poketry", "period": "2026-11",
        "body_markdown": "타입 상성 분석", "links": [], "folder": "", "unknown_key": "버려져야 함",
    }));

    let (is_error, text) = h
        .call(
            &access,
            "update_portfolio_section",
            json!({ "section_key": "featured_projects", "content": projects, "base_updated_at": "2026-01-01 00:00:00" }),
        )
        .await;
    assert!(!is_error, "{text}");
    let saved: String = query_scalar(
        "SELECT content FROM portfolio_section WHERE section_key = 'featured_projects'",
    )
    .fetch_one(&h.pool)
    .await
    .unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 2);
    assert_eq!(saved[1]["slug"], "poketry");
    assert!(
        saved[1].get("unknown_key").is_none(),
        "스키마에 없는 키는 저장하지 않는다"
    );
}

#[tokio::test]
async fn portfolio_update_needs_the_current_updated_at_and_a_valid_shape() {
    let h = harness().await;
    seed_portfolio(&h.pool).await;
    let (access, _) = h.login().await;
    let original: String = query_scalar(
        "SELECT content FROM portfolio_section WHERE section_key = 'featured_projects'",
    )
    .fetch_one(&h.pool)
    .await
    .unwrap();

    for base in [json!(null), json!("2025-12-31 23:59:59")] {
        let (is_error, text) = h
            .call(
                &access,
                "update_portfolio_section",
                json!({ "section_key": "featured_projects", "content": [], "base_updated_at": base }),
            )
            .await;
        assert!(
            is_error,
            "updated_at 이 없거나 오래되면 저장하지 않는다: {text}"
        );
        assert!(text.contains("2026-01-01 00:00:00"), "{text}");
    }
    let unchanged: String = query_scalar(
        "SELECT content FROM portfolio_section WHERE section_key = 'featured_projects'",
    )
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(unchanged, original);

    let (is_error, text) = h
        .call(
            &access,
            "update_portfolio_section",
            json!({ "section_key": "featured_projects", "content": [{ "title": "slug 없음" }], "base_updated_at": "2026-01-01 00:00:00" }),
        )
        .await;
    assert!(is_error);
    assert!(
        text.contains("featured_projects 검증 실패") && text.contains("섹션별 JSON 모양"),
        "{text}"
    );

    let (is_error, text) = h
        .call(
            &access,
            "update_portfolio_section",
            json!({ "section_key": "intro", "content": { "content": "안녕하세요", "tech_stack": [] } }),
        )
        .await;
    assert!(
        !is_error,
        "아직 없는 섹션은 base_updated_at 없이 만든다: {text}"
    );

    let (is_error, _) = h
        .call(
            &access,
            "get_portfolio_section",
            json!({ "section_key": "nope" }),
        )
        .await;
    assert!(is_error);
}

#[tokio::test]
async fn spend_tools_record_dedupe_backdate_list_summary_and_delete() {
    let h = harness().await;
    let (access, _) = h.login().await;

    // 지금 시각으로 기록: 분류·누적·문구.
    let (is_error, text) = h
        .call(&access, "record_spend", json!({ "merchant": "GS25 강남점", "amount": 5000, "card": "현금" }))
        .await;
    assert!(!is_error, "{text}");
    let first: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(first["recorded"], true);
    assert_eq!(first["category"], "편의점");
    assert_eq!(first["month_total"], 5000);
    assert_eq!(first["telegram_sent"], false);
    let first_id = first["spend_id"].as_i64().unwrap();

    // 같은 가맹점·금액 바로 또 → 저장하지 않고 알린다. force 면 저장.
    let (is_error, text) = h
        .call(&access, "record_spend", json!({ "merchant": "gs25 강남점", "amount": 5000 }))
        .await;
    assert!(!is_error, "{text}");
    let dup: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(dup["recorded"], false);
    assert_eq!(dup["existing"]["spend_id"], first_id);
    let count: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(count, 1);
    let (_, text) = h
        .call(&access, "record_spend", json!({ "merchant": "GS25 강남점", "amount": 5000, "force": true }))
        .await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["month_total"], 10_000);

    // 지난 결제: 그 시각이 속한 달에 쌓이고 이번 달 누적을 건드리지 않는다.
    let (is_error, text) = h
        .call(&access, "record_spend", json!({ "merchant": "스타벅스", "amount": 6500, "spent_at": "2020-03-05 08:30" }))
        .await;
    assert!(!is_error, "{text}");
    let old: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(old["category"], "카페");
    assert_eq!(old["month_total"], 6500);
    let stored: String = query_scalar("SELECT spent_at FROM spend_log WHERE merchant = '스타벅스'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(stored, "2020-03-04 23:30:00", "한국 시간 08:30 = UTC 전날 23:30");

    // 이번 달 요약에는 지난 결제가 없다.
    let (_, text) = h.call(&access, "get_spend_summary", json!({})).await;
    let summary: Value = serde_json::from_str(&text).unwrap();
    let cats = summary["categories"].as_array().unwrap();
    assert_eq!(cats.iter().find(|c| c["category"] == "편의점").unwrap()["month_total"], 10_000);
    assert_eq!(cats.iter().find(|c| c["category"] == "카페").unwrap()["month_total"], 0);

    // 조회: 최신순, 한국 시간.
    let (_, text) = h.call(&access, "list_spend", json!({ "query": "스타" })).await;
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed["spends"].as_array().unwrap().len(), 1);
    assert_eq!(listed["spends"][0]["spent_at"], "2020-03-05 08:30");

    // 삭제: 확인 문구가 틀리면 안 지운다.
    let id = listed["spends"][0]["spend_id"].as_i64().unwrap();
    let (is_error, text) = h
        .call(&access, "delete_spend", json!({ "spend_id": id, "confirm_merchant": "다른 곳" }))
        .await;
    assert!(is_error && text.contains("스타벅스"), "{text}");
    let (is_error, text) = h
        .call(&access, "delete_spend", json!({ "spend_id": id, "confirm_merchant": "스타벅스" }))
        .await;
    assert!(!is_error, "{text}");
    let count: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn bad_spend_input_comes_back_as_a_tool_error() {
    let h = harness().await;
    let (access, _) = h.login().await;
    for args in [
        json!({ "merchant": "GS25", "amount": 0 }),
        json!({ "merchant": "  ", "amount": 1000 }),
        json!({ "merchant": "GS25", "amount": 1000, "spent_at": "어제" }),
        json!({ "merchant": "GS25", "amount": 1000, "spent_at": "2099-01-01 10:00" }),
    ] {
        let (is_error, text) = h.call(&access, "record_spend", args.clone()).await;
        assert!(is_error, "{args}: {text}");
    }
    let count: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn api_key_tools_create_spend_keys_list_and_revoke() {
    use tyange_cms_api::auth::api_key::ApiKeyVerifier;

    let h = harness().await;
    let (access, _) = h.login().await;
    let verifier = ApiKeyVerifier::new(h.pool.clone());

    let (is_error, text) = h
        .call(&access, "create_api_key", json!({ "name": "iphone-shortcut" }))
        .await;
    assert!(!is_error, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap();
    let key = created["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("tyk_"));
    assert_eq!(created["role"], "spend");
    let id = created["api_key_id"].as_i64().unwrap();

    // 이 키는 실제로 인증되고, 역할은 spend다.
    let user = verifier.verify(&key).await.expect("새 키는 인증된다");
    assert_eq!(user.role, "spend");

    // 목록에는 원문이 없다.
    let (_, text) = h.call(&access, "list_api_keys", json!({})).await;
    assert!(!text.contains(&key), "목록에 키 원문이 나오면 안 된다");
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed["keys"][0]["name"], "iphone-shortcut");
    assert_eq!(listed["keys"][0]["key_prefix"], key[..16]);

    // 이름이 틀리면 폐기하지 않는다.
    let (is_error, text) = h
        .call(&access, "revoke_api_key", json!({ "api_key_id": id, "confirm_name": "다른 이름" }))
        .await;
    assert!(is_error && text.contains("iphone-shortcut"), "{text}");
    assert!(verifier.verify(&key).await.is_some());

    // 맞으면 폐기되고 그 키는 더 인증되지 않는다. 한 번 더 폐기하면 오류.
    let (is_error, text) = h
        .call(&access, "revoke_api_key", json!({ "api_key_id": id, "confirm_name": "iphone-shortcut" }))
        .await;
    assert!(!is_error, "{text}");
    assert!(verifier.verify(&key).await.is_none());
    let (is_error, _) = h
        .call(&access, "revoke_api_key", json!({ "api_key_id": id, "confirm_name": "iphone-shortcut" }))
        .await;
    assert!(is_error);
}

#[tokio::test]
async fn api_key_tool_rejects_bad_names_and_cannot_pick_a_role() {
    let h = harness().await;
    let (access, _) = h.login().await;
    for name in ["  ".to_string(), "가".repeat(51)] {
        let (is_error, _) = h.call(&access, "create_api_key", json!({ "name": name })).await;
        assert!(is_error);
    }
    // role 인자를 보내도 무시되고 spend 키만 만들어진다(admin 키를 MCP로 만들 수 없다).
    let (is_error, text) = h
        .call(&access, "create_api_key", json!({ "name": "sneaky", "role": "admin" }))
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["role"], "spend");
    let admins: i64 = query_scalar("SELECT COUNT(*) FROM api_keys WHERE user_role = 'admin'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(admins, 0);
}

#[tokio::test]
async fn spend_limit_and_rule_tools_change_future_alerts() {
    let h = harness().await;
    let (access, _) = h.login().await;

    // 시드 v2: 새 카테고리와 규칙이 들어 있다. 씨유는 편의점.
    let (_, text) = h.call(&access, "record_spend", json!({ "merchant": "씨유영등포중앙점", "amount": 3000 })).await;
    let first: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(first["category"], "편의점", "{text}");

    // 새 규칙: 이 가맹점은 쇼핑.
    let (is_error, text) = h
        .call(&access, "add_spend_rule", json!({ "keyword": "씨유영등포", "category": "쇼핑" }))
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["previous_category"], Value::Null);
    let (_, text) = h
        .call(&access, "record_spend", json!({ "merchant": "씨유영등포중앙점", "amount": 4000 }))
        .await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["category"], "쇼핑", "더 긴 키워드가 이긴다");

    // 한도 변경: 이전 값을 돌려주고 다음 결제부터 새 한도로 비교한다.
    let (is_error, text) = h
        .call(&access, "set_spend_limit", json!({ "category": "쇼핑", "monthly_limit": 5000 }))
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["previous_limit"], 100_000);
    let (_, text) = h
        .call(&access, "record_spend", json!({ "merchant": "씨유영등포중앙점", "amount": 2000 }))
        .await;
    let over: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(over["month_total"], 6000);
    assert_eq!(over["level"], "over");

    // 한도 없애기.
    let (_, text) = h.call(&access, "set_spend_limit", json!({ "category": "쇼핑" })).await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["monthly_limit"], Value::Null);
    let remaining: i64 = query_scalar("SELECT COUNT(*) FROM spend_limit WHERE category = '쇼핑'")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);

    // 잘못된 입력.
    for args in [
        json!({ "category": "쇼핑", "monthly_limit": 0 }),
        json!({ "category": "  ", "monthly_limit": 1000 }),
    ] {
        let (is_error, _) = h.call(&access, "set_spend_limit", args).await;
        assert!(is_error);
    }
    let (is_error, _) = h.call(&access, "add_spend_rule", json!({ "keyword": "", "category": "쇼핑" })).await;
    assert!(is_error);
}

#[tokio::test]
async fn record_spends_batches_a_screenshot_of_notifications() {
    let h = harness().await;
    let (access, _) = h.login().await;

    // 캡처에 알림 4개: 정상 2건, 같은 가맹점·금액 중복 1건, 잘못된 금액 1건.
    let (is_error, text) = h
        .call(
            &access,
            "record_spends",
            json!({ "items": [
                { "merchant": "GS25 구로지타워", "amount": 3300, "card": "카카오 체크", "spent_at": "2026-12-06 08:12" },
                { "merchant": "우지커피", "amount": 4800, "card": "카카오 체크", "spent_at": "2026-12-06 12:40" },
                { "merchant": "우지커피", "amount": 4800, "card": "카카오 체크", "spent_at": "2026-12-06 12:41" },
                { "merchant": "이상한 가게", "amount": 0 },
            ]}),
        )
        .await;
    assert!(!is_error, "{text}");
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["recorded"], 2);
    assert_eq!(out["duplicates"], 1);
    assert_eq!(out["failed"], 1);
    let results = out["results"].as_array().unwrap();
    assert_eq!(results[0]["category"], "편의점");
    assert_eq!(results[1]["category"], "카페");
    assert_eq!(results[2]["recorded"], false);
    assert_eq!(results[2]["existing"]["merchant"], "우지커피");
    assert!(results[3]["error"].as_str().unwrap().contains("amount"));
    assert_eq!(results[3]["index"], 3);
    let count: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(count, 2, "중복·오류 항목은 저장되지 않는다");

    // 진짜 또 쓴 거라면 force 로 다시 넣을 수 있다.
    let (_, text) = h
        .call(
            &access,
            "record_spends",
            json!({ "items": [{ "merchant": "우지커피", "amount": 4800, "spent_at": "2026-12-06 12:41", "force": true }] }),
        )
        .await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["recorded"], 1);

    // 개수 제한.
    let (is_error, _) = h.call(&access, "record_spends", json!({ "items": [] })).await;
    assert!(is_error);
    let many: Vec<Value> = (0..101).map(|i| json!({ "merchant": format!("가게{i}"), "amount": 1000 })).collect();
    let (is_error, _) = h.call(&access, "record_spends", json!({ "items": many })).await;
    assert!(is_error);
}

#[tokio::test]
async fn record_spends_accepts_a_whole_month_in_one_call() {
    let h = harness().await;
    let (access, _) = h.login().await;
    // 한 달치(100건) 거래내역을 승인 한 번으로 넣는다. 가맹점·금액이 모두 달라 중복으로 걸리지 않는다.
    let items: Vec<Value> = (0..100)
        .map(|i| json!({ "merchant": format!("GS25 {i}호점"), "amount": 1000 + i, "card": "카카오 체크", "spent_at": "2026-12-03 10:00" }))
        .collect();
    let (is_error, text) = h.call(&access, "record_spends", json!({ "items": items })).await;
    assert!(!is_error, "{text}");
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["recorded"], 100);
    assert_eq!(out["failed"], 0);
    let count: i64 = query_scalar("SELECT COUNT(*) FROM spend_log").fetch_one(&h.pool).await.unwrap();
    assert_eq!(count, 100);
}

#[tokio::test]
async fn dashboard_key_tool_creates_a_dashboard_role_key_and_logs_it() {
    use tyange_cms_api::auth::api_key::ApiKeyVerifier;

    let h = harness().await;
    let (access, _) = h.login().await;
    let (is_error, text) = h.call(&access, "create_dashboard_key", json!({ "name": "가족" })).await;
    assert!(!is_error, "{text}");
    let created: Value = serde_json::from_str(&text).unwrap();
    let key = created["key"].as_str().unwrap().to_string();
    assert_eq!(created["role"], "dashboard");
    let user = ApiKeyVerifier::new(h.pool.clone()).verify(&key).await.expect("새 키는 인증된다");
    assert_eq!(user.role, "dashboard");

    let (action, summary): (String, String) =
        sqlx::query_as("SELECT action, summary FROM spend_audit ORDER BY audit_id DESC LIMIT 1")
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(action, "대시보드 키 발급");
    assert!(summary.contains("가족") && !summary.contains(&key), "기록에 키 원문은 없다");
}

#[tokio::test]
async fn set_spend_limit_sets_a_fixed_amount_or_clears_it() {
    let h = harness().await;
    let (access, _) = h.login().await;

    let (is_error, text) = h.call(&access, "set_spend_limit", json!({ "category": "카페", "monthly_limit": 30000 })).await;
    assert!(!is_error, "{text}");
    let (amount,): (i64,) = sqlx::query_as("SELECT monthly_limit FROM spend_limit WHERE category = '카페'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(amount, 30_000);

    // 금액이 범위를 벗어나면 거절하고 값은 그대로.
    for args in [json!({ "category": "카페", "monthly_limit": 0 }), json!({ "category": "카페", "monthly_limit": -5 })] {
        let (is_error, _) = h.call(&access, "set_spend_limit", args).await;
        assert!(is_error);
    }
    let (amount,): (i64,) = sqlx::query_as("SELECT monthly_limit FROM spend_limit WHERE category = '카페'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(amount, 30_000, "거부된 요청은 값을 바꾸지 않는다");

    // 금액을 생략하면 한도를 없앤다.
    let (is_error, _) = h.call(&access, "set_spend_limit", json!({ "category": "카페" })).await;
    assert!(!is_error);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM spend_limit WHERE category = '카페'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn partner_permission_tools_grant_and_revoke_and_log_it() {
    let h = harness().await;
    let (access, _) = h.login().await;
    let granted = |text: &str| -> Vec<String> {
        let out: Value = serde_json::from_str(text).unwrap();
        out["partner_permissions"].as_array().unwrap().iter().filter(|s| s["granted"] == true).map(|s| s["id"].as_str().unwrap().to_string()).collect()
    };

    let (is_error, text) = h.call(&access, "list_partner_permissions", json!({})).await;
    assert!(!is_error, "{text}");
    assert_eq!(granted(&text), vec!["checklist:read", "checklist:approve"], "처음엔 체크리스트 보기·승인만");

    // `calendar`는 캘린더 층 권한 다섯 개 전부
    let (is_error, text) = h.call(&access, "set_partner_permission", json!({ "permission": "calendar", "granted": true })).await;
    assert!(!is_error, "{text}");
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["changed"].as_array().unwrap().len(), 5);
    // 원리금 층만 거둔다
    h.call(&access, "set_partner_permission", json!({ "permission": "calendar:loan", "granted": false })).await;
    // 동작을 빼면 :read
    let (_, text) = h.call(&access, "set_partner_permission", json!({ "permission": "analysis", "granted": true })).await;
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(out["changed"][0]["permission"], "analysis:read");

    let (is_error, _) = h.call(&access, "set_partner_permission", json!({ "permission": "nope", "granted": true })).await;
    assert!(is_error, "모르는 권한은 거절");

    h.call(&access, "set_partner_permission", json!({ "permission": "checklist:approve", "granted": false })).await;
    let (_, text) = h.call(&access, "list_partner_permissions", json!({})).await;
    assert_eq!(granted(&text), vec!["calendar:spend", "calendar:income", "calendar:fixed", "calendar:card", "analysis:read", "checklist:read"]);

    let (action, summary): (String, String) =
        sqlx::query_as("SELECT action, summary FROM spend_audit ORDER BY audit_id DESC LIMIT 1").fetch_one(&h.pool).await.unwrap();
    assert_eq!(action, "파트너 권한 변경");
    assert!(summary.contains("출납 승인") && summary.contains("거둠"));
}

#[tokio::test]
async fn analysis_data_and_report_tools_round_trip() {
    let h = harness().await;
    let (access, _) = h.login().await;
    // 지난 주기(11/10~12/9)에 결제 3건
    for (at, merchant, amount) in [("2026-11-12 10:00", "GS25 강남", 5000), ("2026-11-13 10:00", "GS25 강남", 3000), ("2026-12-01 10:00", "스타벅스", 6000)] {
        let (is_error, text) = h.call(&access, "record_spend", json!({ "merchant": merchant, "amount": amount, "spent_at": at, "force": true })).await;
        assert!(!is_error, "{text}");
    }
    let (is_error, text) = h.call(&access, "get_cycle_analysis_data", json!({ "cycle_start": "2026-11-10", "cycle_end": "2026-12-09" })).await;
    assert!(!is_error, "{text}");
    let data: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(data["totals"]["spent"], 14_000);
    assert_eq!(data["totals"]["recorded"], 14_000);
    assert_eq!(data["totals"]["baseline_estimate"], 0);
    assert_eq!(data["coverage"]["recorded_days"], 28, "첫 결제 기록(11/12)부터 12/9까지");
    assert_eq!(data["totals"]["payments"], 3);
    assert_eq!(data["cycle"]["days"], 30);
    let cats = data["categories"].as_array().unwrap();
    assert_eq!(cats[0]["category"], "편의점");
    assert_eq!(cats[0]["total"], 8_000);
    assert_eq!(data["largest_payments"][0]["amount"], 6_000);
    let unc = data["uncategorized_merchants"].as_array().unwrap();
    assert!(unc.iter().all(|m| m.get("amount").is_none()), "분류 제안용 목록에는 금액이 없다");
    assert_eq!(data["previous_cycles"].as_array().unwrap().len(), 2);

    // 결제 기록이 시작되기 전 구간은 기준 데이터가 채운다(일할 환산).
    sqlx::query("INSERT INTO spend_baseline (period_start, period_end, category, amount, n, source) VALUES ('2026-10-24', '2026-11-24', '의료', 32000, 3, '시험')").execute(&h.pool).await.unwrap();
    let (_, text) = h.call(&access, "get_cycle_analysis_data", json!({ "cycle_start": "2026-11-10", "cycle_end": "2026-12-09" })).await;
    let data: Value = serde_json::from_str(&text).unwrap();
    // 기준 데이터는 결제 기록 첫날(11/12) 전인 10/24~11/11(19일)만 인정하고 그 기간(32일) 중 11/10~11/11(2일)만 이 주기와 겹친다: 32,000 × 2/19 ≈ 3,368
    let est = data["totals"]["baseline_estimate"].as_i64().unwrap();
    assert!((3_300..=3_450).contains(&est), "baseline_estimate = {est}");
    assert_eq!(data["totals"]["spent"], 14_000 + est);
    assert_eq!(data["coverage"]["baseline_days"], 2);

    // 날짜를 하나만 주면 거절
    let (is_error, _) = h.call(&access, "get_cycle_analysis_data", json!({ "cycle_start": "2026-11-10" })).await;
    assert!(is_error);

    let (is_error, text) = h.call(&access, "save_spend_report", json!({ "cycle_start": "2026-11-10", "cycle_end": "2026-12-09", "title": "11/10~12/9 소비 평가", "body": "# 총평\n무난" })).await;
    assert!(!is_error, "{text}");
    let saved: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["replaced"], false);
    let (_, text) = h.call(&access, "save_spend_report", json!({ "cycle_start": "2026-11-10", "cycle_end": "2026-12-09", "title": "수정", "body": "고침" })).await;
    let again: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((again["replaced"].as_bool(), again["report_id"].clone()), (Some(true), saved["report_id"].clone()));
    let (is_error, _) = h.call(&access, "save_spend_report", json!({ "cycle_start": "2026-12-09", "cycle_end": "2026-11-10", "title": "x", "body": "y" })).await;
    assert!(is_error, "시작이 끝보다 뒤면 거절");

    let (_, text) = h.call(&access, "list_spend_reports", json!({})).await;
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(list["reports"].as_array().unwrap().len(), 1);
    assert_eq!(list["reports"][0]["title"], "수정");

    // 추천 예산을 그대로 등록
    let (_, text) = h.call(&access, "get_budget_recommendation", json!({})).await;
    let rec: Value = serde_json::from_str(&text).unwrap();
    assert!(rec["items"].as_array().is_some());
}

#[tokio::test]
async fn sync_tools_set_balance_check_payments_and_reconcile() {
    let h = harness().await;
    let (access, _) = h.login().await;
    let plan = json!({ "cycle_start_day": 10, "allowance_target": 0, "kept": 500_000, "holding": 0, "period_start": "2026-12-10", "period_end": "2027-01-09",
        "balance_at": "2026-12-10T08:00:00+09:00",
        "items": [{ "date": "2026-12-20", "title": "보험", "amount": -60_000, "kind": "expense", "repeat": "monthly", "checklist": true }] });
    crate::spend::set_plan_json(&h.pool, &plan.to_string()).await.unwrap();

    // 지금 남은 돈: dry_run은 비교만, 실제 호출은 바꾸고 이전 값을 돌려준다. 미래 시각·범위 밖 금액은 거절.
    let (is_error, text) = h.call(&access, "set_current_balance", json!({ "amount": 420_000, "counted_at": "2026-12-13 09:00", "dry_run": true })).await;
    assert!(!is_error, "{text}");
    let dry: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((dry["previous_amount"].as_i64(), dry["difference"].as_i64()), (Some(500_000), Some(-80_000)));
    let kept: i64 = query_scalar("SELECT CAST(json_extract(value, '$.kept') AS INTEGER) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(kept, 500_000, "dry_run은 바꾸지 않는다");
    let (is_error, _) = h.call(&access, "set_current_balance", json!({ "amount": 420_000, "counted_at": "2999-01-01 09:00" })).await;
    assert!(is_error);
    let (is_error, _) = h.call(&access, "set_current_balance", json!({ "amount": -1 })).await;
    assert!(is_error);
    let (is_error, text) = h.call(&access, "set_current_balance", json!({ "amount": 420_000, "counted_at": "2026-12-13 09:00" })).await;
    assert!(!is_error, "{text}");
    let kept: i64 = query_scalar("SELECT CAST(json_extract(value, '$.kept') AS INTEGER) FROM spend_meta WHERE key = 'plan'").fetch_one(&h.pool).await.unwrap();
    assert_eq!(kept, 420_000);

    // 납부 확인: 목록 → 확인 → 확인 상태 → 취소. 모르는 key는 거절.
    let (_, text) = h.call(&access, "list_payment_checks", json!({ "from": "2026-12-01", "to": "2026-12-31" })).await;
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(list["payments"][0]["key"], "보험|2026-12-20");
    assert_eq!(list["payments"][0]["confirmed"], false);
    let (is_error, _) = h.call(&access, "check_payment", json!({ "key": "없는|2026-12-20" })).await;
    assert!(is_error);
    let (is_error, text) = h.call(&access, "check_payment", json!({ "key": "보험|2026-12-20" })).await;
    assert!(!is_error, "{text}");
    let (_, text) = h.call(&access, "list_payment_checks", json!({ "from": "2026-12-01", "to": "2026-12-31" })).await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["payments"][0]["confirmed"], true);
    let (_, _) = h.call(&access, "check_payment", json!({ "key": "보험|2026-12-20", "confirmed": false })).await;
    let (_, text) = h.call(&access, "list_payment_checks", json!({ "from": "2026-12-01", "to": "2026-12-31" })).await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["payments"][0]["confirmed"], false);

    // 대조: 기록된 결제는 짝이 되고 없는 줄만 missing
    let (_, _) = h.call(&access, "record_spend", json!({ "merchant": "가 가게", "amount": 3000, "spent_at": "2026-12-12 10:00" })).await;
    let (is_error, text) = h
        .call(&access, "reconcile_spends", json!({ "rows": [
            { "at": "2026-12-12 10:01", "amount": 3000, "merchant": "가 가게" },
            { "at": "2026-12-12 11:00", "amount": 7000, "merchant": "없는 결제" } ] }))
        .await;
    assert!(!is_error, "{text}");
    let r: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(r["matched"], 1);
    assert_eq!(r["missing"][0]["merchant"], "없는 결제");
    let (is_error, _) = h.call(&access, "reconcile_spends", json!({ "rows": [] })).await;
    assert!(is_error);

    // 재량 한 숫자
    let (is_error, text) = h.call(&access, "set_flex_budget", json!({ "flex_budget": 120_000 })).await;
    assert!(!is_error, "{text}");
    assert_eq!(crate::spend::flex_budget(&h.pool).await.unwrap(), Some(120_000));
    let (_, text) = h.call(&access, "set_flex_budget", json!({})).await;
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["previous"], 120_000);
    assert_eq!(crate::spend::flex_budget(&h.pool).await.unwrap(), None);
}
