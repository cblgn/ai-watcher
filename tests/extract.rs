//! Extraction sur des réponses réelles enregistrées (tests/fixtures/sources, 5 entrées chacune).

use observatory::collect::{ExtractError, feed, github};
use observatory::domain::ContentKind;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/sources/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

const NO_FILTER: feed::FeedFilter<'static> = feed::FeedFilter {
    include_url_prefix: None,
    keywords: &[],
};

#[test]
fn atom_feed_of_simon_willison() {
    let items = feed::extract(&fixture("simon-willison.atom.xml"), &NO_FILTER).unwrap();
    assert_eq!(items.len(), 5);
    for item in &items {
        assert!(
            item.url.starts_with("https://simonwillison.net/"),
            "{}",
            item.url
        );
        assert!(!item.title.is_empty());
        assert!(item.external_id.is_some());
        assert_eq!(item.kind, ContentKind::Post);
        let date = item
            .published_at
            .as_deref()
            .or(item.updated_at.as_deref())
            .unwrap();
        assert!(date.ends_with('Z') && date.len() == 20, "{date}");
        assert!(!item.text.contains('<'), "texte sans balisage");
    }
}

#[test]
fn rss_feed_filtered_by_keyword() {
    let keywords = vec!["codex".to_owned()];
    let filter = feed::FeedFilter {
        include_url_prefix: None,
        keywords: &keywords,
    };
    let all = feed::extract(&fixture("openai-developers.rss.xml"), &NO_FILTER).unwrap();
    let codex = feed::extract(&fixture("openai-developers.rss.xml"), &filter).unwrap();
    assert_eq!(all.len(), 5);
    assert_eq!(codex.len(), 3, "la fixture contient 3 entrées Codex sur 5");
    assert!(codex.iter().all(|i| {
        format!("{} {} {}", i.url, i.title, i.text)
            .to_lowercase()
            .contains("codex")
    }));
}

#[test]
fn url_prefix_filter() {
    let filter = feed::FeedFilter {
        include_url_prefix: Some("https://nowhere.example/"),
        keywords: &[],
    };
    assert!(
        feed::extract(&fixture("simon-willison.atom.xml"), &filter)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn github_releases_of_claude_code_are_patches() {
    let items = github::extract(
        &fixture("github-claude.releases.json"),
        "anthropics/claude-code",
        true,
        false,
    )
    .unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0].title, "claude-code v2.1.336");
    assert!(items.iter().all(|i| i.kind == ContentKind::ReleasePatch));
    assert!(
        items[0]
            .url
            .starts_with("https://github.com/anthropics/claude-code/releases/tag/")
    );
    assert!(items.iter().all(|i| {
        i.external_id
            .as_deref()
            .is_some_and(|id| id.parse::<u64>().is_ok())
    }));
}

#[test]
fn github_prereleases_are_filtered_by_default_and_kept_when_enabled() {
    // Par défaut (include_prereleases = false) : seules les releases stables sont conservées.
    let stable_only = github::extract(
        &fixture("github-codex.releases.json"),
        "openai/codex",
        true,
        false,
    )
    .unwrap();
    assert_eq!(
        stable_only.len(),
        1,
        "les 4 pré-versions alpha sont filtrées"
    );
    assert_eq!(stable_only[0].kind, ContentKind::Release);

    // Avec include_prereleases = true : les pré-versions sont conservées en ReleasePatch.
    let with_pre = github::extract(
        &fixture("github-codex.releases.json"),
        "openai/codex",
        true,
        true,
    )
    .unwrap();
    let kinds: Vec<ContentKind> = with_pre.iter().map(|i| i.kind).collect();
    assert_eq!(kinds[0], ContentKind::Release, "rust-v0.174.0");
    assert!(
        kinds[1..].iter().all(|k| *k == ContentKind::ReleasePatch),
        "pré-versions alpha"
    );

    let ungrouped = github::extract(
        &fixture("github-codex.releases.json"),
        "openai/codex",
        false,
        true,
    )
    .unwrap();
    assert!(ungrouped.iter().all(|i| i.kind == ContentKind::Release));
}

#[test]
fn malformed_payloads_are_parse_errors() {
    assert!(matches!(
        feed::extract(b"<html>not a feed", &NO_FILTER),
        Err(ExtractError::Parse(_))
    ));
    assert!(matches!(
        github::extract(b"{\"message\":\"Not Found\"}", "a/b", true, false),
        Err(ExtractError::Parse(_))
    ));
}

#[test]
fn plain_text_titles_keep_angle_brackets_and_alternate_link_is_preferred() {
    let atom = br#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>t</title><id>urn:feed</id><updated>2026-12-01T00:00:00Z</updated>
  <entry>
    <title type="text">Using Vec&lt;T&gt; in agents</title>
    <id>urn:1</id><updated>2026-12-01T00:00:00Z</updated>
    <link rel="replies" href="https://example.com/post/comments.atom"/>
    <link rel="alternate" href="https://example.com/post"/>
    <summary type="html">&lt;p&gt;Hello &lt;b&gt;world&lt;/b&gt;&lt;/p&gt;</summary>
  </entry>
</feed>"#;
    let items = feed::extract(atom, &NO_FILTER).unwrap();
    assert_eq!(items[0].title, "Using Vec<T> in agents");
    assert_eq!(items[0].url, "https://example.com/post");
    assert_eq!(items[0].text, "Hello world");
}

#[test]
fn html_list_of_anthropic_engineering_uses_repository_selectors() {
    let config = observatory::config::Config::load(std::path::Path::new(&format!(
        "{}/config",
        env!("CARGO_MANIFEST_DIR")
    )))
    .unwrap();
    let source = config.source("anthropic-engineering").unwrap();
    let page = observatory::collect::http::FetchedPage {
        status: 200,
        final_url: url::Url::parse(&source.url).unwrap(),
        content_type: Some("text/html".into()),
        body: fixture("anthropic-engineering.html"),
        validators: Default::default(),
    };
    let items = observatory::collect::extract(source, &page).unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0].title, "Building effective agents");
    assert_eq!(items[0].url, "/engineering/building-effective-agents");
    assert_eq!(
        items[0].published_at.as_deref(),
        Some("2026-12-01T00:00:00Z")
    );
    assert_eq!(items[0].kind, ContentKind::Post);
}

#[test]
fn html_list_of_anthropic_changelog_uses_repository_selectors() {
    let config = observatory::config::Config::load(std::path::Path::new(&format!(
        "{}/config",
        env!("CARGO_MANIFEST_DIR")
    )))
    .unwrap();
    let source = config.source("anthropic-changelog").unwrap();
    let page = observatory::collect::http::FetchedPage {
        status: 200,
        final_url: url::Url::parse(&source.url).unwrap(),
        content_type: Some("text/html".into()),
        body: fixture("anthropic-changelog.html"),
        validators: Default::default(),
    };
    let items = observatory::collect::extract(source, &page).unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0].title, "Claude Code lifecycle hooks improvements");
    assert_eq!(items[0].url, "/changelog/claude-code-hooks-v2");
    assert_eq!(
        items[0].published_at.as_deref(),
        Some("2026-12-03T00:00:00Z")
    );
    assert_eq!(items[0].kind, ContentKind::ChangelogEntry);
}
