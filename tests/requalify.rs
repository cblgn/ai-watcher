//! Requalification des articles stockés : `classify`, `classify --explain`, `rescore`.

use std::path::Path;

use observatory::config::Config;
use observatory::domain::ContentKind;
use observatory::pipeline::normalize::{NormalizedItem, content_hash};
use observatory::pipeline::{requalify, score};
use observatory::store::{self, articles};

const NOW: &str = "2026-12-02T00:00:00Z";

fn setup() -> (rusqlite::Connection, Config, String) {
    let config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    let text = "Notes on the Model Context Protocol";
    let item = NormalizedItem {
        canonical_url: "https://e.org/post".into(),
        item_url: "https://e.org/post".into(),
        external_id: None,
        title: "Weekly notes".into(),
        kind: ContentKind::Post,
        published_at: None,
        updated_at: None,
        excerpt: text.into(),
        content_hash: content_hash("Weekly notes", text),
        content_length: text.len(),
        text: text.into(),
    };
    let id = articles::upsert_item(&conn, "simon-willison", &item, NOW)
        .unwrap()
        .article_id;
    score::rescore_article(&conn, &id).unwrap();
    (conn, config, id)
}

#[test]
fn reclassification_adds_topics_from_title_and_excerpt_then_rescores() {
    let (mut conn, config, id) = setup();
    let before: i64 = conn
        .query_row("SELECT score FROM articles", [], |r| r.get(0))
        .unwrap();
    let report = requalify::reclassify_all(&mut conn, &config, NOW).unwrap();
    assert_eq!(report.articles, 1);
    assert_eq!(report.topics_added, 1, "mcp, par l'extrait");
    let after: i64 = conn
        .query_row("SELECT score FROM articles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before + 10);
    assert_eq!(
        requalify::reclassify_all(&mut conn, &config, NOW)
            .unwrap()
            .topics_added,
        0,
        "idempotent"
    );

    let e = requalify::explain(&conn, &id).unwrap().unwrap();
    assert_eq!(
        e.topics,
        vec![(
            "mcp".to_owned(),
            "rule".to_owned(),
            "keyword:model context protocol".to_owned()
        )]
    );
    assert_eq!(e.sources, vec!["simon-willison"]);
    assert_eq!(e.score, after);
    assert!(requalify::explain(&conn, "a_inconnu").unwrap().is_none());
}

#[test]
fn reclassification_applies_topics_of_every_source_that_saw_the_article() {
    let (mut conn, mut config, id) = setup();
    let other = "openai-developers-codex";
    let item = NormalizedItem {
        canonical_url: "https://e.org/post".into(),
        item_url: "https://e.org/post".into(),
        external_id: None,
        title: "Weekly notes".into(),
        kind: ContentKind::Post,
        published_at: None,
        updated_at: None,
        excerpt: String::new(),
        content_hash: content_hash("Weekly notes", ""),
        content_length: 0,
        text: String::new(),
    };
    articles::upsert_item(&conn, other, &item, NOW).unwrap();
    config
        .sources
        .iter_mut()
        .find(|s| s.id == other)
        .unwrap()
        .topics = vec!["hooks".into()];
    requalify::reclassify_all(&mut conn, &config, NOW).unwrap();
    let e = requalify::explain(&conn, &id).unwrap().unwrap();
    assert!(
        e.topics.contains(&(
            "hooks".to_owned(),
            "rule".to_owned(),
            format!("source:{other}")
        )),
        "{:?}",
        e.topics
    );
}
