//! tyange-blog RSS(`GET /blog/rss.xml`). 블로그는 정적 사이트라 빌드할 때 만든 RSS는 글을 올려도 바뀌지 않아서,
//! 요청 때마다 DB에서 만드는 이 엔드포인트로 옮겼다. 서버 nginx가 `blog.tyange.com/rss.xml`을 여기로 넘긴다.
//!
//! 블로그 목록과 같은 글만 싣는다: draft 제외, 숨김 태그(`BLOG_HIDDEN_TAGS`)가 달린 글 제외.
//! 숨김 태그 목록은 tyange-blog `shared/constants/hidden-tags.ts`와 같아야 한다 — 함께 고친다.

use std::sync::Arc;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use poem::{handler, http::StatusCode, web::Data, IntoResponse, Response};
use sqlx::{QueryBuilder, Row, SqlitePool};

use crate::models::AppState;

pub const BLOG_HIDDEN_TAGS: &[&str] = &["lovelog"];
const SITE_URL: &str = "https://blog.tyange.com";
const MAX_ITEMS: i64 = 50;

#[derive(Debug, PartialEq)]
struct FeedItem {
    post_id: String,
    title: String,
    description: String,
    published_at: String,
    tags: Vec<String>,
}

#[handler]
pub async fn blog_rss(data: Data<&Arc<AppState>>) -> Response {
    match feed_items(&data.db).await {
        Ok(items) => Response::builder()
            .content_type("application/rss+xml; charset=utf-8")
            .header("Cache-Control", "public, max-age=300")
            .body(render(&items)),
        Err(err) => {
            eprintln!("blog rss: {err}");
            (StatusCode::INTERNAL_SERVER_ERROR, "RSS feed generation failed").into_response()
        }
    }
}

