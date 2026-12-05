//! Stratégie `sitemap` : parsing XML d'un `<urlset>` et extraction des métadonnées HTML
//! de chaque nouvelle page.

use scraper::{Html, Selector};

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::collapse_whitespace;

use super::ExtractError;
use super::html::parse_flexible_date;

/// Entrée brute d'un sitemap XML (`<url>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SitemapEntry {
    pub url: String,
    pub lastmod: Option<String>,
}

/// Extrait les entrées `<url>` d'un sitemap XML filtrées par `url_prefix`.
pub fn parse_urls(body: &[u8], url_prefix: &str) -> Result<Vec<SitemapEntry>, ExtractError> {
    let xml = String::from_utf8_lossy(body);
    if xml.contains("<sitemapindex") {
        return Err(ExtractError::Parse(
            "index de sitemaps (<sitemapindex>) non pris en charge : pointer directement vers le sitemap feuille".into(),
        ));
    }
    if !xml.contains("<urlset") {
        return Err(ExtractError::Parse(
            "document XML sans balise <urlset>".into(),
        ));
    }

    let mut entries = Vec::new();
    let mut rest = xml.as_ref();
    while let Some(start) = find_open_tag(rest, "url") {
        let after_open = &rest[start..];
        let Some(end) = after_open.find("</url>") else {
            break;
        };
        let block = &after_open[..end];
        rest = &after_open[end + "</url>".len()..];

        let Some(loc) = extract_tag_text(block, "loc") else {
            continue;
        };
        let url = decode_xml_entities(loc.trim());
        if !url.starts_with(url_prefix) {
            continue;
        }
        let lastmod = extract_tag_text(block, "lastmod")
            .map(|s| decode_xml_entities(s.trim()))
            .and_then(|s| parse_flexible_date(&s, None));
        entries.push(SitemapEntry { url, lastmod });
    }
    Ok(entries)
}

/// Extrait les métadonnées d'une page HTML découverte via sitemap.
pub fn extract_page(
    body: &[u8],
    page_url: &str,
    lastmod: Option<&str>,
    kind: ContentKind,
) -> Option<RawItem> {
    let html = String::from_utf8_lossy(body);
    let doc = Html::parse_document(&html);

    let canonical = select_attr(&doc, "link[rel='canonical']", "href")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let title = select_attr(&doc, "meta[property='og:title']", "content")
        .or_else(|| select_attr(&doc, "meta[name='twitter:title']", "content"))
        .or_else(|| select_text(&doc, "title"))
        .or_else(|| select_text(&doc, "h1"))
        .map(|t| collapse_whitespace(&t))
        .filter(|t| !t.is_empty())?;

    let description = select_attr(&doc, "meta[name='description']", "content")
        .or_else(|| select_attr(&doc, "meta[property='og:description']", "content"))
        .or_else(|| select_text(&doc, "article p"))
        .or_else(|| select_text(&doc, "main p"))
        .map(|d| collapse_whitespace(&d))
        .unwrap_or_default();

    let published_at = select_attr(&doc, "meta[property='article:published_time']", "content")
        .or_else(|| select_attr(&doc, "meta[name='date']", "content"))
        .or_else(|| select_attr(&doc, "time[datetime]", "datetime"))
        .and_then(|raw| parse_flexible_date(&raw, None))
        .or_else(|| lastmod.map(str::to_owned));

    let author = select_attr(&doc, "meta[name='author']", "content")
        .map(|a| collapse_whitespace(&a))
        .filter(|a| !a.is_empty());

    Some(RawItem {
        url: canonical.unwrap_or_else(|| page_url.to_owned()),
        external_id: None,
        title,
        kind,
        published_at,
        updated_at: lastmod.map(str::to_owned),
        text: description,
        author,
    })
}

