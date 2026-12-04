//! Extraction sur des réponses réelles enregistrées (tests/fixtures/sources, 5 entrées chacune).

use observatory::collect::{ExtractError, feed, github, html};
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
fn github_prereleases_are_minor_and_minor_versions_are_releases() {
    let items =
        github::extract(&fixture("github-codex.releases.json"), "openai/codex", true).unwrap();
    let kinds: Vec<ContentKind> = items.iter().map(|i| i.kind).collect();
    assert_eq!(kinds[0], ContentKind::Release, "rust-v0.174.0");
    assert!(
        kinds[1..].iter().all(|k| *k == ContentKind::ReleasePatch),
        "pré-versions alpha"
    );

    let ungrouped = github::extract(
        &fixture("github-codex.releases.json"),
        "openai/codex",
        false,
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
        github::extract(b"{\"message\":\"Not Found\"}", "a/b", true),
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

fn selectors_engineering() -> html::HtmlSelectors<'static> {
    html::HtmlSelectors {
        item: "article[data-listing-row]",
        title: "h3",
        link: "h3 a[href]",
        date: Some("time"),
        date_format: Some("%b %d, %Y"),
        summary: None,
    }
}

#[test]
fn html_list_of_anthropic_engineering() {
    let items = html::extract(
        &fixture("anthropic-engineering.html"),
        &selectors_engineering(),
        ContentKind::Post,
    )
    .unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0].title, "Migrating our Messages API to Rust");
    assert_eq!(items[0].url, "/research/migrating-api-to-rust");
    assert_eq!(
        items[0].published_at.as_deref(),
        Some("2026-11-25T00:00:00Z")
    );
    assert!(
        items
            .iter()
            .all(|i| !i.title.is_empty() && i.url.starts_with('/') && i.published_at.is_some())
    );
}

#[test]
fn html_list_of_claude_changelog_includes_summary_and_product_tags() {
    let selectors = html::HtmlSelectors {
        item: "article[data-post]",
        title: "h2",
        link: "h2 a[href]",
        date: Some("span[class*='postDate']"),
        date_format: Some("%b %d, %Y"),
        summary: Some("div[class*='summary'], div[class*='tags'] a"),
    };
    let items = html::extract(
        &fixture("claude-changelog.html"),
        &selectors,
        ContentKind::ChangelogEntry,
    )
    .unwrap();
    assert_eq!(items.len(), 5);
    let first = &items[0];
    assert_eq!(
        first.title,
        "Control mobile app access for your organization"
    );
    assert_eq!(first.url, "/changelog/control-claude-mobile-access");
    assert_eq!(first.published_at.as_deref(), Some("2026-12-02T00:00:00Z"));
    assert!(first.text.contains("Owners on Team and Enterprise plans"));
    assert!(
        first.text.contains("Admin controls"),
        "étiquettes incluses : {}",
        first.text
    );
    assert!(
        !first.text.contains("Dec 2, 2026"),
        "la date n'est pas dans le résumé"
    );
}

#[test]
fn html_list_prefers_the_datetime_attribute_and_rejects_invalid_selectors() {
    let page = br#"<ul><li class="e"><a href="/x">X</a><time datetime="2026-11-30T08:00:00+01:00">hier</time></li></ul>"#;
    let selectors = html::HtmlSelectors {
        item: "li.e",
        title: "a",
        link: "a",
        date: Some("time"),
        date_format: None,
        summary: None,
    };
    let items = html::extract(page, &selectors, ContentKind::Post).unwrap();
    assert_eq!(
        items[0].published_at.as_deref(),
        Some("2026-11-30T07:00:00Z")
    );
    let broken = html::HtmlSelectors {
        item: "li[",
        ..selectors
    };
    assert!(matches!(
        html::extract(page, &broken, ContentKind::Post),
        Err(ExtractError::Parse(_))
    ));
}
