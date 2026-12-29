//! End-to-end tests: example sources run against a local mock web server.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::extract::Query;
use axum::response::Html;
use axum::routing::get;
use serde_json::json;

use crate::crawler::{Crawler, RunMode, RunRequest};
use crate::registry::Registry;
use crate::{db, script};

fn listing_page(page: u32) -> String {
    let mut items = String::new();
    if page <= 3 {
        for i in 0..4 {
            let n = page * 10 + i;
            let title = if n == 21 {
                format!("Please skip this {n}")
            } else {
                format!("Video {n}")
            };
            items.push_str(&format!(
                r#"<article class="video">
                    <a href="/watch/v{n}" title="{title}"><img data-src="/thumbs/{n}.jpg" src="placeholder.gif"></a>
                    <img src="/thumbs/{n}-frame.jpg">
                    <h3>{title}</h3>
                    <time datetime="2024-0{page}-1{i}T10:00:00Z">some date</time>
                    <span class="duration">{i}:30</span>
                    <span class="by">Uploader {u}</span>
                </article>"#,
                u = i % 2
            ));
        }
    }
    format!("<html><body><main>{items}</main></body></html>")
}

fn peertube(start: usize, count: usize) -> serde_json::Value {
    let total = 7;
    let data: Vec<_> = (start..(start + count).min(total))
        .map(|i| {
            json!({
                "uuid": format!("uuid-{i}"), "name": format!("Peer video {i}"), "duration": 100 + i,
                "publishedAt": format!("2024-05-0{}T12:00:00.000Z", i + 1), "thumbnailPath": format!("/static/thumbnails/{i}.jpg"),
                "views": i * 10, "isLive": i == 3, "channel": { "displayName": "Chan" },
                "url": format!("http://peer/w/uuid-{i}")
            })
        })
        .collect();
    json!({ "total": total, "data": data })
}

