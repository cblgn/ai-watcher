//! Écriture des articles : provenance, versions, changements d'URL.

use observatory::domain::ContentKind;
use observatory::pipeline::normalize::{NormalizedItem, content_hash};
use observatory::store::articles::{WriteOutcome, upsert_item};
use observatory::store::{self};
use rusqlite::Connection;

fn db() -> Connection {
    let mut conn = store::open_in_memory().unwrap();
    let config = observatory::config::Config::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config"),
    )
    .unwrap();
    store::sync_config(&mut conn, &config, "2026-12-01T00:00:00Z").unwrap();
    conn
}

fn item(url: &str, external_id: Option<&str>, text: &str) -> NormalizedItem {
    NormalizedItem {
        canonical_url: url.into(),
        item_url: url.into(),
        external_id: external_id.map(Into::into),
        title: "Titre".into(),
        kind: ContentKind::Post,
        published_at: None,
        updated_at: None,
        excerpt: text.into(),
        content_hash: content_hash("Titre", text),
        content_length: text.len(),
        text: text.into(),
    }
}

const SRC: &str = "simon-willison";
const NOW: &str = "2026-12-02T00:00:00Z";

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn changed_content_creates_a_new_version() {
    let conn = db();
    let first = upsert_item(&conn, SRC, &item("https://e.org/a", Some("g1"), "v1"), NOW).unwrap();
    let second = upsert_item(&conn, SRC, &item("https://e.org/a", Some("g1"), "v2"), NOW).unwrap();
    let third = upsert_item(&conn, SRC, &item("https://e.org/a", Some("g1"), "v2"), NOW).unwrap();
    assert_eq!(first.outcome, WriteOutcome::New);
    assert_eq!(second.outcome, WriteOutcome::Updated);
    assert_eq!(third.outcome, WriteOutcome::Unchanged);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM article_versions"), 2);
}

