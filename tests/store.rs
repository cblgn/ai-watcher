use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use observatory::config::Config;
use observatory::store::{self, LATEST_SCHEMA_VERSION, StoreError};
use rusqlite::Connection;

const NOW: &str = "2026-12-01T00:00:00Z";

/// Données couvrant toutes les tables, des dates sur plusieurs mois, des NULL, un réel,
/// de l'Unicode, des guillemets et un saut de ligne.
const SEED: &str = r#"
UPDATE source_state SET etag = 'W/"abc"', last_success_at = '2026-11-30T05:17:00Z' WHERE source_id = 'simon-willison';
INSERT INTO articles (id, canonical_url, title, content_kind, language, published_at, first_seen_at, last_seen_at,
                      primary_source_id, score, score_details)
VALUES ('a_0000000000000001', 'https://simonwillison.net/2026/Nov/30/agents/', 'Agents « 2026 » — "notes"',
        'post', 'en', '2026-11-30T10:00:00Z', '2026-11-30T12:00:00Z', '2026-12-01T00:00:00Z',
        'simon-willison', 72, '{"trust":20,"topics":30}'),
       ('a_0000000000000002', 'https://github.com/openai/codex/releases/tag/v1.2.0', 'v1.2.0',
        'release', NULL, NULL, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z', 'github-codex-releases', 15, '{}');
INSERT INTO article_sightings VALUES
  ('a_0000000000000001', 'simon-willison', 'tag:simonwillison.net,2026:1', 'https://simonwillison.net/2026/Nov/30/agents/',
   '2026-11-30T12:00:00Z', '2026-12-01T00:00:00Z'),
  ('a_0000000000000001', 'anthropic-engineering', NULL, 'https://simonwillison.net/2026/Nov/30/agents/?utm_source=x',
   '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z'),
  ('a_0000000000000002', 'github-codex-releases', 'v1.2.0', 'https://github.com/openai/codex/releases/tag/v1.2.0',
   '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z');
INSERT INTO article_versions VALUES
  ('a_0000000000000001', 1, '2026-11-30T12:00:00Z', 'Agents', 'Première ligne
seconde ligne', 'h1', 120),
  ('a_0000000000000001', 2, '2026-12-01T00:00:00Z', 'Agents « 2026 » — "notes"', NULL, 'h2', NULL);
INSERT INTO article_topics VALUES
  ('a_0000000000000001', 'coding-agents', 'rule', 'keyword:coding agents', NULL, '2026-11-30T12:00:00Z'),
  ('a_0000000000000001', 'mcp', 'llm', 'l_1', 0.75, '2026-12-01T00:00:00Z');
INSERT INTO observations VALUES ('agents-md-shrinking', 'AGENTS.md raccourcit', 'Description', 'context-engineering',
  'emerging', 'low', 'early', '2026-11-30T10:00:00Z', '2026-11-30T10:00:00Z', '2026-12-01T00:00:00Z');
INSERT INTO observation_articles VALUES ('agents-md-shrinking', 'a_0000000000000001', 'supports', NULL,
  '2026-12-01T00:00:00Z', 'manual');
INSERT INTO observation_events VALUES ('agents-md-shrinking', '2026-12-01T00:00:00Z', 'status', NULL, 'emerging', 'création');
INSERT INTO collection_runs VALUES ('r_20261130T051700Z', '2026-11-30T05:17:00Z', '2026-11-30T05:19:00Z', 'schedule', 0,
  'partial', '0.1.0', '{"sources":6}');
INSERT INTO source_runs VALUES ('r_20261130T051700Z', 'simon-willison', 'ok', 200, 30, 1, 0, 0, 812, NULL),
                               ('r_20261130T051700Z', 'anthropic-changelog', 'error', 503, 0, 0, 0, 0, 20012, 'HTTP 503');
INSERT INTO llm_analyses VALUES ('l_1', 'article', 'a_0000000000000001', 'topics', 'v1', 'ollama', 'qwen3:8b', 'ih',
  '{"topics":["mcp"]}', 900, 40, '2026-12-01T00:00:00Z');
INSERT INTO digests VALUES ('weekly-2026-W48', 'weekly', '2026-11-23', '2026-11-29', '2026-11-30T06:00:00Z',
  'deterministic', NULL, '# Briefing', '["a_0000000000000001"]');
"#;

fn repo_config() -> Config {
    Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap()
}

fn seeded_db() -> Connection {
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &repo_config(), NOW).unwrap();
    conn.execute_batch(SEED).unwrap();
    conn
}

fn read_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn migrations_produce_a_consistent_schema() {
    let mut conn = store::open_in_memory().unwrap();
    assert_eq!(store::schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_violations: i64 = conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);
    assert_eq!(
        store::migrate(&mut conn).unwrap(),
        0,
        "une seconde migration ne doit rien appliquer"
    );
}

#[test]
fn file_database_is_created_and_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/observatory.db");
    drop(store::open(&path).unwrap());
    let conn = store::open(&path).unwrap();
    assert_eq!(store::schema_version(&conn).unwrap(), LATEST_SCHEMA_VERSION);
}

