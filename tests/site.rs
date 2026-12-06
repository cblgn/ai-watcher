//! Tests de génération du site statique (M3 : `observatory build` et Zola).

use std::path::Path;

use observatory::config::Config;
use observatory::domain::{ContentKind, RawItem, TrustLevel};
use observatory::pipeline::classify::Classifier;
use observatory::pipeline::normalize::{self, EXCERPT_MAX_CHARS};
use observatory::pipeline::score;
use observatory::site;
use observatory::store;
use observatory::store::articles;
use rusqlite::Connection;
use url::Url;

const NOW: &str = "2026-12-04T05:17:00Z";

fn seeded_db() -> (Connection, Config) {
    let mut config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut community = config.sources[0].clone();
    community.id = "hn-community".into();
    community.name = "Hacker News".into();
    community.trust_level = TrustLevel::Community;
    config.sources.push(community);

    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    let classifier = Classifier::new(&config.topics);
    let base = Url::parse("https://www.anthropic.com/engineering").unwrap();

    // Article primaire
    let raw = RawItem {
        url: "https://www.anthropic.com/engineering/building-effective-agents".into(),
        external_id: Some("eng-1".into()),
        title: "Building effective agents with MCP".into(),
        kind: ContentKind::Post,
        published_at: Some("2026-12-01T10:00:00Z".into()),
        updated_at: None,
        text: "Patterns for building reliable coding agents with Claude Code and MCP.".into(),
        author: Some("Anthropic".into()),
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

    // Article communautaire avec un texte très long (pour vérifier la borne d'extrait)
    let long_raw = RawItem {
        url: "https://news.ycombinator.com/item?id=42".into(),
        external_id: Some("42".into()),
        title: "Show HN: Agentic workflow runner".into(),
        kind: ContentKind::Discussion,
        published_at: Some("2026-12-02T12:00:00Z".into()),
        updated_at: None,
        text: "mot ".repeat(1_000),
        author: None,
    };
    let long_item = normalize::normalize_item(&long_raw, &base).unwrap();
    let w2 = articles::upsert_item(&conn, "hn-community", &long_item, NOW).unwrap();
    score::rescore_article(&conn, &w2.article_id).unwrap();

    // Simuler un état dégradé sur une source
    store::runs::update_source_state(
        &conn,
        "anthropic-changelog",
        NOW,
        &store::runs::StateOutcome::Blocked {
            error: "HTTP 403".into(),
        },
    )
    .unwrap();

    (conn, config)
}

#[test]
fn build_generates_deterministic_front_matter_snapshot_and_bounded_excerpts() {
    let (conn, config) = seeded_db();
    let tmp = tempfile::tempdir().unwrap();
    let report = site::build(&conn, tmp.path()).unwrap();

    assert_eq!(report.articles, 2);
    assert_eq!(report.sources, config.sources.len());

    let primary_id =
        normalize::article_id("https://www.anthropic.com/engineering/building-effective-agents");
    let primary_path = tmp.path().join(format!("articles/2026/12/{primary_id}.md"));
    let primary_md = std::fs::read_to_string(&primary_path).unwrap();

    // Snapshot structurel du front matter TOML généré
    assert!(primary_md.starts_with("+++\n"));
    assert!(primary_md.ends_with("+++\n"));
    let toml_body = primary_md
        .strip_prefix("+++\n")
        .unwrap()
        .strip_suffix("+++\n")
        .unwrap();
    let parsed: toml::Value = toml::from_str(toml_body).expect("front matter TOML valide");
    assert_eq!(
        parsed["title"].as_str(),
        Some("Building effective agents with MCP")
    );
    assert_eq!(parsed["date"].as_str(), Some("2026-12-01T10:00:00Z"));
    assert_eq!(parsed["slug"].as_str(), Some(primary_id.as_str()));
    assert_eq!(
        parsed["extra"]["original_url"].as_str(),
        Some("https://www.anthropic.com/engineering/building-effective-agents")
    );
    assert_eq!(parsed["extra"]["trust_level"].as_str(), Some("primary"));
    assert_eq!(parsed["extra"]["is_community"].as_bool(), Some(false));
    assert_eq!(parsed["extra"]["first_seen_at"].as_str(), Some(NOW));
    assert_eq!(parsed["extra"]["month"].as_str(), Some("2026-12"));
    let topics: Vec<&str> = parsed["taxonomies"]["topics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(topics.contains(&"mcp"), "{topics:?}");
    assert!(topics.contains(&"claude-code"), "{topics:?}");

    // Vérifier qu'un second build produit exactement les mêmes octets (déterminisme)
    let tmp2 = tempfile::tempdir().unwrap();
    site::build(&conn, tmp2.path()).unwrap();
    assert_eq!(
        primary_md,
        std::fs::read_to_string(
            tmp2.path()
                .join(format!("articles/2026/12/{primary_id}.md"))
        )
        .unwrap()
    );

    // Vérifier la borne d'extrait (ADR-0007 : aucun texte intégral) et le drapeau communautaire
    let comm_id = normalize::article_id("https://news.ycombinator.com/item?id=42");
    let comm_md =
        std::fs::read_to_string(tmp.path().join(format!("articles/2026/12/{comm_id}.md"))).unwrap();
    let comm_toml: toml::Value = toml::from_str(
        comm_md
            .strip_prefix("+++\n")
            .unwrap()
            .strip_suffix("+++\n")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(comm_toml["extra"]["is_community"].as_bool(), Some(true));
    assert_eq!(
        comm_toml["taxonomies"]["trust"][0].as_str(),
        Some("community")
    );
    let ex = comm_toml["extra"]["excerpt"].as_str().unwrap();
    assert!(
        ex.chars().count() <= EXCERPT_MAX_CHARS,
        "extrait trop long : {} > {EXCERPT_MAX_CHARS}",
        ex.chars().count()
    );

    // Vérifier la page « État des sources »
    let sources_md = std::fs::read_to_string(tmp.path().join("etat-sources/_index.md")).unwrap();
    assert!(sources_md.contains("anthropic-changelog"));
    assert!(sources_md.contains("blocked"));
    assert!(sources_md.contains("HTTP 403"));
}

#[test]
fn build_enforces_excerpt_cap_even_if_database_contains_oversized_text() {
    let (conn, _) = seeded_db();
    let huge = "a".repeat(5_000);
    conn.execute("UPDATE article_versions SET excerpt = ?1", [&huge])
        .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();

    for entry in walk_md(&tmp.path().join("articles")) {
        let content = std::fs::read_to_string(&entry).unwrap();
        if entry.file_name().is_some_and(|n| n == "_index.md") {
            continue;
        }
        let body = content
            .strip_prefix("+++\n")
            .unwrap()
            .strip_suffix("+++\n")
            .unwrap();
        let parsed: toml::Value = toml::from_str(body).unwrap();
        let ex = parsed["extra"]["excerpt"].as_str().unwrap_or("");
        assert!(ex.chars().count() <= EXCERPT_MAX_CHARS);
    }
}

fn walk_md(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            out.extend(walk_md(&p));
        } else if p.extension().is_some_and(|e| e == "md") {
            out.push(p);
        }
    }
    out
}

#[test]
fn zola_build_and_pagefind_succeed_with_seeded_articles() {
    if std::process::Command::new("zola")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let (conn, _) = seeded_db();
    let tmp = tempfile::tempdir().unwrap();
    let site_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("site");
    copy_dir_all(&site_src, tmp.path());

    site::build(&conn, &tmp.path().join("content")).unwrap();

    let zola_out = std::process::Command::new("zola")
        .args(["--root", tmp.path().to_str().unwrap(), "build"])
        .output()
        .expect("exécution de zola");
    let stdout = String::from_utf8_lossy(&zola_out.stdout);
    let stderr = String::from_utf8_lossy(&zola_out.stderr);
    assert!(
        zola_out.status.success(),
        "zola build a échoué :\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        !stderr.contains("Warning") && !stdout.contains("Warning"),
        "zola build a émis un avertissement :\nstdout: {stdout}\nstderr: {stderr}"
    );

    let public = tmp.path().join("public");
    let index_html = std::fs::read_to_string(public.join("index.html")).unwrap();
    assert!(index_html.contains("Building effective agents with MCP"));
    assert!(index_html.contains("Signal communautaire"));

    let primary_id =
        normalize::article_id("https://www.anthropic.com/engineering/building-effective-agents");
    let article_html =
        std::fs::read_to_string(public.join(format!("articles/2026/12/{primary_id}/index.html")))
            .unwrap();
    assert!(
        article_html.contains("https://www.anthropic.com/engineering/building-effective-agents")
    );
    assert!(article_html.contains("data-pagefind-body"));
    assert!(article_html.contains("data-pagefind-filter=\"confiance\""));
    assert!(article_html.contains("data-pagefind-filter=\"mois\""));

    if std::process::Command::new("pagefind")
        .arg("--version")
        .output()
        .is_ok()
    {
        let pf = std::process::Command::new("pagefind")
            .args(["--site", public.to_str().unwrap()])
            .output()
            .expect("exécution de pagefind");
        assert!(
            pf.status.success(),
            "pagefind a échoué : {}",
            String::from_utf8_lossy(&pf.stderr)
        );
        assert!(public.join("pagefind/pagefind-ui.js").is_file());
    }
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "content" || name == "public" {
            continue;
        }
        let target = dst.join(name);
        if entry.file_type().unwrap().is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn front_matter_escapes_delimiters_and_handles_invalid_dates() {
    let (conn, _) = seeded_db();
    conn.execute(
        "UPDATE source_state SET last_error = ?1 WHERE source_id = 'anthropic-changelog'",
        ["erreur\n+++\n# injection"],
    )
    .unwrap();
    conn.execute("UPDATE articles SET published_at = ?1", ["2026é0-invalid"])
        .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let report = site::build(&conn, tmp.path()).unwrap();
    assert_eq!(report.articles, 2);

    // Le délimiteur `+++` ne doit apparaître qu'au début et à la fin du fichier.
    let sources_md = std::fs::read_to_string(tmp.path().join("etat-sources/_index.md")).unwrap();
    assert_eq!(sources_md.matches("\n+++\n").count(), 1);
    assert!(tmp.path().join("articles/0000/00").is_dir());
}

#[test]
fn restore_from_export_produces_byte_identical_site() {
    let (conn, _) = seeded_db();
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let site_before = tmp.path().join("site-before");
    let site_after = tmp.path().join("site-after");

    site::build(&conn, &site_before).unwrap();
    let exp1 = store::export(&conn, &data_dir).unwrap();
    assert!(exp1.files_written > 0);
    // Un second export sans changement n'écrit aucun fichier (aucun commit / déploiement).
    let exp2 = store::export(&conn, &data_dir).unwrap();
    assert_eq!(exp2.files_written, 0);
    assert_eq!(exp2.files_removed, 0);

    // Base neuve reconstruite depuis l'export JSONL.
    let mut restored = store::open_in_memory().unwrap();
    store::import(&mut restored, &data_dir).unwrap();
    site::build(&restored, &site_after).unwrap();

    let before_files = collect_relative_files(&site_before, &site_before);
    let after_files = collect_relative_files(&site_after, &site_after);
    assert_eq!(before_files, after_files);
}

fn collect_relative_files(root: &Path, dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut map = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            map.extend(collect_relative_files(root, &p));
        } else {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            map.insert(rel, std::fs::read(&p).unwrap());
        }
    }
    map
}

