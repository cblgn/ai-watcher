//! Tests Phase 6 (M6) : rétention GC, graphiques SVG, sections éditoriales et HN Algolia.

use std::path::Path;

use jiff::Timestamp;
use observatory::collect::http::FetchedPage;
use observatory::config::{CollectionStrategy, Config, SourceConfig};
use observatory::domain::{ContentKind, RawItem, SourceCategory, SourceKind, TrustLevel};
use observatory::pipeline::classify::Classifier;
use observatory::pipeline::{normalize, score};
use observatory::site;
use observatory::store;
use observatory::store::articles;
use observatory::store::gc;
use url::Url;

const NOW: &str = "2026-12-04T05:17:00Z";

#[test]
fn gc_respects_dry_run_and_purges_old_source_runs_and_obsolete_llm_analyses() {
    let config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();

    // Un run ancien (> 180 jours) et un run récent
    let old_run =
        store::runs::begin_run(&conn, "2025-01-01T00:00:00Z", "local", false, "0.1.0").unwrap();
    store::runs::record_source_run(
        &conn,
        &old_run,
        &store::runs::SourceRunRow {
            source_id: "simon-willison",
            status: "ok",
            http_status: Some(200),
            items_seen: 1,
            items_new: 1,
            items_updated: 0,
            duplicates: 0,
            duration_ms: 10,
            error: None,
        },
    )
    .unwrap();
    let recent_run =
        store::runs::begin_run(&conn, "2026-12-01T00:00:00Z", "local", false, "0.1.0").unwrap();
    store::runs::record_source_run(
        &conn,
        &recent_run,
        &store::runs::SourceRunRow {
            source_id: "simon-willison",
            status: "ok",
            http_status: Some(200),
            items_seen: 1,
            items_new: 0,
            items_updated: 0,
            duplicates: 0,
            duration_ms: 10,
            error: None,
        },
    )
    .unwrap();

    // Une analyse LLM obsolète (> 1 an, prompt_version v0), une autre référencée par un digest, et une courante (v1)
    conn.execute(
        "INSERT INTO llm_analyses (id, target_type, target_id, task, prompt_version, provider, model, input_hash, output, created_at)
         VALUES ('l_old', 'article', 'a_1', 'qualify', 'v0', 'fake', 'm', 'h1', '{}', '2025-01-01T00:00:00Z'),
                ('l_used', 'digest', 'weekly-2025-W01', 'digest', 'v0', 'fake', 'm', 'h3', '{}', '2025-01-01T00:00:00Z'),
                ('l_new', 'article', 'a_1', 'qualify', 'v1', 'fake', 'm', 'h2', '{}', '2025-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO digests (id, kind, period_start, period_end, generated_at, generator, llm_analysis_id, body_md, article_ids)
         VALUES ('weekly-2025-W01', 'weekly', '2025-01-01T00:00:00Z', '2025-01-07T23:59:59Z', '2025-01-07T23:59:59Z', 'llm', 'l_used', 'body', '[]')",
        [],
    )
    .unwrap();

    let now_ts: Timestamp = NOW.parse().unwrap();
    let sim = gc::run_gc(&mut conn, 180, now_ts, true).unwrap();
    assert_eq!(sim.source_runs_deleted, 1);
    assert_eq!(sim.llm_analyses_deleted, 1);
    assert!(sim.dry_run);

    // Rien n'a été supprimé en simulation
    let sr_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM source_runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sr_count, 2);

    // Exécution réelle : l_old est purgé, l_used (référencé par digests) et l_new sont conservés.
    let real = gc::run_gc(&mut conn, 180, now_ts, false).unwrap();
    assert_eq!(real.source_runs_deleted, 1);
    assert_eq!(real.llm_analyses_deleted, 1);
    let sr_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM source_runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sr_after, 1);
    let llm_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM llm_analyses", [], |r| r.get(0))
        .unwrap();
    assert_eq!(llm_after, 2);
}