#[test]
fn export_import_roundtrip_is_byte_identical() {
    let first = tempfile::tempdir().unwrap();
    let report = store::export(&seeded_db(), first.path()).unwrap();
    assert_eq!(report.rows["articles"], 2);
    assert!(first.path().join("articles/2026-11.jsonl").is_file());
    assert!(first.path().join("articles/2026-12.jsonl").is_file());
    assert!(first.path().join("source_runs/2026-11.jsonl").is_file());

    let mut restored = store::open_in_memory().unwrap();
    let imported = store::import(&mut restored, first.path()).unwrap();
    assert_eq!(imported.rows["article_sightings"], 3);

    let second = tempfile::tempdir().unwrap();
    store::export(&restored, second.path()).unwrap();
    assert_eq!(read_tree(first.path()), read_tree(second.path()));

    let confidence: f64 = restored
        .query_row(
            "SELECT confidence FROM article_topics WHERE method = 'llm'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(confidence, 0.75);
}

#[test]
fn exporting_an_unchanged_database_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let conn = seeded_db();
    store::export(&conn, dir.path()).unwrap();
    let again = store::export(&conn, dir.path()).unwrap();
    assert_eq!(again.files_written, 0);
    assert_eq!(again.files_removed, 0);
}

#[test]
fn export_removes_partitions_that_no_longer_exist() {
    let dir = tempfile::tempdir().unwrap();
    let conn = seeded_db();
    store::export(&conn, dir.path()).unwrap();
    conn.execute("DELETE FROM collection_runs", []).unwrap();
    let report = store::export(&conn, dir.path()).unwrap();
    assert_eq!(
        report.files_removed, 2,
        "collection_runs et source_runs de novembre"
    );
    assert!(!dir.path().join("collection_runs").exists());
    assert!(!dir.path().join("source_runs").exists());
}

#[test]
fn import_refuses_a_non_empty_database() {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = seeded_db();
    store::export(&conn, dir.path()).unwrap();
    assert!(matches!(
        store::import(&mut conn, dir.path()),
        Err(StoreError::NotEmpty(_))
    ));
}

#[test]
fn import_rejects_unknown_columns_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    store::export(&seeded_db(), dir.path()).unwrap();
    let digests = dir.path().join("digests.jsonl");
    let tampered = fs::read_to_string(&digests)
        .unwrap()
        .replace("\"body_md\"", "\"body\"");
    fs::write(&digests, tampered).unwrap();

    let mut conn = store::open_in_memory().unwrap();
    let err = store::import(&mut conn, dir.path())
        .unwrap_err()
        .to_string();
    assert!(err.contains("colonne inconnue `body`"), "{err}");
    let articles: i64 = conn
        .query_row("SELECT COUNT(*) FROM articles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(articles, 0, "l'import doit être tout ou rien");
}

#[test]
fn import_of_an_empty_directory_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();
    let mut conn = store::open_in_memory().unwrap();
    let report = store::import(&mut conn, dir.path()).unwrap();
    assert_eq!(report.files, 0);
}

#[test]
fn sources_removed_from_config_are_retired_then_restored() {
    let mut config = repo_config();
    let mut conn = store::open_in_memory().unwrap();
    let first = store::sync_config(&mut conn, &config, NOW).unwrap();
    assert_eq!(first.sources_added, config.sources.len());

    let removed = config.sources.remove(0);
    let report = store::sync_config(&mut conn, &config, "2026-12-02T00:00:00Z").unwrap();
    assert_eq!(report.sources_retired, 1);
    let retired_at: Option<String> = conn
        .query_row(
            "SELECT retired_at FROM sources WHERE id = ?1",
            [&removed.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retired_at.as_deref(), Some("2026-12-02T00:00:00Z"));

    config.sources.insert(0, removed.clone());
    let report = store::sync_config(&mut conn, &config, "2026-12-03T00:00:00Z").unwrap();
    assert_eq!(
        report,
        store::SyncReport::default(),
        "réactivation sans changement de config"
    );
    let (retired_at, first_seen): (Option<String>, String) = conn
        .query_row(
            "SELECT retired_at, first_seen_at FROM sources WHERE id = ?1",
            [&removed.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(retired_at, None);
    assert_eq!(first_seen, NOW, "first_seen_at ne doit jamais être réécrit");
}

#[test]
fn changed_source_config_is_reported_as_updated() {
    let mut config = repo_config();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    config.sources[0].priority = 3;
    let report = store::sync_config(&mut conn, &config, NOW).unwrap();
    assert_eq!(report.sources_updated, 1);
}
