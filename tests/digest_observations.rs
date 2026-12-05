//! Tests du briefing hebdomadaire déterministe et des observations éditoriales (M5-1).

use std::path::Path;

use observatory::config::Config;
use observatory::digest;
use observatory::domain::{ContentKind, RawItem};
use observatory::editorial::{self, ObservationArticleRef, ObservationFile};
use observatory::pipeline::classify::Classifier;
use observatory::pipeline::{normalize, score};
use observatory::site;
use observatory::store;
use observatory::store::articles;
use rusqlite::Connection;
use url::Url;

const NOW: &str = "2026-12-04T05:17:00Z";

fn seeded_db() -> (Connection, String, String) {
    let config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    let classifier = Classifier::new(&config.topics);
    let base = Url::parse("https://www.anthropic.com/").unwrap();

    let raw1 = RawItem {
        url: "https://www.anthropic.com/engineering/agents-mcp".into(),
        external_id: None,
        title: "Building coding agents with MCP and Claude Code".into(),
        kind: ContentKind::Post,
        published_at: Some("2026-12-02T10:00:00Z".into()),
        updated_at: None,
        text: "Context engineering and compact AGENTS.md files.".into(),
        author: None,
    };
    let item1 = normalize::normalize_item(&raw1, &base).unwrap();
    let w1 = articles::upsert_item(&conn, "anthropic-engineering", &item1, NOW).unwrap();
    let t1 = classifier.classify(
        &item1.title,
        &item1.text,
        &item1.canonical_url,
        "anthropic-engineering",
        &config.source("anthropic-engineering").unwrap().topics,
    );
    articles::assign_rule_topics(&conn, &w1.article_id, &t1, NOW).unwrap();
    score::rescore_article(&conn, &w1.article_id).unwrap();

    let raw2 = RawItem {
        url: "https://github.com/openai/codex/releases/tag/v1.2.0".into(),
        external_id: Some("rel-120".into()),
        title: "codex v1.2.0".into(),
        kind: ContentKind::Release,
        published_at: Some("2026-12-03T15:00:00Z".into()),
        updated_at: None,
        text: "Major Codex release with sandbox improvements.".into(),
        author: None,
    };
    let item2 = normalize::normalize_item(&raw2, &base).unwrap();
    let w2 = articles::upsert_item(&conn, "github-codex-releases", &item2, NOW).unwrap();
    let t2 = classifier.classify(
        &item2.title,
        &item2.text,
        &item2.canonical_url,
        "github-codex-releases",
        &config.source("github-codex-releases").unwrap().topics,
    );
    articles::assign_rule_topics(&conn, &w2.article_id, &t2, NOW).unwrap();
    score::rescore_article(&conn, &w2.article_id).unwrap();

    store::runs::update_source_state(
        &conn,
        "anthropic-changelog",
        NOW,
        &store::runs::StateOutcome::Failure {
            error: "HTTP 503".into(),
        },
    )
    .unwrap();

    (conn, w1.article_id, w2.article_id)
}

#[test]
fn weekly_digest_groups_topics_tools_releases_and_unhealthy_sources() {
    let (conn, id1, id2) = seeded_db();
    let d = digest::generate_weekly(&conn, "2026-12-04", NOW).unwrap();
    assert_eq!(d.id, "weekly-2026-W49");
    assert_eq!(d.article_count, 2);
    assert!(d.article_ids.contains(&id1));
    assert!(d.article_ids.contains(&id2));
    assert!(d.body_md.contains("## Top par thème"));
    assert!(d.body_md.contains("## Nouveautés des outils"));
    assert!(d.body_md.contains("## Releases majeures"));
    assert!(d.body_md.contains("codex v1.2.0"));
    assert!(d.body_md.contains("anthropic-changelog"));
    assert!(d.body_md.contains("HTTP 503"));

    // Idempotent
    let d2 = digest::generate_weekly(&conn, "2026-12-04", NOW).unwrap();
    assert_eq!(d.body_md, d2.body_md);
}