#[test]
fn releases_and_changelogs_are_separated_from_articles_feed() {
    let (conn, _) = seeded_db();
    let base = Url::parse("https://github.com/").unwrap();
    let rel = RawItem {
        url: "https://github.com/openai/codex/releases/tag/v1.0.0".into(),
        external_id: Some("rel-100".into()),
        title: "codex v1.0.0".into(),
        kind: ContentKind::Release,
        published_at: Some("2026-12-03T10:00:00Z".into()),
        updated_at: None,
        text: "Stable release.".into(),
        author: None,
    };
    let item = normalize::normalize_item(&rel, &base).unwrap();
    let w = articles::upsert_item(&conn, "github-codex-releases", &item, NOW).unwrap();
    score::rescore_article(&conn, &w.article_id).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();

    let rel_id = w.article_id;
    assert!(
        tmp.path()
            .join(format!("releases/2026/12/{rel_id}.md"))
            .is_file()
    );
    assert!(
        !tmp.path()
            .join(format!("articles/2026/12/{rel_id}.md"))
            .exists()
    );
}

#[test]
fn top_section_sorts_articles_by_descending_score() {
    let (conn, _) = seeded_db();
    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();

    // Dans seeded_db(), l'article primaire (2026-12-01) a un score beaucoup plus élevé que
    // l'article communautaire (2026-12-02), bien qu'il soit plus ancien.
    let top_md = std::fs::read_to_string(tmp.path().join("top/_index.md")).unwrap();
    let pos_primary = top_md
        .find("Building effective agents with MCP")
        .expect("article primaire présent");
    let pos_community = top_md
        .find("Show HN: Agentic workflow runner")
        .expect("article communautaire présent");
    assert!(
        pos_primary < pos_community,
        "l'article le mieux scoré doit apparaître avant l'article plus récent moins scoré"
    );
}

