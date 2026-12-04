use std::fs;
use std::path::{Path, PathBuf};

use observatory::config::{Config, ConfigError, Severity};

fn repo_config_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("config")
}

fn errors(config: &Config) -> Vec<(String, String)> {
    config
        .validate()
        .into_iter()
        .filter(|i| i.severity == Severity::Error)
        .map(|i| (i.location, i.message))
        .collect()
}

/// Copie la configuration du dépôt dans un répertoire temporaire en remplaçant `sources.toml`.
fn config_with_sources(sources_toml: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in ["settings.toml", "topics.toml"] {
        fs::copy(repo_config_dir().join(file), dir.path().join(file)).unwrap();
    }
    fs::write(dir.path().join("sources.toml"), sources_toml).unwrap();
    dir
}

#[test]
fn repository_config_has_no_errors() {
    let config = Config::load(&repo_config_dir()).unwrap();
    assert_eq!(errors(&config), Vec::new());
    assert!(config.sources.len() >= 5);
}

#[test]
fn invalid_config_reports_every_problem() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-invalid");
    let config = Config::load(&dir).unwrap();
    let errors = errors(&config);
    let expected = [
        ("settings.http.user_agent", "vide"),
        ("settings.http.timeout_secs", "supérieur à 0"),
        ("topics[mcp].id", "dupliqué"),
        ("topics[orphan].parent", "parent inconnu"),
        ("sources[dup].id", "dupliqué"),
        ("sources[dup].url", "URL invalide"),
        ("sources[dup].priority", "entre 1 et 3"),
        ("sources[dup].topics", "thème inconnu « unknown-topic »"),
        ("sources[dup].update_frequency", "daily"),
        ("sources[dup].collection.repo", "propriétaire/dépôt"),
        ("sources[html-without-selectors].url", "http(s)"),
        (
            "sources[html-without-selectors].collection.item",
            "sélecteur CSS manquant",
        ),
        (
            "sources[html-without-selectors].collection.title",
            "sélecteur CSS manquant",
        ),
    ];
    for (location, fragment) in expected {
        assert!(
            errors
                .iter()
                .any(|(l, m)| l == location && m.contains(fragment)),
            "anomalie attendue absente : {location} / {fragment}\nobtenu : {errors:#?}"
        );
    }
    assert_eq!(
        errors.len(),
        expected.len(),
        "anomalies inattendues : {errors:#?}"
    );
}

#[test]
fn unknown_strategy_is_rejected_when_loading() {
    let dir = config_with_sources(
        r#"
[[sources]]
id = "x"
name = "X"
url = "https://example.com/"
type = "blog"
category = "media"
trust_level = "secondary"
priority = 1
enabled = true
topics = ["mcp"]
update_frequency = "1d"
[sources.collection]
strategy = "headless_browser"
"#,
    );
    let err = Config::load(dir.path()).unwrap_err();
    assert!(matches!(err, ConfigError::Parse { .. }));
    assert!(format!("{:#}", anyhow::Error::from(err)).contains("headless_browser"));
}

#[test]
fn misspelled_field_is_rejected_when_loading() {
    let dir = config_with_sources(
        r#"
[[sources]]
id = "x"
name = "X"
url = "https://example.com/"
type = "blog"
category = "media"
trust = "secondary"
priority = 1
enabled = true
topics = ["mcp"]
update_frequency = "1d"
[sources.collection]
strategy = "feed"
url = "https://example.com/feed"
"#,
    );
    let err = format!(
        "{:#}",
        anyhow::Error::from(Config::load(dir.path()).unwrap_err())
    );
    assert!(err.contains("trust"), "{err}");
}

#[test]
fn sitemap_strategy_and_invalid_css_selectors_are_rejected() {
    let dir = config_with_sources(
        r#"
[[sources]]
id = "sm"
name = "Sitemap"
url = "https://example.com/"
type = "blog"
category = "media"
trust_level = "secondary"
priority = 1
enabled = true
topics = []
update_frequency = "1d"
[sources.collection]
strategy = "sitemap"
sitemap_url = "https://example.com/sitemap.xml"
url_prefix = "https://example.com/blog/"

[[sources]]
id = "css"
name = "CSS"
url = "https://example.com/"
type = "blog"
category = "media"
trust_level = "secondary"
priority = 1
enabled = true
topics = []
update_frequency = "1d"
[sources.collection]
strategy = "html_list"
item = "article["
title = "h2"
link = "a"
summary = "p:::"
"#,
    );
    let config = Config::load(dir.path()).unwrap();
    let errors = errors(&config);
    let locations: Vec<&str> = errors.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        locations,
        vec![
            "sources[sm].collection.strategy",
            "sources[css].collection.item",
            "sources[css].collection.summary"
        ],
        "{errors:#?}"
    );
}