fn feed(channel: &str) -> String {
    let mut entries = String::new();
    for i in 0..3 {
        let link = if i == 2 {
            format!("https://www.youtube.com/shorts/{channel}{i}")
        } else {
            format!("https://www.youtube.com/watch?v={channel}{i}")
        };
        entries.push_str(&format!(
            r#"<entry>
  <id>yt:video:{channel}{i}</id>
  <yt:videoId>{channel}{i}</yt:videoId>
  <yt:channelId>{channel}</yt:channelId>
  <title>Feed video {channel} {i}</title>
  <link rel="alternate" href="{link}"/>
  <author><name>Author {channel}</name><uri>https://www.youtube.com/channel/{channel}</uri></author>
  <published>2024-06-0{d}T08:00:00+00:00</published>
  <updated>2024-06-0{d}T08:00:00+00:00</updated>
  <media:group>
   <media:title>Feed video {channel} {i}</media:title>
   <media:thumbnail url="https://i1.ytimg.com/vi/{channel}{i}/hqdefault.jpg" width="480" height="360"/>
   <media:description>Description {i}</media:description>
   <media:community><media:statistics views="{v}"/></media:community>
  </media:group>
 </entry>"#,
            d = i + 1,
            v = i * 100
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/" xmlns="http://www.w3.org/2005/Atom">
 <title>Channel {channel}</title>
 {entries}
</feed>"#
    )
}

async fn mock_server() -> String {
    let app = Router::new()
        .route(
            "/list",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                Html(listing_page(q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1)))
            }),
        )
        .route(
            "/api/v1/videos",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let start = q.get("start").and_then(|p| p.parse().ok()).unwrap_or(0);
                let count = q.get("count").and_then(|p| p.parse().ok()).unwrap_or(5);
                axum::Json(peertube(start, count))
            }),
        )
        .route(
            "/feeds/videos.xml",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                feed(q.get("channel_id").map(|s| s.as_str()).unwrap_or("X"))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

struct Env {
    db: db::Db,
    crawler: Arc<Crawler>,
    registry: Arc<Registry>,
    _dir: PathBuf,
}

async fn setup() -> Env {
    let dir = std::env::temp_dir().join(format!("vd-test-{}-{}", std::process::id(), rand_suffix()));
    let sources = dir.join("sources");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../sources"), &sources);
    let db = db::connect(&dir.join("test.db")).await.unwrap();
    let engine = Arc::new(script::Engine::new().unwrap());
    let registry = Arc::new(Registry::new(engine, sources));
    let reg = registry.clone();
    tokio::task::spawn_blocking(move || reg.reload_all(true))
        .await
        .unwrap()
        .unwrap();
    for e in registry.list() {
        if let Err(err) = &e.loaded {
            panic!("source {} failed to load:\n{err}", e.id);
        }
        db::ensure_source(&db, &e.id).await.unwrap();
        db::set_source_settings(
            &db,
            &e.id,
            &json!({ "page_delay_ms": 0, "max_pages": 10, "stop_after_known_pages": 2 }),
        )
        .await
        .unwrap();
    }
    let crawler = Arc::new(Crawler::new(db.clone(), registry.clone()));
    Env {
        db,
        crawler,
        registry,
        _dir: dir,
    }
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

async fn run(env: &Env, id: &str, mode: RunMode, from_start: bool) -> db::RunRow {
    let (run_id, handle) = env
        .crawler
        .start(
            id,
            RunRequest {
                mode,
                from_start,
                scheduled: false,
            },
        )
        .await
        .expect("run starts");
    handle.await.unwrap();
    db::get_run(&env.db, run_id).await.unwrap().unwrap()
}

async fn videos(env: &Env, source: &str, view: &str) -> db::VideoPage {
    db::list_videos(
        &env.db,
        &db::VideoQuery {
            source: Some(source.into()),
            view: Some(view.into()),
            limit: Some(500),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn html_listing_crawl() {
    let base = mock_server().await;
    let env = setup().await;
    db::set_source_config(
        &env.db,
        "html-listing",
        &json!({
            "start_url": format!("{base}/list?page=1"),
            "page_url_template": format!("{base}/list?page={{page}}"),
            "item_selector": "article.video",
            "link_selector": "a[href]",
            "title_selector": "h3",
            "duration_selector": ".duration",
            "date_format": "%Y-%m-%dT%H:%M:%SZ",
            "id_regex": "/watch/(\\w+)",
            "exclude_keywords": ["skip"],
            "min_duration_seconds": 60
        }),
    )
    .await
    .unwrap();

    // dry run does not persist anything
    let dry = env.crawler.dry_run("html-listing", None).await.unwrap();
    assert!(dry.ok, "dry run failed: {:?} {:?}", dry.error, dry.logs);
    assert_eq!(dry.videos.len(), 4);
    assert_eq!(videos(&env, "html-listing", "all").await.total, 0);

    // manual: exactly one page
    let r = run(&env, "html-listing", RunMode::Manual, true).await;
    assert_eq!(r.status, "success", "{r:?}");
    assert_eq!(r.pages, 1);
    assert_eq!(r.videos_new, 4);

    // update crawl: pages 1..3 have videos, page 4 is empty -> end
    let r = run(&env, "html-listing", RunMode::Update, false).await;
    assert_eq!(r.status, "success", "{r:?}\n{}", r.log);
    assert_eq!(r.videos_new, 8, "{}", r.log);
    assert_eq!(r.stop_reason.as_deref(), Some("no more pages"));

    let all = videos(&env, "html-listing", "all").await;
    assert_eq!(all.total, 12);
    let v = all.items.iter().find(|v| v.external_id == "v12").unwrap();
    assert_eq!(v.title, "Video 12");
    assert_eq!(v.url, format!("{base}/watch/v12"));
    assert_eq!(
        v.thumbnail_url.as_deref(),
        Some(format!("{base}/thumbs/12.jpg").as_str())
    );
    assert_eq!(v.thumbnails, vec![format!("{base}/thumbs/12.jpg")], "first image only");
    assert_eq!(v.duration_seconds, Some(150));
    assert_eq!(v.published_at.as_deref(), Some("2024-01-12T10:00:00Z"));

    // ignored: keyword "skip" (v21) and duration 0:30 < 60s (v10, v20, v30)
    let ignored = videos(&env, "html-listing", "ignored").await;
    let mut ids: Vec<_> = ignored.items.iter().map(|v| v.external_id.clone()).collect();
    ids.sort();
    assert_eq!(ids, vec!["v10", "v20", "v21", "v30"]);
    assert_eq!(videos(&env, "html-listing", "visible").await.total, 8);

    // second update: everything is known -> stops after 2 pages
    let r = run(&env, "html-listing", RunMode::Update, false).await;
    assert_eq!(r.videos_new, 0);
    assert_eq!(r.pages, 2, "{}", r.log);
    assert!(r.stop_reason.unwrap().contains("without new videos"));

    // manual ignore wins over the filter, re-applying filters respects it
    let v21 = ignored.items.iter().find(|v| v.external_id == "v21").unwrap();
    db::set_video_ignored(&env.db, v21.id, false, Some("manual"), None)
        .await
        .unwrap();
    let mut cfg = db::get_source(&env.db, "html-listing")
        .await
        .unwrap()
        .unwrap()
        .config_json();
    cfg["min_duration_seconds"] = json!(0);
    db::set_source_config(&env.db, "html-listing", &cfg).await.unwrap();
    let (checked, newly_ignored, newly_visible) = env.crawler.reapply_filter("html-listing").await.unwrap();
    assert_eq!((checked, newly_ignored, newly_visible), (11, 0, 3));
    assert_eq!(videos(&env, "html-listing", "visible").await.total, 12);

    // review workflow: schedule some, dismiss the rest; statuses survive re-crawls
    let review = videos(&env, "html-listing", "review").await;
    assert_eq!(review.total, 12);
    let ids: Vec<i64> = review.items.iter().map(|v| v.id).collect();
    let (picked, rest) = ids.split_at(2);
    let n = db::set_video_status(&env.db, &[("scheduled", picked), ("dismissed", rest)])
        .await
        .unwrap();
    assert_eq!(n, 12);
    assert_eq!(videos(&env, "html-listing", "review").await.total, 0);
    assert_eq!(videos(&env, "html-listing", "scheduled").await.total, 2);
    assert_eq!(videos(&env, "html-listing", "dismissed").await.total, 10);
    let stats = db::source_stats_one(&env.db, "html-listing").await.unwrap();
    assert_eq!((stats.new, stats.scheduled, stats.dismissed), (0, 2, 10));
    let r = run(&env, "html-listing", RunMode::Update, false).await;
    assert_eq!(r.videos_new, 0, "dismissed/scheduled videos still count as known");
    assert_eq!(videos(&env, "html-listing", "dismissed").await.total, 10);
    // watch later: neither hidden nor downloaded, survives re-crawls, counts as known
    db::set_video_status(&env.db, &[("later", &rest[..2])]).await.unwrap();
    assert_eq!(videos(&env, "html-listing", "later").await.total, 2);
    assert_eq!(videos(&env, "html-listing", "dismissed").await.total, 8);
    let stats = db::source_stats_one(&env.db, "html-listing").await.unwrap();
    assert_eq!((stats.new, stats.scheduled, stats.later, stats.dismissed), (0, 2, 2, 8));
    let r = run(&env, "html-listing", RunMode::Update, false).await;
    assert_eq!(r.videos_new, 0, "watch later videos still count as known");
    assert_eq!(videos(&env, "html-listing", "later").await.total, 2);
    db::set_video_status(&env.db, &[("dismissed", &rest[..2])])
        .await
        .unwrap();
    // restoring hidden videos
    db::set_video_status(&env.db, &[("new", &rest[..3])]).await.unwrap();
    assert_eq!(videos(&env, "html-listing", "review").await.total, 3);

    // backfill continues from the stored cursor
    db::set_source_state(
        &env.db,
        "html-listing",
        None,
        &json!({ "page": 3, "url": format!("{base}/list?page=3") }),
    )
    .await
    .unwrap();
    let r = run(&env, "html-listing", RunMode::Backfill, false).await;
    assert_eq!(r.pages, 2, "{}", r.log);
    assert_eq!(r.stop_reason.as_deref(), Some("no more pages"));
}

async fn recommended(env: &Env, source: &str, recommended: &str) -> Vec<(String, Option<String>)> {
    db::list_videos(
        &env.db,
        &db::VideoQuery {
            source: Some(source.into()),
            view: Some("all".into()),
            recommended: Some(recommended.into()),
            sort: Some("title".into()),
            limit: Some(500),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .items
    .into_iter()
    .map(|v| (v.external_id, v.recommend_group))
    .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multiple_thumbnails() {
    let base = mock_server().await;
    let env = setup().await;
    // thumbnails of v12 after fetching the first page with the given settings
    let crawl = async |selector: &str, all: bool| {
        let config = json!({
            "start_url": format!("{base}/list?page=1"),
            "item_selector": "article.video",
            "id_regex": "/watch/(\\w+)",
            "thumbnail_selector": selector,
            "thumbnail_all": all
        });
        db::set_source_config(&env.db, "html-listing", &config).await.unwrap();
        let r = run(&env, "html-listing", RunMode::Manual, true).await;
        assert_eq!(r.status, "success", "{r:?}\n{}", r.log);
        let page = videos(&env, "html-listing", "all").await;
        let v = page.items.into_iter().find(|v| v.external_id == "v12").unwrap();
        assert_eq!(v.thumbnail_url.as_ref(), v.thumbnails.first());
        assert_eq!(v.script_json()["thumbnails"], json!(v.thumbnails));
        v.thumbnails
    };
    let (main, frame) = (format!("{base}/thumbs/12.jpg"), format!("{base}/thumbs/12-frame.jpg"));

    assert_eq!(crawl("img", true).await, [main.clone(), frame.clone()]);
    // a later crawl replaces them, but keeps the known ones if there are none
    assert_eq!(crawl("article > img", false).await, std::slice::from_ref(&frame));
    assert_eq!(crawl("", true).await, [frame]);
    assert_eq!(crawl("img", false).await, [main]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn html_listing_recommendations() {
    let base = mock_server().await;
    let env = setup().await;
    let mut cfg = json!({
        "start_url": format!("{base}/list?page=1"),
        "page_url_template": format!("{base}/list?page={{page}}"),
        "item_selector": "article.video",
        "title_selector": "h3",
        "author_selector": ".by",
        "id_regex": "/watch/(\\w+)",
        "recommend_title_regexes": ["^video 1\\d$", "SKIP"],
        "recommend_group_by": "uploader"
    });
    db::set_source_config(&env.db, "html-listing", &cfg).await.unwrap();

    let dry = env.crawler.dry_run("html-listing", None).await.unwrap();
    assert!(dry.ok, "dry run failed: {:?} {:?}", dry.error, dry.logs);
    assert_eq!(dry.videos[1]["recommendation"]["group"], "Uploader 1");
    assert_eq!(
        dry.videos[1]["recommendation"]["reason"],
        "title matches \"^video 1\\d$\""
    );

    let r = run(&env, "html-listing", RunMode::Update, true).await;
    assert_eq!(r.status, "success", "{r:?}\n{}", r.log);
    assert_eq!(r.videos_new, 12);

    // grouped by uploader (case-insensitive regexes), groups in order, then the sort order
    let s = |id: &str, g: &str| (id.to_string(), Some(g.to_string()));
    assert_eq!(
        recommended(&env, "html-listing", "only").await,
        vec![
            s("v10", "Uploader 0"),
            s("v12", "Uploader 0"),
            s("v21", "Uploader 1"), // "Please skip this 21"
            s("v11", "Uploader 1"),
            s("v13", "Uploader 1"),
        ]
    );
    assert_eq!(recommended(&env, "html-listing", "exclude").await.len(), 7);
    let v = videos(&env, "html-listing", "all")
        .await
        .items
        .into_iter()
        .find(|v| v.external_id == "v11")
        .unwrap();
    assert!(v.recommended);
    assert_eq!(v.recommend_reason.as_deref(), Some("title matches \"^video 1\\d$\""));

    // changed rules are applied to the whole catalog
    cfg["recommend_title_regexes"] = json!(["video 3"]);
    cfg["recommend_group_by"] = json!("none");
    db::set_source_config(&env.db, "html-listing", &cfg).await.unwrap();
    let (checked, recommended_n, changed) = env.crawler.reapply_recommendations("html-listing").await.unwrap();
    assert_eq!((checked, recommended_n, changed), (12, 4, 9));
    let ids: Vec<_> = recommended(&env, "html-listing", "only").await;
    assert_eq!(
        ids,
        ["v30", "v31", "v32", "v33"]
            .iter()
            .map(|id| (id.to_string(), None))
            .collect::<Vec<_>>()
    );

    // a re-crawl keeps them in sync, too (crawling all pages, although they are known)
    cfg["recommend_title_regexes"] = json!([]);
    db::set_source_config(&env.db, "html-listing", &cfg).await.unwrap();
    db::set_source_settings(
        &env.db,
        "html-listing",
        &json!({ "page_delay_ms": 0, "max_pages": 10, "stop_after_known_pages": 0 }),
    )
    .await
    .unwrap();
    run(&env, "html-listing", RunMode::Update, true).await;
    assert!(recommended(&env, "html-listing", "only").await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peertube_crawl() {
    let base = mock_server().await;
    let env = setup().await;
    db::set_source_config(
        &env.db,
        "peertube",
        &json!({ "instance_url": format!("{base}/"), "page_size": 3 }),
    )
    .await
    .unwrap();
    let r = run(&env, "peertube", RunMode::Update, false).await;
    assert_eq!(r.status, "success", "{r:?}\n{}", r.log);
    assert_eq!(r.pages, 3);
    assert_eq!(r.videos_new, 7);
    assert_eq!(r.videos_ignored, 1);
    let all = videos(&env, "peertube", "all").await;
    let v = all.items.iter().find(|v| v.external_id == "uuid-2").unwrap();
    assert_eq!(
        v.thumbnail_url.as_deref(),
        Some(format!("{base}/static/thumbnails/2.jpg").as_str())
    );
    assert_eq!(v.author.as_deref(), Some("Chan"));
    assert_eq!(v.duration_seconds, Some(102));
    let live = all.items.iter().find(|v| v.external_id == "uuid-3").unwrap();
    assert!(live.ignored);
    assert_eq!(live.ignore_reason.as_deref(), Some("live stream"));
    let src = db::get_source(&env.db, "peertube").await.unwrap().unwrap();
    assert_eq!(src.state_json()["newest_published_at"], "2024-05-07T12:00:00.000Z");
    assert!(src.cursor_json().is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn youtube_feed_crawl() {
    let base = mock_server().await;
    let env = setup().await;
    db::set_source_config(
        &env.db,
        "youtube-feed",
        &json!({
            "channels": ["UCA", "UCB"],
            "feed_url_template": format!("{base}/feeds/videos.xml?channel_id={{channel}}"),
            "exclude_keywords": ["UCB 1"]
        }),
    )
    .await
    .unwrap();
    let r = run(&env, "youtube-feed", RunMode::Update, false).await;
    assert_eq!(r.status, "success", "{r:?}\n{}", r.log);
    assert_eq!(r.pages, 2);
    assert_eq!(r.videos_new, 6);
    let ignored = videos(&env, "youtube-feed", "ignored").await;
    let mut reasons: Vec<_> = ignored
        .items
        .iter()
        .map(|v| v.ignore_reason.clone().unwrap_or_default())
        .collect();
    reasons.sort();
    assert_eq!(reasons, vec!["short", "short", "title contains \"UCB 1\""]);
    let v = videos(&env, "youtube-feed", "all")
        .await
        .items
        .into_iter()
        .find(|v| v.external_id == "UCA1")
        .unwrap();
    assert_eq!(v.url, "https://www.youtube.com/watch?v=UCA1");
    assert_eq!(v.author.as_deref(), Some("Author UCA"));
    assert_eq!(
        v.thumbnail_url.as_deref(),
        Some("https://i1.ytimg.com/vi/UCA1/hqdefault.jpg")
    );
    assert_eq!(v.extra["views"], "100");
    assert_eq!(v.published_at.as_deref(), Some("2024-06-02T08:00:00Z"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn script_errors_are_reported() {
    let env = setup().await;
    let reg = env.registry.clone();
    // invalid scripts are rejected
    let err = tokio::task::spawn_blocking(move || reg.write_script("broken", "pub fn fetch(ctx) { let }"))
        .await
        .unwrap();
    assert!(err.is_err());
    // runtime errors mark the run as failed
    let reg = env.registry.clone();
    tokio::task::spawn_blocking(move || {
        reg.write_script("failing", r#"pub fn fetch(ctx) { Err(`boom on page ${ctx.page}`) }"#)
    })
    .await
    .unwrap()
    .unwrap();
    let r = run(&env, "failing", RunMode::Update, false).await;
    assert_eq!(r.status, "error");
    assert!(r.error.unwrap().contains("boom on page 0"));
    // a second run for the same source cannot start while one is active
    let reg = env.registry.clone();
    tokio::task::spawn_blocking(move || {
        reg.write_script(
            "slow",
            r#"pub fn fetch(ctx) { util::sleep_ms(2000)?; Ok(#{ videos: [], next_cursor: None }) }"#,
        )
    })
    .await
    .unwrap()
    .unwrap();
    let (_, handle) = env
        .crawler
        .start(
            "slow",
            RunRequest {
                mode: RunMode::Update,
                from_start: false,
                scheduled: false,
            },
        )
        .await
        .unwrap();
    let second = env
        .crawler
        .start(
            "slow",
            RunRequest {
                mode: RunMode::Update,
                from_start: false,
                scheduled: false,
            },
        )
        .await;
    assert!(matches!(second, Err(crate::crawler::CrawlError::Busy(_))));
    assert!(env.crawler.cancel("slow"));
    handle.await.unwrap();
    let runs = db::list_runs(&env.db, Some("slow"), 5).await.unwrap();
    assert_eq!(runs[0].status, "cancelled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schema_files_can_be_edited() {
    const CONFIG: &str = "config.schema.json";
    const UI: &str = "config.uischema.json";
    let env = setup().await;
    let reg = env.registry.clone();
    tokio::task::spawn_blocking(move || {
        // editing an existing file is applied right away and keeps the text as written
        assert!(reg.read_schema("html-listing", CONFIG).unwrap().is_some());
        let text = "{\n  \"type\": \"object\",\n  \"properties\": { \"zeta\": { \"type\": \"string\", \"default\": \"z\" }, \"alpha\": { \"type\": \"string\" } }\n}\n";
        let entry = reg.write_schema("html-listing", CONFIG, text).unwrap();
        let meta = &entry.loaded.as_ref().unwrap().meta;
        assert_eq!(meta.default_config, serde_json::json!({ "zeta": "z" }));
        assert_eq!(reg.read_schema("html-listing", CONFIG).unwrap().as_deref(), Some(text));

        // invalid content is rejected and leaves the file alone
        assert!(reg.write_schema("html-listing", CONFIG, "{ nope").is_err_and(|e| e.contains(CONFIG)));
        assert!(reg.write_schema("html-listing", CONFIG, "[]").is_err());
        assert_eq!(reg.read_schema("html-listing", CONFIG).unwrap().as_deref(), Some(text));

        // only the schema files of existing sources are accessible
        for name in ["source.rn", "../html-listing/config.schema.json", "other.json"] {
            assert!(reg.read_schema("html-listing", name).is_err());
            assert!(reg.write_schema("html-listing", name, "{}").is_err());
            assert!(reg.remove_schema("html-listing", name).is_err());
        }
        assert!(reg.write_schema("missing", CONFIG, "{}").is_err());

        // a created file overrides the script's inline schema until it is deleted
        let schema = |reg: &Registry| {
            let e = reg.get("youtube-feed").unwrap();
            e.loaded.as_ref().unwrap().meta.config_schema.clone()
        };
        let inline = schema(&reg);
        assert_eq!(reg.read_schema("youtube-feed", CONFIG).unwrap(), None);
        reg.write_schema("youtube-feed", CONFIG, text).unwrap();
        assert_ne!(schema(&reg), inline);
        reg.remove_schema("youtube-feed", CONFIG).unwrap();
        assert_eq!(schema(&reg), inline);

        // a source whose schema was broken on disk can be repaired
        std::fs::write(reg.dir.join("html-listing").join(UI), "{ nope").unwrap();
        reg.reload_all(true).unwrap();
        assert!(reg.get("html-listing").unwrap().loaded.is_err());
        assert_eq!(reg.read_schema("html-listing", UI).unwrap().as_deref(), Some("{ nope"));
        let entry = reg
            .write_schema("html-listing", UI, r#"{ "type": "VerticalLayout", "elements": [] }"#)
            .unwrap();
        assert!(entry.loaded.is_ok());
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn newest_sorts_by_upload_date() {
    let env = setup().await;
    // the source lists newest first; two uploads share a (date-only) day, one has no date
    let reg = env.registry.clone();
    tokio::task::spawn_blocking(move || {
        reg.write_script(
            "dated",
            r#"pub fn fetch(ctx) {
                Ok(#{ videos: [
                    #{ id: "b-newer-same-day", url: "https://x/b", published_at: "2024-03-02" },
                    #{ id: "a-older-same-day", url: "https://x/a", published_at: "2024-03-02" },
                    #{ id: "undated", url: "https://x/u" },
                    #{ id: "c-old", url: "https://x/c", published_at: "2023-01-01T00:00:00Z" },
                    #{ id: "d-newest", url: "https://x/d", published_at: "2025-01-01T00:00:00Z" },
                ], next_cursor: None })
            }"#,
        )
    })
    .await
    .unwrap()
    .unwrap();
    run(&env, "dated", RunMode::Manual, true).await;
    let order = |sort: &'static str| {
        let db = env.db.clone();
        async move {
            db::list_videos(
                &db,
                &db::VideoQuery {
                    source: Some("dated".into()),
                    view: Some("all".into()),
                    sort: Some(sort.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|v| v.external_id)
            .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        order("published").await,
        ["d-newest", "b-newer-same-day", "a-older-same-day", "c-old", "undated"]
    );
    assert_eq!(
        order("oldest").await,
        ["c-old", "a-older-same-day", "b-newer-same-day", "d-newest", "undated"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn app_settings_round_trip() {
    let env = setup().await;
    let settings = db::get_app_settings(&env.db).await.unwrap();
    assert_eq!(settings, db::AppSettings::default());
    assert_eq!(settings.video_section_size, 250);

    db::set_app_settings(
        &env.db,
        &db::AppSettings {
            video_section_size: 100,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(db::get_app_settings(&env.db).await.unwrap().video_section_size, 100);

    // unknown keys and unreadable values fall back to the defaults
    sqlx::query("INSERT INTO app_settings (key, value, updated_at) VALUES ('obsolete', '1', '')")
        .execute(&env.db)
        .await
        .unwrap();
    assert_eq!(db::get_app_settings(&env.db).await.unwrap().video_section_size, 100);
    sqlx::query("UPDATE app_settings SET value = '\"oops\"' WHERE key = 'video_section_size'")
        .execute(&env.db)
        .await
        .unwrap();
    assert_eq!(db::get_app_settings(&env.db).await.unwrap(), db::AppSettings::default());

    let with = |f: &dyn Fn(&mut db::AppSettings)| {
        let mut s = db::AppSettings::default();
        f(&mut s);
        s.validate()
    };
    assert!(with(&|_| {}).is_ok());
    assert!(with(&|s| s.video_section_size = 5).is_err());
    assert!(with(&|s| s.video_section_size = 100_000).is_err());
    assert!(with(&|s| s.download_concurrency = 0).is_err());
    assert!(with(&|s| s.download_concurrency = 9).is_err());
    assert!(with(&|s| s.download_max_attempts = 0).is_err());
    assert!(with(&|s| s.download_output_template = " ".into()).is_err());
    assert!(with(&|s| s.download_output_template = "/etc/%(id)s.%(ext)s".into()).is_err());
    assert!(with(&|s| s.download_output_template = "{source}/../%(id)s.%(ext)s".into()).is_err());
    assert!(with(&|s| s.download_output_template = "%(uploader)s/%(id)s.%(ext)s".into()).is_ok());
}

// ---------------------------------------------------------------------------
// download queue (with a fake yt-dlp)
// ---------------------------------------------------------------------------

/// A stand-in for yt-dlp: writes the file below `--paths` and prints the lines the
/// worker parses. URLs containing `fail` fail, URLs containing `slow` take a while.
const FAKE_YTDLP: &str = r#"#!/bin/sh
dir=""; prev=""; url=""
for a in "$@"; do
  if [ "$prev" = "--paths" ]; then dir="$a"; fi
  prev="$a"; url="$a"
done
echo "$@" >> "$dir/../args.log"
case "$url" in
  *fail*) echo "WARNING: [generic] Falling back on generic information extractor" >&2
          echo "ERROR: Unsupported URL: $url" >&2; exit 1 ;;
  *slow*) echo "VDPROG 10 1000 NA 5.0 99"; sleep 30 ;;
esac
echo "VDPROG 500 NA 1000 250.5 2"
echo "VDPROG 1000 1000 NA 300 0"
mkdir -p "$dir/src"
printf 'video-bytes' > "$dir/src/$(basename "$url").mp4"
echo "VDFILE $dir/src/$(basename "$url").mp4"
"#;

async fn downloader(env: &Env) -> (Arc<crate::downloads::Downloader>, PathBuf) {
    let dir = env._dir.join("dl");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("fake-yt-dlp");
    std::fs::write(&exe, FAKE_YTDLP).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let d = Arc::new(crate::downloads::Downloader::new(
        env.db.clone(),
        env.registry.clone(),
        crate::downloads::DownloaderConfig {
            ytdlp: exe,
            download_dir: dir.join("files"),
            cookies_dir: dir.join("cookies"),
        },
    ));
    (d, dir)
}

async fn insert_video(env: &Env, external_id: &str, url: &str) -> i64 {
    let now = crate::timeutil::now_str();
    sqlx::query(
        "INSERT INTO videos (source_id, external_id, url, title, first_seen_at, last_seen_at)
         VALUES ('html-listing', ?, ?, ?, ?, ?)",
    )
    .bind(external_id)
    .bind(url)
    .bind(format!("Video {external_id}"))
    .bind(&now)
    .bind(&now)
    .execute(&env.db)
    .await
    .unwrap()
    .last_insert_rowid()
}

/// Ticks the queue until no job is queued for now or running any more.
async fn drain(d: &Arc<crate::downloads::Downloader>, env: &Env) {
    for _ in 0..200 {
        d.tick().await.unwrap();
        let busy: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM downloads WHERE status = 'downloading' OR (status = 'queued' AND next_attempt_at IS NULL)",
        )
        .fetch_one(&env.db)
        .await
        .unwrap();
        if busy == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("download queue did not settle");
}

async fn job_of(env: &Env, video_id: i64) -> crate::downloads::DownloadItem {
    let id: i64 = sqlx::query_scalar("SELECT id FROM downloads WHERE video_id = ?")
        .bind(video_id)
        .fetch_one(&env.db)
        .await
        .unwrap();
    crate::downloads::get(&env.db, id).await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn download_queue_downloads_scheduled_videos_and_retries_failures() {
    let env = setup().await;
    let (d, dir) = downloader(&env).await;
    let ok = insert_video(&env, "ok", "http://site.test/videos/ok").await;
    let bad = insert_video(&env, "bad", "http://site.test/videos/fail").await;
    let unscheduled = insert_video(&env, "other", "http://site.test/videos/other").await;
    db::set_app_settings(
        &env.db,
        &db::AppSettings {
            download_concurrency: 2,
            download_max_attempts: 2,
            download_format: "bv*+ba/b".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    db::set_video_status(&env.db, &[("scheduled", &[ok, bad])])
        .await
        .unwrap();
    d.set_cookies("html-listing", Some(".site.test	TRUE	/	FALSE	0	sid	secret"))
        .await
        .unwrap();
    drain(&d, &env).await;

    let done = job_of(&env, ok).await;
    assert_eq!(done.status, "done", "{done:?}");
    let file = done.file_path.clone().unwrap();
    assert!(file.ends_with("files/src/ok.mp4"), "{file}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "video-bytes");
    assert_eq!(done.total_bytes, Some(11), "size of the written file");
    assert_eq!(done.attempts, 1);
    assert!(done.log.contains("VDFILE"));

    // first failure: back in the queue with a retry time and the yt-dlp error
    let failed = job_of(&env, bad).await;
    assert_eq!(failed.status, "queued");
    assert_eq!(failed.attempts, 1);
    assert!(failed.next_attempt_at.is_some());
    assert_eq!(
        failed.error.as_deref(),
        Some("Unsupported URL: http://site.test/videos/fail")
    );

    // the retry time is reached: second failure uses up the attempts
    sqlx::query("UPDATE downloads SET next_attempt_at = '2000-01-01T00:00:00Z' WHERE id = ?")
        .bind(failed.id)
        .execute(&env.db)
        .await
        .unwrap();
    drain(&d, &env).await;
    let failed = job_of(&env, bad).await;
    assert_eq!((failed.status.as_str(), failed.attempts), ("failed", 2));

    // only scheduled videos get jobs
    let none: Option<i64> = sqlx::query_scalar("SELECT id FROM downloads WHERE video_id = ?")
        .bind(unscheduled)
        .fetch_optional(&env.db)
        .await
        .unwrap();
    assert!(none.is_none());

    // the job status shows up on the video
    assert_eq!(
        db::get_video(&env.db, ok)
            .await
            .unwrap()
            .unwrap()
            .download_status
            .as_deref(),
        Some("done")
    );

    // yt-dlp got the format, the source's cookies and the output template
    let args = std::fs::read_to_string(dir.join("args.log")).unwrap();
    assert!(args.contains("--format bv*+ba/b"), "{args}");
    assert!(args.contains("--cookies"), "{args}");
    assert!(
        args.contains("--output html-listing/%(title).150B [%(id)s].%(ext)s"),
        "{args}"
    );
    let cookies = std::fs::read_to_string(dir.join("cookies/html-listing.txt")).unwrap();
    assert!(cookies.starts_with("# Netscape HTTP Cookie File\n"));

    // manual retry resets the attempts
    assert!(crate::downloads::retry(&env.db, failed.id).await.unwrap());
    let page = crate::downloads::list(&env.db, &Default::default()).await.unwrap();
    assert_eq!((page.total, page.counts.queued, page.counts.done), (1, 1, 1));
    assert_eq!(page.items[0].attempts, 0);

    // unscheduling (back to review or to watch later) drops waiting jobs but keeps finished ones
    db::set_video_status(&env.db, &[("new", &[ok]), ("later", &[bad])])
        .await
        .unwrap();
    d.tick().await.unwrap();
    let c = crate::downloads::counts(&env.db).await.unwrap();
    assert_eq!((c.queued, c.failed, c.done), (0, 0, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn download_can_be_cancelled_and_stops_when_unscheduled() {
    let env = setup().await;
    let (d, _dir) = downloader(&env).await;
    let a = insert_video(&env, "slow-a", "http://site.test/videos/slow-a").await;
    let b = insert_video(&env, "slow-b", "http://site.test/videos/slow-b").await;
    db::set_video_status(&env.db, &[("scheduled", &[a, b])]).await.unwrap();

    // concurrency 1: one job runs, the other waits
    d.tick().await.unwrap();
    let (ja, jb) = (job_of(&env, a).await, job_of(&env, b).await);
    assert_eq!((ja.status.as_str(), jb.status.as_str()), ("downloading", "queued"));

    // cancelling a queued job takes it out of the queue for good
    assert!(d.cancel(jb.id).await.unwrap());
    let jb = job_of(&env, b).await;
    assert_eq!((jb.status.as_str(), jb.error.as_deref()), ("failed", Some("cancelled")));

    // unscheduling the running video kills yt-dlp; the job is dropped afterwards
    db::set_video_status(&env.db, &[("new", &[a])]).await.unwrap();
    d.tick().await.unwrap();
    for _ in 0..100 {
        if job_of(&env, a).await.status != "downloading" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let ja = job_of(&env, a).await;
    assert_eq!(ja.status, "failed");
    assert_eq!(ja.error.as_deref(), Some("video is no longer scheduled for download"));
    d.tick().await.unwrap();
    let gone: Option<i64> = sqlx::query_scalar("SELECT id FROM downloads WHERE video_id = ?")
        .bind(a)
        .fetch_optional(&env.db)
        .await
        .unwrap();
    assert!(gone.is_none());
}

// ---------------------------------------------------------------------------
// renaming a source
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_moves_everything_to_the_new_id() {
    use crate::rename::{RenameError, Services, rename_source};

    let base = mock_server().await;
    let env = setup().await;
    db::set_source_config(
        &env.db,
        "html-listing",
        &json!({
            "start_url": format!("{base}/list?page=1"),
            "item_selector": "article.video",
            "link_selector": "a[href]",
            "title_selector": "h3",
            "id_regex": "/watch/(\\w+)"
        }),
    )
    .await
    .unwrap();
    let (d, dir) = downloader(&env).await;
    let thumbs_dir = env._dir.join("thumbs");
    std::fs::create_dir_all(thumbs_dir.join("html-listing")).unwrap();
    std::fs::write(thumbs_dir.join("html-listing/0123"), "img").unwrap();
    let thumbs = crate::thumbs::ThumbnailProxy::new(Some(thumbs_dir.clone())).unwrap();
    let services = Services {
        db: &env.db,
        registry: &env.registry,
        crawler: &env.crawler,
        downloader: &d,
        thumbs: Some(&thumbs),
    };

    let first = run(&env, "html-listing", RunMode::Manual, true).await;
    assert_eq!(first.status, "success", "{:?}", first.error);
    let ok = insert_video(&env, "ok", "http://site.test/videos/ok").await;
    let slow = insert_video(&env, "slow", "http://site.test/videos/slow").await;
    d.set_cookies("html-listing", Some(".site.test	TRUE	/	FALSE	0	sid	secret"))
        .await
        .unwrap();

    // a running download blocks the rename
    db::set_video_status(&env.db, &[("scheduled", &[slow])]).await.unwrap();
    d.tick().await.unwrap();
    assert_eq!(job_of(&env, slow).await.status, "downloading");
    let err = rename_source(&services, "html-listing", "my-listing")
        .await
        .unwrap_err();
    assert!(matches!(err, RenameError::Conflict(_)), "{err}");
    assert!(env.registry.get("html-listing").is_some());
    d.cancel(job_of(&env, slow).await.id).await.unwrap();
    db::set_video_status(&env.db, &[("new", &[slow])]).await.unwrap();

    // a finished download in the source's download folder
    db::set_video_status(&env.db, &[("scheduled", &[ok])]).await.unwrap();
    drain(&d, &env).await;
    let job = job_of(&env, ok).await;
    let old_file = dir.join("files/html-listing/ok.mp4");
    std::fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    std::fs::rename(job.file_path.unwrap(), &old_file).unwrap();
    sqlx::query("UPDATE downloads SET file_path = ? WHERE id = ?")
        .bind(old_file.to_string_lossy())
        .bind(job.id)
        .execute(&env.db)
        .await
        .unwrap();

    // invalid or taken ids are refused
    for (new, conflict) in [("Bad Id", false), ("html-listing", false), ("peertube", true)] {
        let err = rename_source(&services, "html-listing", new).await.unwrap_err();
        assert_eq!(matches!(err, RenameError::Conflict(_)), conflict, "{new}: {err}");
    }
    assert!(matches!(
        rename_source(&services, "nope", "other").await.unwrap_err(),
        RenameError::NotFound(_)
    ));

    let before = videos(&env, "html-listing", "all").await.total;
    let result = rename_source(&services, "html-listing", "my-listing").await.unwrap();
    assert_eq!(result.moved_files, 1);

    // script, settings, videos and runs
    assert!(env.registry.get("html-listing").is_none());
    assert!(env.registry.get("my-listing").unwrap().loaded.is_ok());
    assert!(db::get_source(&env.db, "html-listing").await.unwrap().is_none());
    let row = db::get_source(&env.db, "my-listing").await.unwrap().unwrap();
    assert_eq!(row.settings_json()["max_pages"], 10);
    assert_eq!(videos(&env, "my-listing", "all").await.total, before);
    assert_eq!(videos(&env, "html-listing", "all").await.total, 0);
    assert_eq!(
        db::get_run(&env.db, first.id).await.unwrap().unwrap().source_id,
        "my-listing"
    );
    assert_eq!(db::get_video(&env.db, ok).await.unwrap().unwrap().status, "scheduled");

    // cookies, thumbnails and downloaded files
    assert!(!dir.join("cookies/html-listing.txt").exists());
    assert!(dir.join("cookies/my-listing.txt").exists());
    assert!(thumbs_dir.join("my-listing/0123").exists());
    assert!(!thumbs_dir.join("html-listing").exists());
    let new_file = dir.join("files/my-listing/ok.mp4");
    assert!(!old_file.exists());
    assert_eq!(std::fs::read_to_string(&new_file).unwrap(), "video-bytes");
    assert_eq!(
        job_of(&env, ok).await.file_path.as_deref(),
        Some(new_file.to_string_lossy().as_ref())
    );

    // the renamed source crawls under its new id
    let again = run(&env, "my-listing", RunMode::Manual, true).await;
    assert_eq!(again.status, "success", "{:?}", again.error);
    assert_eq!(videos(&env, "my-listing", "all").await.total, before);
}

// ---------------------------------------------------------------------------
// watching videos through the server
// ---------------------------------------------------------------------------

/// A video site that only answers requests with its referer and session cookie.
async fn stream_site() -> (String, Vec<u8>, Arc<std::sync::Mutex<Vec<String>>>) {
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    let file: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    let ranges = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (data, log) = (file.clone(), ranges.clone());
    let video = move |headers: HeaderMap| {
        let (data, log) = (data.clone(), log.clone());
        async move {
            let get = |n: &str| {
                headers
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string()
            };
            if get("referer") != "https://site/watch" || get("cookie") != "sid=abc" {
                return StatusCode::FORBIDDEN.into_response();
            }
            let range = get("range");
            log.lock().unwrap().push(range.clone());
            let Some((a, b)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else {
                return ([("content-type", "text/html")], data).into_response();
            };
            let a: usize = a.parse().unwrap();
            let b = b.parse().unwrap_or(usize::MAX).min(data.len() - 1);
            let content_range = format!("bytes {a}-{b}/{}", data.len());
            (
                StatusCode::PARTIAL_CONTENT,
                [
                    ("content-type", "video/mp4".to_string()),
                    ("content-range", content_range),
                ],
                data[a..=b].to_vec(),
            )
                .into_response()
        }
    };
    let app = axum::Router::new()
        .route("/video.mp4", axum::routing::get(video.clone()))
        .route("/seg/1.ts", axum::routing::get(video))
        .route(
            "/hls/master.m3u8",
            axum::routing::get(|| async { "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\n720.m3u8\n" }),
        )
        .route(
            "/hls/720.m3u8",
            axum::routing::get(|| async { "#EXTM3U\n#EXTINF:4,\n../seg/1.ts\n#EXT-X-ENDLIST\n" }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, file, ranges)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn videos_are_streamed_without_downloading_them() {
    let env = setup().await;
    let (site, file, ranges) = stream_site().await;
    let (d, dir) = downloader(&env).await;
    let format = |v: serde_json::Value| {
        let mut f = json!({
            "http_headers": { "Referer": "https://site/watch" },
            "cookies": "sid=abc; Domain=127.0.0.1; Path=/",
        });
        f.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        f
    };
    let info = json!({ "formats": [
        format(json!({ "url": format!("{site}/video.mp4"), "protocol": "http", "ext": "mp4", "height": 480 })),
        format(json!({ "url": format!("{site}/video.mp4?chunked"), "protocol": "http", "ext": "mp4", "height": 360,
                       "downloader_options": { "http_chunk_size": 300 } })),
        format(json!({ "url": format!("{site}/hls/720.m3u8"), "manifest_url": format!("{site}/hls/master.m3u8"),
                       "protocol": "m3u8_native", "ext": "mp4", "height": 720 })),
    ]});
    std::fs::write(dir.join("info.json"), info.to_string()).unwrap();
    std::fs::write(
        dir.join("fake-yt-dlp"),
        format!(
            "#!/bin/sh\necho \"$@\" >> '{0}/args.log'\ncase \"$*\" in *fail*) echo 'ERROR: gone' >&2; exit 1;; esac\n\
             echo '[info] noise'\ncat '{0}/info.json'\n",
            dir.display()
        ),
    )
    .unwrap();

    let streams = Arc::new(crate::stream::Streams::new(d.clone()));
    let app = crate::api::router(Arc::new(crate::api::AppState {
        db: env.db.clone(),
        registry: env.registry.clone(),
        crawler: env.crawler.clone(),
        thumbs: Arc::new(crate::thumbs::ThumbnailProxy::new(None).unwrap()),
        downloader: d.clone(),
        streams,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::new();

    let id = insert_video(&env, "s1", "https://site/watch/1").await;
    let open = |id: i64, refresh: bool| {
        let req = http
            .post(format!("{api}/api/videos/{id}/stream"))
            .json(&json!({ "refresh": refresh }));
        async move { req.send().await.unwrap() }
    };
    // opened twice at the same time (and once more): yt-dlp runs once
    let (a, b) = tokio::join!(open(id, false), open(id, false));
    let a: serde_json::Value = a.json().await.unwrap();
    assert_eq!(a, b.json::<serde_json::Value>().await.unwrap());
    assert_eq!(a, open(id, false).await.json::<serde_json::Value>().await.unwrap());
    let runs = || std::fs::read_to_string(dir.join("args.log")).unwrap().lines().count();
    assert_eq!(runs(), 1);
    let labels: Vec<_> = a["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["label"].clone())
        .collect();
    assert_eq!(labels, ["Adaptive (up to 720p)", "480p", "360p"]);
    let url = |i: usize| format!("{api}{}", a["streams"][i]["url"].as_str().unwrap());

    let get = |url: String, range: Option<&'static str>| {
        let mut req = http.get(url);
        if let Some(r) = range {
            req = req.header("range", r);
        }
        async move {
            let r = req.send().await.unwrap();
            let header = |n: &str| {
                r.headers()
                    .get(n)
                    .map(|v| v.to_str().unwrap().to_string())
                    .unwrap_or_default()
            };
            let (status, ty, range, len) = (
                r.status().as_u16(),
                header("content-type"),
                header("content-range"),
                header("content-length"),
            );
            (status, ty, range, len, r.bytes().await.unwrap().to_vec())
        }
    };

    // single file: whole (an upstream "web page" is never served as one) and a part of it
    let r = get(url(1), None).await;
    assert_eq!((r.0, r.1.as_str(), &r.4), (200, "video/mp4", &file));
    let r = get(url(1), Some("bytes=10-19")).await;
    assert_eq!((r.0, r.2.as_str(), &r.4[..]), (206, "bytes 10-19/1000", &file[10..20]));

    // requested from the site in pieces, answered in one
    ranges.lock().unwrap().clear();
    let r = get(url(2), Some("bytes=100-")).await;
    assert_eq!((r.0, r.2.as_str(), r.3.as_str()), (206, "bytes 100-999/1000", "900"));
    assert_eq!(r.4, file[100..]);
    assert_eq!(
        *ranges.lock().unwrap(),
        ["bytes=100-399", "bytes=400-699", "bytes=700-999"]
    );
    let r = get(url(2), None).await;
    assert_eq!((r.0, r.3.as_str(), &r.4), (200, "1000", &file));

    // HLS: playlists refer to the proxy only
    let next = |from: &str, body: &[u8]| {
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(!text.contains("127.0.0.1"), "{text}");
        let line = text.lines().find(|l| !l.starts_with('#')).unwrap().to_string();
        format!("{}/{line}", from.rsplit_once('/').unwrap().0)
    };
    let master = get(url(0), None).await;
    assert_eq!(master.1, "application/vnd.apple.mpegurl");
    let media_url = next(&url(0), &master.4);
    let segment_url = next(&media_url, &get(media_url.clone(), None).await.4);
    let r = get(segment_url, None).await;
    assert_eq!((r.0, r.1.as_str(), &r.4), (200, "video/mp2t", &file));

    // errors
    let r = get(format!("{}9", url(1)), None).await;
    assert_eq!(r.0, 404);
    assert_eq!(get(format!("{api}/api/stream/nope/0"), None).await.0, 404);
    let failing = insert_video(&env, "s2", "https://site/fail").await;
    let r = open(failing, false).await;
    assert_eq!(r.status().as_u16(), 502);
    assert_eq!(r.json::<serde_json::Value>().await.unwrap()["error"], "gone");

    // refreshing asks yt-dlp again, and the old URLs keep working
    let before = runs();
    let c: serde_json::Value = open(id, true).await.json().await.unwrap();
    assert_eq!(runs(), before + 1);
    assert_ne!(a, c);
    assert_eq!(get(url(1), None).await.0, 200);

    // watching is not downloading
    d.tick().await.unwrap();
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM downloads")
        .fetch_one(&env.db)
        .await
        .unwrap();
    assert_eq!(jobs, 0);
    assert_eq!(db::get_video(&env.db, id).await.unwrap().unwrap().status, "new");
    assert!(!dir.join("files").exists());
}