async fn feed_items(db: &SqlitePool) -> Result<Vec<FeedItem>, sqlx::Error> {
    let mut builder = QueryBuilder::new(
        r#"
        SELECT p.post_id, IFNULL(p.title, '') AS title, IFNULL(p.description, '') AS description,
               IFNULL(p.published_at, '') AS published_at,
               IFNULL(GROUP_CONCAT(t.name, char(31)), '') AS tags
        FROM posts p
        LEFT JOIN post_tags pt ON p.post_id = pt.post_id
        LEFT JOIN tags t ON pt.tag_id = t.tag_id
        WHERE p.status != 'draft'
          AND NOT EXISTS (
            SELECT 1 FROM post_tags hpt JOIN tags ht ON hpt.tag_id = ht.tag_id
            WHERE hpt.post_id = p.post_id AND ht.name IN (
        "#,
    );
    let mut names = builder.separated(", ");
    for tag in BLOG_HIDDEN_TAGS {
        names.push_bind(*tag);
    }
    builder.push(
        "))
        GROUP BY p.post_id
        ORDER BY p.published_at DESC, p.created_at DESC
        LIMIT ",
    );
    builder.push_bind(MAX_ITEMS);

    let rows = builder.build().fetch_all(db).await?;
    Ok(rows
        .iter()
        .map(|row| {
            let tags: String = row.get("tags");
            FeedItem {
                post_id: row.get("post_id"),
                title: row.get("title"),
                description: row.get("description"),
                published_at: row.get("published_at"),
                tags: tags
                    .split('\u{1f}')
                    .filter(|t| !t.is_empty())
                    .map(str::to_string)
                    .collect(),
            }
        })
        .collect())
}

fn render(items: &[FeedItem]) -> String {
    let mut xml = String::from(concat!(
        r#"<?xml version="1.0" encoding="utf-8"?>"#,
        "\n",
        r#"<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom">"#,
        "\n<channel>\n",
        "<title>Tyange&apos;s Blog</title>\n",
        "<link>https://blog.tyange.com/</link>\n",
        "<description>tyange의 블로그</description>\n",
        "<language>ko</language>\n",
        r#"<atom:link href="https://blog.tyange.com/rss.xml" rel="self" type="application/rss+xml"/>"#,
        "\n",
    ));
    if let Some(date) = items.first().and_then(|i| pub_date(&i.published_at)) {
        xml.push_str(&format!("<lastBuildDate>{date}</lastBuildDate>\n"));
    }
    for item in items {
        let link = format!("{SITE_URL}/post/{}", item.post_id);
        xml.push_str("<item>\n");
        xml.push_str(&format!("<title>{}</title>\n", escape(&item.title)));
        xml.push_str(&format!("<link>{}</link>\n", escape(&link)));
        xml.push_str(&format!(
            "<guid isPermaLink=\"false\">{}</guid>\n",
            escape(&item.post_id)
        ));
        if !item.description.is_empty() {
            xml.push_str(&format!(
                "<description>{}</description>\n",
                escape(&item.description)
            ));
        }
        if let Some(date) = pub_date(&item.published_at) {
            xml.push_str(&format!("<pubDate>{date}</pubDate>\n"));
        }
        for tag in &item.tags {
            xml.push_str(&format!("<category>{}</category>\n", escape(tag)));
        }
        xml.push_str("</item>\n");
    }
    xml.push_str("</channel>\n</rss>\n");
    xml
}

/// `2026-11-30`(날짜만 저장된다)을 한국 시각 자정의 RFC 2822로. 사이트맵과 같은 기준이다.
fn pub_date(published_at: &str) -> Option<String> {
    let date = NaiveDate::parse_from_str(published_at.get(..10)?, "%Y-%m-%d").ok()?;
    let kst = FixedOffset::east_opt(9 * 60 * 60)?;
    let midnight = kst
        .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
        .single()?;
    Some(midnight.to_rfc2822())
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0에서 쓸 수 없는 제어 문자는 버린다(탭·줄바꿈은 둔다).
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use poem::{get, test::TestClient, EndpointExt, Route};
    use sqlx::{query, sqlite::SqlitePoolOptions};

    use super::*;
    use crate::db::init_db;

    async fn pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        init_db(&pool).await.unwrap();
        pool
    }

    async fn insert_post(pool: &SqlitePool, id: &str, title: &str, date: &str, status: &str, tags: &[&str]) {
        query(
            "INSERT INTO posts (post_id, title, description, published_at, content, writer_id, status)
             VALUES (?, ?, ?, ?, '본문', 'admin', ?)",
        )
        .bind(id)
        .bind(title)
        .bind(format!("{title} 설명"))
        .bind(date)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
        for tag in tags {
            query("INSERT OR IGNORE INTO tags (name, category) VALUES (?, 'general')")
                .bind(tag)
                .execute(pool)
                .await
                .unwrap();
            query("INSERT INTO post_tags (post_id, tag_id) SELECT ?, tag_id FROM tags WHERE name = ?")
                .bind(id)
                .bind(tag)
                .execute(pool)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn lists_only_visible_published_posts_newest_first() {
        let pool = pool().await;
        insert_post(&pool, "old", "옛 글", "2026-01-01", "published", &["rust"]).await;
        insert_post(&pool, "new", "새 글", "2026-11-30", "published", &["rust", "nuxt"]).await;
        insert_post(&pool, "draft", "초안", "2026-11-30", "draft", &[]).await;
        insert_post(&pool, "love", "숨김", "2026-11-30", "published", &["lovelog", "rust"]).await;

        let items = feed_items(&pool).await.unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.post_id.as_str()).collect();
        assert_eq!(ids, ["new", "old"]);
        let mut tags = items[0].tags.clone();
        tags.sort();
        assert_eq!(tags, ["nuxt", "rust"]);
    }

    #[tokio::test]
    async fn serves_rss_xml() {
        let pool = pool().await;
        insert_post(&pool, "p1", "A & <B>", "2026-11-30", "published", &["rust"]).await;
        let state = Arc::new(AppState::new(pool));
        let cli = TestClient::new(Route::new().at("/blog/rss.xml", get(blog_rss)).data(state));

        let response = cli.get("/blog/rss.xml").send().await;
        response.assert_status_is_ok();
        response.assert_content_type("application/rss+xml; charset=utf-8");
        let body = response.0.into_body().into_string().await.unwrap();
        assert!(body.contains("<title>A &amp; &lt;B&gt;</title>"), "{body}");
        assert!(body.contains("<link>https://blog.tyange.com/post/p1</link>"));
        assert!(body.contains("<pubDate>Mon, 30 Nov 2026 00:00:00 +0900</pubDate>"), "{body}");
        assert!(body.contains("<category>rust</category>"));
    }

    #[test]
    fn escapes_and_drops_invalid_control_chars() {
        assert_eq!(escape("a\u{1}b\n'\""), "ab\n&apos;&quot;");
        assert_eq!(pub_date("잘못된 값"), None);
    }
}