#[test]
fn projects_are_routed_to_projets_and_excluded_from_articles_and_top() {
    let (conn, _) = seeded_db();
    let base = Url::parse("https://github.com/").unwrap();
    let proj = RawItem {
        url: "https://github.com/helderberto/agent-skills".into(),
        external_id: Some("repo-777".into()),
        title: "helderberto/agent-skills".into(),
        kind: ContentKind::Project,
        published_at: Some("2026-12-03T10:00:00Z".into()),
        updated_at: None,
        text: "Battle-tested skills (120 ★ · Markdown)".into(),
        author: Some("helderberto".into()),
    };
    let item = normalize::normalize_item(&proj, &base).unwrap();
    let w = articles::upsert_item(&conn, "github-trending-agent-skills", &item, NOW).unwrap();
    score::rescore_article(&conn, &w.article_id).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();

    let proj_id = w.article_id;
    assert!(
        tmp.path()
            .join(format!("projets/2026/12/{proj_id}.md"))
            .is_file()
    );
    assert!(
        !tmp.path()
            .join(format!("articles/2026/12/{proj_id}.md"))
            .exists()
    );
    let top_md = std::fs::read_to_string(tmp.path().join("top/_index.md")).unwrap();
    assert!(!top_md.contains("helderberto/agent-skills"));
}
