//! Commande `crawl` de bout en bout, contre un serveur simulé.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use observatory::collect::http::{HttpClient, HttpConfig};
use observatory::config::{CollectionStrategy, Config, SourceConfig};
use observatory::pipeline::classify::Classifier;
use observatory::pipeline::crawl::{
    self, CrawlReport, ProcessOptions, RunStatus, Selection, SourceStatus, Trigger,
};
use observatory::store;
use rusqlite::Connection;
use wiremock::matchers::{header, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const STARTED: &str = "2026-12-04T05:17:00Z";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/sources/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn config_with(server: &MockServer) -> Config {
    let mut config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    config.settings.http.per_host_delay_ms = 0;
    config.settings.http.retry_base_ms = 1;
    config.settings.http.max_retries = 1;
    let template = config.sources[0].clone();
    let source = |id: &str, route: &str, enabled: bool| SourceConfig {
        id: id.into(),
        enabled,
        update_frequency: "1d".into(),
        collection: CollectionStrategy::Feed {
            url: format!("{}{route}", server.uri()),
            include_url_prefix: None,
            keywords: vec![],
        },
        ..template.clone()
    };
    config.sources = vec![
        source("healthy", "/feed.xml", true),
        source("broken", "/missing.xml", true),
        source("disabled", "/feed.xml", false),
    ];
    config
}

async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path("/feed.xml"))
        .and(header("if-none-match", "\"e1\""))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(path("/feed.xml"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .set_body_string(fixture("simon-willison.atom.xml")),
        )
        .mount(&server)
        .await;
    Mock::given(path("/missing.xml"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    server
}

fn db(config: &Config) -> Connection {
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, config, STARTED).unwrap();
    conn
}

async fn run(
    conn: &mut Connection,
    config: &Config,
    selection: Selection,
    dry_run: bool,
) -> CrawlReport {
    let plan = crawl::plan(
        conn,
        config,
        &selection,
        STARTED.parse::<Timestamp>().unwrap(),
    )
    .unwrap();
    let client = Arc::new(HttpClient::new(HttpConfig::from(&config.settings.http)).unwrap());
    let fetched = crawl::fetch_all(client, plan.sources, 4).await;
    let classifier = Classifier::new(&config.topics);
    let options = ProcessOptions {
        trigger: Trigger::Local,
        classifier: &classifier,
        dry_run,
        app_version: "test",
    };
    crawl::process(
        conn,
        fetched,
        plan.not_due,
        &options,
        STARTED,
        STARTED,
        Duration::ZERO,
    )
    .unwrap()
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[tokio::test]
async fn a_failing_source_does_not_block_the_others() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);

    let report = run(&mut conn, &config, Selection::Due, false).await;
    let by_source = crawl::by_source(&report);

    assert_eq!(report.status, RunStatus::Partial);
    assert_eq!(by_source.len(), 2, "la source désactivée est ignorée");
    assert_eq!(by_source["healthy"].status, SourceStatus::Ok);
    assert_eq!(by_source["healthy"].items_new, 5);
    assert_eq!(by_source["broken"].status, SourceStatus::Error);
    assert_eq!(by_source["broken"].http_status, Some(404));
    assert_eq!(report.totals.sources_in_error, 1);
    assert_eq!(report.totals.items_new, 5);

    let run_id = report.run_id.clone().unwrap();
    assert_eq!(run_id, "r_20261204T051700Z");
    let status: String = conn
        .query_row(
            "SELECT status FROM collection_runs WHERE id = ?1",
            [&run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "partial");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 5);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM article_versions"), 5);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM article_sightings"), 5);

    let (failures, state): (i64, String) = conn
        .query_row(
            "SELECT consecutive_failures, status FROM source_state WHERE source_id = 'broken'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((failures, state.as_str()), (1, "degraded"));
}

#[tokio::test]
async fn second_crawl_uses_the_etag_and_writes_nothing_new() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    run(
        &mut conn,
        &config,
        Selection::Source("healthy".into()),
        false,
    )
    .await;
    let etag: Option<String> = conn
        .query_row(
            "SELECT etag FROM source_state WHERE source_id = 'healthy'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        etag.as_deref(),
        Some("\"e1\""),
        "mémorisé avec les articles"
    );

    let second = run(
        &mut conn,
        &config,
        Selection::Source("healthy".into()),
        false,
    )
    .await;
    assert_eq!(second.sources[0].status, SourceStatus::NotModified);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 5);
}