#[test]
fn observations_validate_sync_record_events_and_enforce_low_confidence_on_single_support() {
    let (mut conn, id1, id2) = seeded_db();

    // Validation rejette un article inexistant
    let bad = vec![ObservationFile {
        id: "bad-obs".into(),
        title: "Test".into(),
        description: "Desc".into(),
        topic_id: "coding-agents".into(),
        status: "emerging".into(),
        confidence: "high".into(),
        maturity: "early".into(),
        reason: None,
        articles: vec![ObservationArticleRef {
            article_id: "a_inexistant".into(),
            stance: "supports".into(),
            note: None,
            added_by: "manual".into(),
        }],
    }];
    assert!(editorial::validate_observations(&conn, &bad).is_err());

    // Observation avec UN SEUL article support, déclarée "high" -> doit sortir "low" sur le site !
    let obs_v1 = vec![ObservationFile {
        id: "compact-context".into(),
        title: "Contexte compact".into(),
        description: "Réduction de la taille des instructions.".into(),
        topic_id: "coding-agents".into(),
        status: "emerging".into(),
        confidence: "high".into(),
        maturity: "early".into(),
        reason: Some("Création".into()),
        articles: vec![ObservationArticleRef {
            article_id: id1.clone(),
            stance: "supports".into(),
            note: Some("Premier retour".into()),
            added_by: "manual".into(),
        }],
    }];
    let rep1 = editorial::sync_observations(&mut conn, &obs_v1, NOW).unwrap();
    assert_eq!(rep1.observations, 1);
    assert_eq!(rep1.events_recorded, 0);

    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();
    let md1 = std::fs::read_to_string(tmp.path().join("observations/compact-context.md")).unwrap();
    assert!(md1.contains("effective_confidence = \"low\""), "{md1}");
    assert!(md1.contains("low_confidence_auto = true"), "{md1}");

    // Mise à jour : passage à confirmed + 2e article support -> événement enregistré + confiance "high"
    let obs_v2 = vec![ObservationFile {
        status: "confirmed".into(),
        reason: Some("Corroboré par une deuxième source".into()),
        articles: vec![
            ObservationArticleRef {
                article_id: id1,
                stance: "supports".into(),
                note: None,
                added_by: "manual".into(),
            },
            ObservationArticleRef {
                article_id: id2,
                stance: "supports".into(),
                note: None,
                added_by: "manual".into(),
            },
        ],
        ..obs_v1[0].clone()
    }];
    let rep2 = editorial::sync_observations(&mut conn, &obs_v2, "2026-12-05T05:17:00Z").unwrap();
    assert_eq!(rep2.events_recorded, 1);

    site::build(&conn, tmp.path()).unwrap();
    let md2 = std::fs::read_to_string(tmp.path().join("observations/compact-context.md")).unwrap();
    assert!(md2.contains("effective_confidence = \"high\""), "{md2}");
    assert!(md2.contains("low_confidence_auto = false"), "{md2}");
    assert!(md2.contains("Corroboré par une deuxième source"), "{md2}");

    // Idempotence stricte à t3 != t2 : aucun changement ni modification de updated_at / added_at
    let rep3 = editorial::sync_observations(&mut conn, &obs_v2, "2026-12-06T05:17:00Z").unwrap();
    assert_eq!(rep3.changed, 0);
    assert_eq!(rep3.events_recorded, 0);
    let updated_at: String = conn
        .query_row(
            "SELECT updated_at FROM observations WHERE id = 'compact-context'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(updated_at, "2026-12-05T05:17:00Z");
}

#[test]
fn weekly_digest_escapes_html_and_markdown_in_external_fields() {
    let (conn, id1, _) = seeded_db();
    conn.execute(
        "UPDATE articles SET title = ?1 WHERE id = ?2",
        ["<style>body{display:none}</style> [evil]", &id1],
    )
    .unwrap();
    let d = digest::generate_weekly(&conn, "2026-12-04", NOW).unwrap();
    assert!(!d.body_md.contains("<style>"), "{}", d.body_md);
    assert!(d.body_md.contains("&lt;style&gt;"), "{}", d.body_md);
}
