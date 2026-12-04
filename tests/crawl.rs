//! Commande `crawl` de bout en bout, contre un serveur simulé.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use observatory::collect::http::{HttpClient, HttpConfig};
use observatory::config::{CollectionStrategy, Config, SourceConfig};
use observatory::pipeline::crawl::{
    self, ProcessOptions, RunStatus, Selection, SourceStatus, Trigger,
};
use observatory::store;
use rusqlite::Connection;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const STARTED: &str = "2026-12-04T05:17:00Z";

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
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .set_body_string("<feed/>"),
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
) -> crawl::CrawlReport {
    let plan = crawl::plan(
        conn,
        config,
        &selection,
        STARTED.parse::<Timestamp>().unwrap(),
    )
    .unwrap();
    let client = Arc::new(HttpClient::new(HttpConfig::from(&config.settings.http)).unwrap());
    let fetched = crawl::fetch_all(client, plan.sources, 4).await;
    let options = ProcessOptions {
        trigger: Trigger::Local,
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
    assert_eq!(
        by_source["healthy"].status,
        SourceStatus::Skipped,
        "extraction prévue en M2-2"
    );
    assert_eq!(by_source["healthy"].http_status, Some(200));
    assert_eq!(by_source["broken"].status, SourceStatus::Error);
    assert_eq!(by_source["broken"].http_status, Some(404));
    assert_eq!(report.totals.sources_in_error, 1);

    let run_id = report.run_id.clone().unwrap();
    assert_eq!(run_id, "r_20261204T051700Z");
    let (status, summary): (String, String) = conn
        .query_row(
            "SELECT status, summary FROM collection_runs WHERE id = ?1",
            [&run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "partial");
    assert!(summary.contains("\"sources_in_error\":1"), "{summary}");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM source_runs"), 2);

    let (failures, state, error): (i64, String, String) = conn
        .query_row(
            "SELECT consecutive_failures, status, last_error FROM source_state WHERE source_id = 'broken'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (failures, state.as_str(), error.as_str()),
        (1, "degraded", "HTTP 404")
    );
}

#[tokio::test]
async fn validators_are_not_kept_when_the_page_was_not_processed() {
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
        etag, None,
        "sinon la page serait ignorée (304) quand l'extraction existera"
    );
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
async fn dry_run_writes_nothing() {
    let server = server().await;
    let config = config_with(&server);
    let mut conn = db(&config);
    let report = run(&mut conn, &config, Selection::Due, true).await;
    assert!(report.run_id.is_none());
    assert_eq!(report.sources.len(), 2);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM collection_runs"), 0);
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
