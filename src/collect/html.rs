//! Stratégie `html_list` : extraction d'une page de liste par sélecteurs CSS.

use jiff::civil::Date;
use jiff::fmt::strtime;
use scraper::{ElementRef, Html, Selector};

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, parse_date};

use super::ExtractError;

/// Sélecteurs CSS et format de date d'une source `html_list`.
pub struct HtmlListSpec<'a> {
    pub item: &'a str,
    pub title: &'a str,
    pub link: &'a str,
    pub date: Option<&'a str>,
    pub date_format: Option<&'a str>,
    pub kind: ContentKind,
}

pub fn extract(body: &[u8], spec: &HtmlListSpec<'_>) -> Result<Vec<RawItem>, ExtractError> {
    let item_sel = parse_selector("item", spec.item)?;
    let title_sel = parse_selector("title", spec.title)?;
    let link_sel = parse_selector("link", spec.link)?;
    let date_sel = spec.date.map(|s| parse_selector("date", s)).transpose()?;

    let html = String::from_utf8_lossy(body);
    let document = Html::parse_document(&html);
    let mut items = Vec::new();

    for element in document.select(&item_sel) {
        let Some(title_el) = element.select(&title_sel).next() else {
            continue;
        };
        let title = element_text(title_el);
        if title.is_empty() {
            continue;
        }
        let Some(url) = extract_href(element, &link_sel) else {
            continue;
        };
        let published_at = date_sel
            .as_ref()
            .and_then(|sel| element.select(sel).next())
            .and_then(|el| parse_html_date(el, spec.date_format));

        let text = extract_body_text(element);
        items.push(RawItem {
            url,
            external_id: None,
            title,
            kind: spec.kind,
            published_at,
            updated_at: None,
            text,
            author: None,
        });
    }
    Ok(items)
}

fn parse_selector(field: &str, raw: &str) -> Result<Selector, ExtractError> {
    Selector::parse(raw)
        .map_err(|err| ExtractError::Parse(format!("sélecteur `{field}` invalide : {err}")))
}

fn extract_href(element: ElementRef<'_>, link_sel: &Selector) -> Option<String> {
    element
        .select(link_sel)
        .find_map(|el| {
            el.value()
                .attr("href")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            if link_sel.matches(&element) {
                element
                    .value()
                    .attr("href")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            } else {
                None
            }
        })
        .map(str::to_owned)
}

/// Texte visible d'un élément, en ignorant `<script>` et `<style>`.
pub(crate) fn element_text(element: ElementRef<'_>) -> String {
    let mut buf = String::new();
    collect_visible_text(element, &mut buf);
    collapse_whitespace(&buf)
}

fn collect_visible_text(element: ElementRef<'_>, out: &mut String) {
    if matches!(element.value().name(), "script" | "style" | "noscript") {
        return;
    }
    for child in element.children() {
        match child.value() {
            scraper::Node::Text(t) => {
                out.push_str(t);
                out.push(' ');
            }
            scraper::Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    collect_visible_text(el, out);
                }
            }
            _ => {}
        }
    }
}

fn extract_body_text(element: ElementRef<'_>) -> String {
    element_text(element)
}

/// Essaie l'attribut `datetime`, puis le texte, en RFC 3339, ISO `YYYY-MM-DD`,
/// ou selon `date_format` (`strtime`).
pub(crate) fn parse_html_date(element: ElementRef<'_>, format: Option<&str>) -> Option<String> {
    if let Some(attr) = element.value().attr("datetime")
        && let Some(parsed) = parse_flexible_date(attr, format)
    {
        return Some(parsed);
    }
    let text = element_text(element);
    parse_flexible_date(&text, format)
}

pub(crate) fn parse_flexible_date(raw: &str, format: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rfc) = parse_date(trimmed) {
        return Some(rfc);
    }
    if let Ok(date) = trimmed.parse::<Date>() {
        return Some(format!("{date}T00:00:00Z"));
    }
    if let Some(fmt) = format {
        if let Ok(ts) = strtime::parse(fmt, trimmed).and_then(|tm| tm.to_timestamp()) {
            return Some(crate::pipeline::normalize::rfc3339(ts));
        }
        if let Ok(date) = strtime::parse(fmt, trimmed).and_then(|tm| tm.to_date()) {
            return Some(format!("{date}T00:00:00Z"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_in_rfc3339_iso_and_custom_formats() {
        assert_eq!(
            parse_flexible_date("2026-11-15T14:30:00Z", None).as_deref(),
            Some("2026-11-15T14:30:00Z")
        );
        assert_eq!(
            parse_flexible_date("2026-11-15", None).as_deref(),
            Some("2026-11-15T00:00:00Z")
        );
        assert_eq!(
            parse_flexible_date("Nov 18, 2026", Some("%b %d, %Y")).as_deref(),
            Some("2026-11-18T00:00:00Z")
        );
        assert_eq!(parse_flexible_date("invalide", Some("%b %d, %Y")), None);
    }

    #[test]
    fn rejects_invalid_css_selector() {
        let spec = HtmlListSpec {
            item: "article[[[",
            title: "h2",
            link: "a",
            date: None,
            date_format: None,
            kind: ContentKind::Post,
        };
        assert!(matches!(
            extract(b"<article></article>", &spec),
            Err(ExtractError::Parse(_))
        ));
    }

    #[test]
    fn ignores_script_and_style_content_and_incomplete_items() {
        let html = br#"
        <article class="card">
          <h3>Agentic loops</h3>
          <style>.x { color: red; }</style>
          <script>alert(1)</script>
          <p>Description utile.</p>
          <a href="/blog/loops">Lire</a>
          <time datetime="2026-11-20">20 nov</time>
        </article>
        <article class="card">
          <h3>Sans lien</h3>
        </article>
        "#;
        let spec = HtmlListSpec {
            item: "article.card",
            title: "h3",
            link: "a[href]",
            date: Some("time"),
            date_format: None,
            kind: ContentKind::Post,
        };
        let items = extract(html, &spec).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Agentic loops");
        assert_eq!(items[0].url, "/blog/loops");
        assert_eq!(
            items[0].published_at.as_deref(),
            Some("2026-11-20T00:00:00Z")
        );
        assert!(!items[0].text.contains("alert"));
        assert!(!items[0].text.contains("color: red"));
        assert!(items[0].text.contains("Description utile."));
    }
}