#[tokio::test]
async fn crawling_the_same_content_twice_is_idempotent() {
    let server = server().await;
    let mut config = config_with(&server);
    let mut conn = db(&config);
    run(
        &mut conn,
        &config,
        Selection::Source("healthy".into()),
        false,
    )
    .await;
    // Sans ETag mémorisé, la page complète est relue : aucune nouvelle version.
    conn.execute("UPDATE source_state SET etag = NULL", [])
        .unwrap();
    config.sources.truncate(1);
    let again = run(&mut conn, &config, Selection::All, false).await;
    let s = &again.sources[0];
    assert_eq!(
        (s.status, s.items_seen, s.items_new, s.items_updated),
        (SourceStatus::Ok, 5, 0, 0)
    );
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM article_versions"), 5);
}

#[tokio::test]
async fn the_same_article_from_two_sources_is_one_article_with_two_sightings() {
    let server = server().await;
    let mut config = config_with(&server);
    let mut mirror = config.sources[0].clone();
    mirror.id = "mirror".into();
    config.sources = vec![config.sources[0].clone(), mirror];
    let mut conn = db(&config);
    let report = run(&mut conn, &config, Selection::All, false).await;
    let by_source = crawl::by_source(&report);
    assert_eq!(
        by_source["healthy"].items_new + by_source["mirror"].items_new,
        5
    );
    assert_eq!(
        by_source["healthy"].duplicates + by_source["mirror"].duplicates,
        5
    );
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 5);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM article_sightings"), 10);
}

#[tokio::test]
async fn attempted_sources_are_not_due_again() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    run(&mut conn, &config, Selection::Due, false).await;

    let plan = crawl::plan(&conn, &config, &Selection::Due, STARTED.parse().unwrap()).unwrap();
    assert!(plan.sources.is_empty());
    assert_eq!(plan.not_due, vec!["healthy", "broken"]);

    let later: Timestamp = "2026-12-05T05:00:00Z".parse().unwrap();
    let plan = crawl::plan(&conn, &config, &Selection::Due, later).unwrap();
    assert_eq!(
        plan.sources.len(),
        2,
        "une marge de 10 % absorbe le retard du cron"
    );

    let all = crawl::plan(&conn, &config, &Selection::All, STARTED.parse().unwrap()).unwrap();
    assert_eq!(all.sources.len(), 2);
}

#[tokio::test]
async fn explicit_source_selection_includes_disabled_sources_and_rejects_unknown_ones() {
    let server = server().await;
    let config = config_with(&server);
    let conn = db(&config);
    let now: Timestamp = STARTED.parse().unwrap();
    let plan = crawl::plan(&conn, &config, &Selection::Source("disabled".into()), now).unwrap();
    assert_eq!(plan.sources.len(), 1);
    assert!(crawl::plan(&conn, &config, &Selection::Source("nope".into()), now).is_err());
}

#[tokio::test]
async fn dry_run_reports_exact_counts_but_writes_nothing() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    let report = run(&mut conn, &config, Selection::Due, true).await;
    assert!(report.run_id.is_none());
    assert_eq!(report.totals.items_new, 5);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM collection_runs"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 0);
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM source_state WHERE last_attempt_at IS NOT NULL"
        ),
        0
    );
}

#[tokio::test]
async fn runs_started_in_the_same_second_get_distinct_ids() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    let first = run(&mut conn, &config, Selection::All, false)
        .await
        .run_id
        .unwrap();
    let second = run(&mut conn, &config, Selection::All, false)
        .await
        .run_id
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(second, format!("{first}-2"));
}

#[tokio::test]
async fn crawled_data_survives_an_export_import_roundtrip() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    run(&mut conn, &config, Selection::Due, false).await;
    let dir = tempfile::tempdir().unwrap();
    store::export(&conn, dir.path()).unwrap();
    let mut restored = store::open_in_memory().unwrap();
    store::import(&mut restored, dir.path()).unwrap();
    assert_eq!(count(&restored, "SELECT COUNT(*) FROM articles"), 5);
    assert_eq!(count(&restored, "SELECT COUNT(*) FROM source_runs"), 2);
}

#[tokio::test]
async fn dry_run_counts_duplicates_across_sources() {
    let server = server().await;
    let mut config = config_with(&server);
    let mut mirror = config.sources[0].clone();
    mirror.id = "mirror".into();
    config.sources = vec![config.sources[0].clone(), mirror];
    let mut conn = db(&config);
    let report = run(&mut conn, &config, Selection::All, true).await;
    assert_eq!((report.totals.items_new, report.totals.duplicates), (5, 5));
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 0);
}