fn select_attr(doc: &Html, selector: &str, attr: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    doc.select(&sel)
        .find_map(|el| el.value().attr(attr))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn select_text(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    let el = doc.select(&sel).next()?;
    let text = collapse_whitespace(&el.text().collect::<Vec<_>>().join(" "));
    (!text.is_empty()).then_some(text)
}

/// Retourne l'offset juste après `<tag...>` (évite de matcher `<urlset>` pour `url`).
fn find_open_tag(xml: &str, tag: &str) -> Option<usize> {
    let prefix = format!("<{tag}");
    let mut offset = 0;
    while let Some(pos) = xml[offset..].find(&prefix) {
        let abs = offset + pos;
        let after = abs + prefix.len();
        let next = xml[after..].chars().next();
        if matches!(next, Some('>' | ' ' | '\t' | '\n' | '\r')) {
            let close = xml[after..].find('>')?;
            return Some(after + close + 1);
        }
        offset = after;
    }
    None
}

fn extract_tag_text<'a>(block: &'a str, tag: &str) -> Option<&'a str> {
    let start = find_open_tag(block, tag)?;
    let close = format!("</{tag}>");
    let end = block[start..].find(&close)?;
    let raw = block[start..start + end].trim();
    if let Some(stripped) = raw
        .strip_prefix("<![CDATA[")
        .and_then(|s| s.strip_suffix("]]>"))
    {
        Some(stripped)
    } else {
        Some(raw)
    }
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_urlset_and_filters_by_prefix() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
        <urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
          <url>
            <loc>https://example.com/blog/agent-evals?a=1&amp;b=2</loc>
            <lastmod>2026-11-28</lastmod>
          </url>
          <url>
            <loc>https://example.com/pricing</loc>
            <lastmod>2026-11-01</lastmod>
          </url>
          <url>
            <loc><![CDATA[https://example.com/blog/mcp-spec]]></loc>
            <lastmod>2026-12-01T10:00:00Z</lastmod>
          </url>
        </urlset>"#;
        let entries = parse_urls(xml, "https://example.com/blog/").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0].url,
            "https://example.com/blog/agent-evals?a=1&b=2"
        );
        assert_eq!(entries[0].lastmod.as_deref(), Some("2026-11-28T00:00:00Z"));
        assert_eq!(entries[1].url, "https://example.com/blog/mcp-spec");
        assert_eq!(entries[1].lastmod.as_deref(), Some("2026-12-01T10:00:00Z"));
    }

    #[test]
    fn rejects_sitemapindex_and_non_sitemap_xml() {
        assert!(matches!(
            parse_urls(b"<sitemapindex></sitemapindex>", "https://example.com/"),
            Err(ExtractError::Parse(_))
        ));
        assert!(matches!(
            parse_urls(b"<html>not a sitemap</html>", "https://example.com/"),
            Err(ExtractError::Parse(_))
        ));
    }

    #[test]
    fn extracts_html_page_metadata_with_canonical_and_og_tags() {
        let html = r#"<!doctype html>
        <html>
          <head>
            <title>Fallback title</title>
            <link rel="canonical" href="https://example.com/blog/canonical-slug"/>
            <meta property="og:title" content="Building coding agents"/>
            <meta name="description" content="Retour d'expérience sur les agents."/>
            <meta property="article:published_time" content="2026-11-30T08:00:00Z"/>
            <meta name="author" content="Ada Lovelace"/>
          </head>
          <body><article><p>Corps</p></article></body>
        </html>"#
            .as_bytes();
        let item = extract_page(
            html,
            "https://example.com/blog/raw-slug",
            Some("2026-12-01T00:00:00Z"),
            ContentKind::Post,
        )
        .unwrap();
        assert_eq!(item.url, "https://example.com/blog/canonical-slug");
        assert_eq!(item.title, "Building coding agents");
        assert_eq!(item.text, "Retour d'expérience sur les agents.");
        assert_eq!(item.published_at.as_deref(), Some("2026-11-30T08:00:00Z"));
        assert_eq!(item.updated_at.as_deref(), Some("2026-12-01T00:00:00Z"));
        assert_eq!(item.author.as_deref(), Some("Ada Lovelace"));
    }
}