#[test]
fn trends_svg_and_editorial_sections_are_generated() {
    let config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    let classifier = Classifier::new(&config.topics);
    let base = Url::parse("https://www.anthropic.com/").unwrap();

    let raw = RawItem {
        url: "https://www.anthropic.com/engineering/mcp-patterns".into(),
        external_id: None,
        title: "MCP patterns with Claude Code".into(),
        kind: ContentKind::Post,
        published_at: Some("2026-12-02T10:00:00Z".into()),
        updated_at: None,
        text: "Context engineering for coding agents.".into(),
        author: None,
    };
    let item = normalize::normalize_item(&raw, &base).unwrap();
    let w = articles::upsert_item(&conn, "anthropic-engineering", &item, NOW).unwrap();
    let topics = classifier.classify(
        &item.title,
        &item.text,
        &item.canonical_url,
        "anthropic-engineering",
        &config.source("anthropic-engineering").unwrap().topics,
    );
    articles::assign_rule_topics(&conn, &w.article_id, &topics, NOW).unwrap();
    score::rescore_article(&conn, &w.article_id).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let editorial = Path::new(env!("CARGO_MANIFEST_DIR")).join("editorial");
    site::build_with_editorial(&conn, tmp.path(), &editorial).unwrap();

    let trends = std::fs::read_to_string(tmp.path().join("tendances/_index.md")).unwrap();
    assert!(trends.contains("<svg"), "{trends}");
    assert!(trends.contains("2026-12"), "{trends}");

    assert!(tmp.path().join("comparatifs/coding-agents.md").is_file());
    assert!(tmp.path().join("dossiers/context-engineering.md").is_file());
}

#[test]
fn hn_algolia_extract_works_through_collect_dispatch() {
    let source = SourceConfig {
        id: "hn-agents".into(),
        name: "HN Agents".into(),
        url: "https://news.ycombinator.com/".into(),
        kind: SourceKind::Community,
        category: SourceCategory::Community,
        trust_level: TrustLevel::Community,
        priority: 3,
        enabled: true,
        topics: vec![],
        update_frequency: "1d".into(),
        limits: Some("Signal communautaire filtré par points.".into()),
        collection: CollectionStrategy::HnAlgolia {
            query: "claude code".into(),
            min_points: 50,
            max_hits: 10,
        },
    };
    let page = FetchedPage {
        status: 200,
        final_url: Url::parse("https://hn.algolia.com/api/v1/search_by_date").unwrap(),
        content_type: Some("application/json".into()),
        body: br#"{"hits":[{"objectID":"99","title":"Claude Code tips","url":"https://example.com/tips","points":90,"num_comments":12,"created_at":"2026-12-04T01:00:00.000Z"}]}"#.to_vec(),
        validators: Default::default(),
    };
    let items = observatory::collect::extract(&source, &page).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ContentKind::Discussion);
    assert_eq!(items[0].external_id.as_deref(), Some("99"));
}

#[test]
fn github_search_extract_works_through_collect_dispatch() {
    let source = SourceConfig {
        id: "github-skills".into(),
        name: "GitHub Skills".into(),
        url: "https://github.com/topics/agent-skills".into(),
        kind: SourceKind::GithubSearch,
        category: SourceCategory::Project,
        trust_level: TrustLevel::Community,
        priority: 2,
        enabled: true,
        topics: vec!["skills".into()],
        update_frequency: "1d".into(),
        limits: Some("API GitHub Search Repositories.".into()),
        collection: CollectionStrategy::GithubSearch {
            query: "topic:agent-skills".into(),
            min_stars: 50,
            max_results: 10,
        },
    };
    let page = FetchedPage {
        status: 200,
        final_url: Url::parse("https://api.github.com/search/repositories").unwrap(),
        content_type: Some("application/json".into()),
        body: br#"{"items":[{"id":777,"full_name":"helderberto/agent-skills","html_url":"https://github.com/helderberto/agent-skills","description":"Battle-tested skills","stargazers_count":120,"language":"Markdown","topics":["agent-skills"],"pushed_at":"2026-12-05T09:00:00Z","archived":false,"owner":{"login":"helderberto"}}]}"#.to_vec(),
        validators: Default::default(),
    };
    let items = observatory::collect::extract(&source, &page).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ContentKind::Project);
    assert_eq!(items[0].title, "helderberto/agent-skills");
    assert_eq!(items[0].external_id.as_deref(), Some("777"));
}