#[test]
fn moved_url_with_same_external_id_follows_the_article() {
    let conn = db();
    let a = upsert_item(&conn, SRC, &item("https://e.org/old", Some("g1"), "x"), NOW).unwrap();
    let moved = upsert_item(&conn, SRC, &item("https://e.org/new", Some("g1"), "x"), NOW).unwrap();
    assert_eq!(moved.article_id, a.article_id);
    assert_eq!(moved.outcome, WriteOutcome::Unchanged);
    let url: String = conn
        .query_row("SELECT canonical_url FROM articles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(url, "https://e.org/new");

    // Un nouvel article à l'ancienne URL obtient un id distinct (pas de collision).
    let fresh = upsert_item(&conn, SRC, &item("https://e.org/old", Some("g2"), "y"), NOW).unwrap();
    assert_eq!(fresh.outcome, WriteOutcome::New);
    assert_ne!(fresh.article_id, a.article_id);
    assert!(fresh.article_id.ends_with("-2"));
}

#[test]
fn reused_external_id_for_a_known_url_does_not_merge_articles() {
    let conn = db();
    let a = upsert_item(&conn, SRC, &item("https://e.org/a", Some("g1"), "a"), NOW).unwrap();
    let b = upsert_item(&conn, SRC, &item("https://e.org/b", Some("g2"), "b"), NOW).unwrap();
    let reused = upsert_item(&conn, SRC, &item("https://e.org/b", Some("g1"), "b"), NOW).unwrap();
    assert_eq!(reused.article_id, b.article_id, "l'URL l'emporte");
    assert_ne!(reused.article_id, a.article_id);
    let title_a: String = conn
        .query_row(
            "SELECT canonical_url FROM articles WHERE id = ?1",
            [&a.article_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title_a, "https://e.org/a");
}

#[test]
fn external_id_already_used_is_not_copied_to_another_sighting() {
    let conn = db();
    upsert_item(&conn, SRC, &item("https://e.org/a", Some("g1"), "a"), NOW).unwrap();
    upsert_item(&conn, SRC, &item("https://e.org/b", None, "b"), NOW).unwrap();
    // `b` revient avec l'identifiant de `a` : pas de violation de l'index unique.
    upsert_item(&conn, SRC, &item("https://e.org/b", Some("g1"), "b"), NOW).unwrap();
    assert_eq!(
        count(
            &conn,
            "SELECT COUNT(*) FROM article_sightings WHERE external_id = 'g1'"
        ),
        1
    );
}

#[test]
fn only_the_primary_source_moves_the_canonical_url() {
    let conn = db();
    let other = "openai-developers-codex";
    let a = upsert_item(&conn, SRC, &item("https://e.org/u1", Some("s1"), "x"), NOW).unwrap();
    upsert_item(
        &conn,
        other,
        &item("https://e.org/u1", Some("t1"), "x"),
        NOW,
    )
    .unwrap();
    upsert_item(&conn, SRC, &item("https://e.org/u2", Some("s1"), "x"), NOW).unwrap();
    for _ in 0..2 {
        upsert_item(
            &conn,
            other,
            &item("https://e.org/u1", Some("t1"), "x"),
            NOW,
        )
        .unwrap();
        upsert_item(&conn, SRC, &item("https://e.org/u2", Some("s1"), "x"), NOW).unwrap();
    }
    let url: String = conn
        .query_row(
            "SELECT canonical_url FROM articles WHERE id = ?1",
            [&a.article_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        url, "https://e.org/u2",
        "stable, imposée par la source principale"
    );
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 1);
}

#[test]
fn identical_long_content_under_another_url_is_a_duplicate() {
    let conn = db();
    let long = "agent ".repeat(60);
    let a = upsert_item(&conn, SRC, &item("https://e.org/a", None, &long), NOW).unwrap();
    let mirror = upsert_item(
        &conn,
        "openai-developers-codex",
        &item("https://mirror.org/x", None, &long),
        NOW,
    )
    .unwrap();
    assert_eq!(mirror.article_id, a.article_id);
    assert_eq!(mirror.outcome, WriteOutcome::Duplicate);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 1);
}

#[test]
fn identical_short_content_is_not_merged() {
    let conn = db();
    upsert_item(&conn, SRC, &item("https://e.org/a", None, "court"), NOW).unwrap();
    let other = upsert_item(
        &conn,
        "openai-developers-codex",
        &item("https://e.org/b", None, "court"),
        NOW,
    )
    .unwrap();
    assert_eq!(other.outcome, WriteOutcome::New);
}

#[test]
fn very_similar_titles_from_another_source_are_flagged_not_merged() {
    let conn = db();
    let titled = |url: &str, title: &str| NormalizedItem {
        title: title.into(),
        content_hash: content_hash(title, url),
        ..item(url, None, url)
    };
    let a = upsert_item(
        &conn,
        SRC,
        &titled(
            "https://e.org/a",
            "Claude Code adds lifecycle hooks for agents",
        ),
        NOW,
    )
    .unwrap();
    let b = upsert_item(
        &conn,
        "openai-developers-codex",
        &titled(
            "https://other.org/b",
            "Claude Code adds lifecycle hooks for agents!",
        ),
        NOW,
    )
    .unwrap();
    let flagged =
        observatory::store::articles::flag_similar_title(&conn, &b.article_id, NOW).unwrap();
    assert_eq!(flagged, Some(a.article_id));
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 2);

    let c = upsert_item(
        &conn,
        "openai-developers-codex",
        &titled("https://other.org/c", "Something else entirely about MCP"),
        NOW,
    )
    .unwrap();
    assert_eq!(
        observatory::store::articles::flag_similar_title(&conn, &c.article_id, NOW).unwrap(),
        None
    );
}

#[test]
fn same_source_moving_a_long_post_without_external_id_is_followed() {
    let conn = db();
    let long = "harness ".repeat(40);
    let a = upsert_item(
        &conn,
        SRC,
        &item("https://e.org/old-slug", None, &long),
        NOW,
    )
    .unwrap();
    let moved = upsert_item(
        &conn,
        SRC,
        &item("https://e.org/new-slug", None, &long),
        NOW,
    )
    .unwrap();
    assert_eq!(moved.article_id, a.article_id);
    let url: String = conn
        .query_row("SELECT canonical_url FROM articles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(url, "https://e.org/new-slug");
    // Une modification ultérieure à la nouvelle URL est une version, pas un nouvel article.
    let edited = upsert_item(
        &conn,
        SRC,
        &item("https://e.org/new-slug", None, "modifié"),
        NOW,
    )
    .unwrap();
    assert_eq!(edited.outcome, WriteOutcome::Updated);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM articles"), 1);
}