#[tokio::test]
async fn crawled_articles_are_classified_and_scored() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    run(
        &mut conn,
        &config,
        Selection::Source("healthy".into()),
        false,
    )
    .await;
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM articles WHERE score > 0 AND scoring_version = 1"
        ),
        5
    );
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM articles WHERE score_details = '{}'"
        ),
        0
    );
    let total: i64 = conn
        .query_row("SELECT score FROM articles ORDER BY id LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let details: String = conn
        .query_row(
            "SELECT score_details FROM articles ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let parts: serde_json::Value = serde_json::from_str(&details).unwrap();
    let sum: i64 = parts
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_i64().unwrap())
        .sum();
    assert_eq!(sum, total, "le score est la somme de ses facteurs");
}

#[tokio::test]
async fn a_second_source_raises_the_confirmation_score() {
    let server = server().await;
    let mut config = config_with(&server);
    let mut mirror = config.sources[0].clone();
    mirror.id = "mirror".into();
    config.sources = vec![config.sources[0].clone()];
    let mut conn = db(&config);
    run(&mut conn, &config, Selection::All, false).await;
    let before: i64 = conn
        .query_row("SELECT MAX(score) FROM articles", [], |r| r.get(0))
        .unwrap();
    config.sources.push(mirror);
    store::sync_config(&mut conn, &config, STARTED).unwrap();
    run(
        &mut conn,
        &config,
        Selection::Source("mirror".into()),
        false,
    )
    .await;
    let after: i64 = conn
        .query_row("SELECT MAX(score) FROM articles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before + 5);
}

#[tokio::test]
async fn html_list_crawls_and_alerts_when_items_drop_to_zero() {
    let server = MockServer::start().await;
    Mock::given(path("/engineering"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(fixture("anthropic-engineering.html")),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/engineering"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("<html><body><main></main></body></html>"),
        )
        .mount(&server)
        .await;

    let mut config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    config.settings.http.per_host_delay_ms = 0;
    let mut eng = config.source("anthropic-engineering").unwrap().clone();
    eng.url = format!("{}/engineering", server.uri());
    config.sources = vec![eng];

    let mut conn = db(&config);
    let first = run(&mut conn, &config, Selection::All, false).await;
    assert_eq!(first.status, RunStatus::Ok);
    assert_eq!(first.sources[0].items_seen, 5);
    assert_eq!(first.sources[0].items_new, 5);
    assert!(first.sources[0].error.is_none());

    // Second run: la page ne renvoie plus aucun item -> alerte et état `degraded`.
    let second = run(&mut conn, &config, Selection::All, false).await;
    assert_eq!(second.sources[0].items_seen, 0);
    assert!(
        second.sources[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("alerte")),
        "{:?}",
        second.sources[0].error
    );
    let states = store::runs::source_states(&conn).unwrap();
    assert_eq!(states["anthropic-engineering"].status, "degraded");
}

#[tokio::test]
async fn sitemap_strategy_fetches_new_pages_and_respects_max_new_per_run() {
    let server = MockServer::start().await;
    let sitemap_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
          <url><loc>{u}/blog/one</loc><lastmod>2026-12-01</lastmod></url>
          <url><loc>{u}/blog/two</loc><lastmod>2026-12-02</lastmod></url>
          <url><loc>{u}/about</loc><lastmod>2026-12-01</lastmod></url>
        </urlset>"#,
        u = server.uri()
    );
    Mock::given(path("/sitemap.xml"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"sm1\"")
                .set_body_string(sitemap_xml),
        )
        .mount(&server)
        .await;
    Mock::given(path("/blog/one"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<html><head><title>First MCP post</title><meta name=\"description\" content=\"Details one\"></head></html>",
        ))
        .mount(&server)
        .await;
    Mock::given(path("/blog/two"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "<html><head><title>Second Claude Code post</title><meta name=\"description\" content=\"Details two\"></head></html>",
        ))
        .mount(&server)
        .await;

    let mut config = config_with(&server);
    let mut sm = config.sources[0].clone();
    sm.id = "sm-source".into();
    sm.url = format!("{}/blog/", server.uri());
    sm.collection = CollectionStrategy::Sitemap {
        sitemap_url: format!("{}/sitemap.xml", server.uri()),
        url_prefix: format!("{}/blog/", server.uri()),
        max_new_per_run: 1,
    };
    config.sources = vec![sm];

    let mut conn = db(&config);
    // Run 1 : plafonné à 1 nouvelle page sur 2.
    let r1 = run(&mut conn, &config, Selection::All, false).await;
    assert_eq!(r1.sources[0].items_seen, 2);
    assert_eq!(r1.sources[0].items_new, 1);

    // Run 2 : l'ETag n'ayant pas été figé (has_more=true), la 2e page est collectée.
    let r2 = run(&mut conn, &config, Selection::All, false).await;
    assert_eq!(r2.sources[0].items_seen, 2);
    assert_eq!(r2.sources[0].items_new, 1);

    // Run 3 : toutes les pages sont déjà connues -> 0 nouvelle.
    let r3 = run(&mut conn, &config, Selection::All, false).await;
    assert_eq!(r3.sources[0].items_new, 0);
}

fn x_config(server: &MockServer) -> Config {
    let mut config = config_with(server);
    config.sources.truncate(1);
    config.sources[0].id = "x-bcherny".into();
    config.sources[0].collection = CollectionStrategy::XAccount {
        username: "bcherny".into(),
        display_name: "Boris Cherny".into(),
        keywords: vec![],
        max_posts: 10,
    };
    config
}

async fn run_x(
    conn: &mut Connection,
    config: &Config,
    token: Option<&str>,
    url: Option<String>,
) -> CrawlReport {
    let now = STARTED.parse::<Timestamp>().unwrap();
    let mut plan = crawl::plan(conn, config, &Selection::All, now).unwrap();
    if let Some(url) = url {
        plan.sources[0].fetch_url = url;
    }
    let client = HttpClient::new(HttpConfig {
        x_bearer_token: token.map(str::to_owned),
        ..HttpConfig::from(&config.settings.http)
    })
    .unwrap();
    let fetched = crawl::fetch_all(Arc::new(client), plan.sources, 1).await;
    let classifier = Classifier::new(&config.topics);
    let options = ProcessOptions {
        trigger: Trigger::Local,
        classifier: &classifier,
        dry_run: false,
        app_version: "test",
    };
    crawl::process(
        conn,
        fetched,
        plan.not_due,
        &options,
        STARTED,
        STARTED,
        Duration::ZERO,
    )
    .unwrap()
}

#[tokio::test]
async fn x_posts_are_classified_but_their_text_is_never_stored_or_exported() {
    let server = MockServer::start().await;
    Mock::given(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"data":[{"id":"2135821783450460597","created_at":"2026-12-03T14:05:09.000Z",
                "text":"Phrase confidentielle sur les subagents"}],"meta":{"result_count":1}}"#,
        ))
        .mount(&server)
        .await;
    let config = x_config(&server);
    let mut conn = db(&config);
    let url = format!("{}/x", server.uri());
    let report = run_x(&mut conn, &config, Some("secret"), Some(url)).await;
    assert_eq!(report.totals.items_new, 1, "{report:?}");

    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization")),
        "le jeton X ne part que vers api.x.com"
    );
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM article_topics WHERE topic_id = 'multi-agent'"
        ),
        1
    );
    let dir = tempfile::tempdir().unwrap();
    store::export(&conn, dir.path()).unwrap();
    for entry in walk(dir.path()) {
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(!text.contains("confidentielle"), "{entry:?}");
    }

    // La collecte suivante ne redemande que les posts parus depuis.
    let now = "2026-12-05T05:17:00Z".parse::<Timestamp>().unwrap();
    let plan = crawl::plan(&conn, &config, &Selection::All, now).unwrap();
    assert!(
        plan.sources[0]
            .fetch_url
            .contains("start_time=2026-12-04T04%3A17%3A00Z"),
        "{}",
        plan.sources[0].fetch_url
    );
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flat_map(|e| {
            let p = e.unwrap().path();
            if p.is_dir() { walk(&p) } else { vec![p] }
        })
        .collect()
}

#[tokio::test]
async fn x_accounts_without_a_token_are_skipped_and_flagged() {
    let server = MockServer::start().await;
    let config = x_config(&server);
    let mut conn = db(&config);
    let report = run_x(&mut conn, &config, None, None).await;
    assert_eq!(report.sources[0].status, SourceStatus::Skipped);
    assert_eq!(report.totals.sources_in_error, 0);
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM source_state WHERE status = 'degraded' AND last_success_at IS NULL"
        ),
        1
    );
}
