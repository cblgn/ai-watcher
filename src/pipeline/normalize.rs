//! Normalisation des entrées extraites : URL canonique, texte, extrait, empreinte, dates.

use jiff::Timestamp;
use sha2::{Digest, Sha256};
use url::Url;

use crate::domain::{ContentKind, RawItem};

/// Longueur maximale d'un extrait, en caractères (ADR-0007 : pas de texte intégral).
pub const EXCERPT_MAX_CHARS: usize = 600;

/// Paramètres de suivi retirés des URL.
const TRACKING_PARAMS: &[&str] = &["ref", "ref_src", "fbclid", "gclid", "mc_cid", "mc_eid"];

/// Entrée prête à être stockée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedItem {
    pub canonical_url: String,
    /// URL telle que vue dans la source (provenance).
    pub item_url: String,
    pub external_id: Option<String>,
    pub title: String,
    pub kind: ContentKind,
    pub published_at: Option<String>,
    pub updated_at: Option<String>,
    pub excerpt: String,
    pub content_hash: String,
    pub content_length: usize,
    /// Texte complet, utilisé pour la classification puis jeté (jamais stocké).
    pub text: String,
}

/// `None` si l'entrée est inexploitable (URL invalide ou titre vide).
pub fn normalize_item(raw: &RawItem, base: &Url) -> Option<NormalizedItem> {
    let item_url = base.join(raw.url.trim()).ok()?;
    let canonical_url = canonical_url(&item_url)?;
    let title = collapse_whitespace(&raw.title);
    if title.is_empty() {
        return None;
    }
    let text = collapse_whitespace(&raw.text);
    Some(NormalizedItem {
        content_hash: content_hash(&title, &text),
        content_length: text.chars().count(),
        excerpt: excerpt(&text, EXCERPT_MAX_CHARS),
        canonical_url,
        item_url: item_url.to_string(),
        external_id: raw.external_id.clone().filter(|id| !id.trim().is_empty()),
        title,
        kind: raw.kind,
        published_at: raw.published_at.clone(),
        updated_at: raw.updated_at.clone(),
        text,
    })
}

/// https, hôte en minuscules, sans port par défaut, sans fragment ni paramètres de suivi,
/// sans `/` final (sauf la racine).
pub fn canonical_url(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    let mut url = url.clone();
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if matches!(url.port(), Some(80 | 443)) {
        url.set_port(None).ok()?;
    }
    url.set_fragment(None);
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| !k.starts_with("utm_") && !TRACKING_PARAMS.contains(&k.as_ref()))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    let path = url.path().to_owned();
    if path.len() > 1 && path.ends_with('/') {
        url.set_path(path.trim_end_matches('/'));
    }
    Some(url.to_string())
}

/// Identifiant stable d'un article : calculé une seule fois, à la première découverte.
pub fn article_id(canonical_url: &str) -> String {
    format!(
        "a_{}",
        &hex(&Sha256::digest(canonical_url.as_bytes()))[..16]
    )
}

pub fn content_hash(title: &str, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(title.as_bytes());
    hasher.update(b"\n");
    hasher.update(text.as_bytes());
    hex(&hasher.finalize())
}

/// Texte d'un fragment HTML, espaces normalisés.
pub fn text_from_html(html: &str) -> String {
    let fragment = scraper::Html::parse_fragment(html);
    let text: Vec<&str> = fragment.root_element().text().collect();
    collapse_whitespace(&text.join(" "))
}

pub fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Coupe à `max` caractères au plus, sur une frontière de mot, avec « … ».
pub fn excerpt(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let trimmed = match cut.rfind(' ') {
        Some(pos) if pos > max / 2 => &cut[..pos],
        _ => cut.as_str(),
    };
    format!("{}…", trimmed.trim_end_matches([',', ';', ':', '.', ' ']))
}

pub fn rfc3339(ts: Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Date RFC 3339 quelconque → UTC à la seconde.
pub fn parse_date(text: &str) -> Option<String> {
    text.trim().parse::<Timestamp>().ok().map(rfc3339)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canon(url: &str) -> String {
        canonical_url(&Url::parse(url).unwrap()).unwrap()
    }

    #[test]
    fn canonical_urls() {
        assert_eq!(
            canon("http://Example.COM:80/blog/post/?utm_source=x&id=3&ref=hn#comments"),
            "https://example.com/blog/post?id=3"
        );
        assert_eq!(canon("https://example.com/"), "https://example.com/");
        assert_eq!(
            canon("https://example.com/a?utm_medium=rss"),
            "https://example.com/a"
        );
        assert!(canonical_url(&Url::parse("mailto:a@b.c").unwrap()).is_none());
    }

    #[test]
    fn article_ids_are_stable_and_short() {
        let id = article_id("https://example.com/a");
        assert_eq!(id, article_id("https://example.com/a"));
        assert_eq!(id.len(), 18);
        assert_ne!(id, article_id("https://example.com/b"));
    }

    #[test]
    fn excerpts_are_bounded_and_cut_on_words() {
        let text = "mot ".repeat(400);
        let e = excerpt(text.trim(), 600);
        assert!(e.chars().count() <= 600, "{}", e.chars().count());
        assert!(e.ends_with("mot…"));
        assert_eq!(excerpt("court", 600), "court");
        let accented = "é".repeat(700);
        assert_eq!(excerpt(&accented, 600).chars().count(), 600);
    }

    #[test]
    fn html_is_reduced_to_text() {
        assert_eq!(
            text_from_html("<p>Hello <b>agents</b></p>\n<p>&amp; MCP</p><script>x</script>"),
            "Hello agents & MCP x"
        );
    }

    #[test]
    fn dates_are_normalised_to_utc_seconds() {
        assert_eq!(
            parse_date("2026-12-02T10:00:00.123+01:00").as_deref(),
            Some("2026-12-02T09:00:00Z")
        );
        assert_eq!(parse_date("not a date"), None);
    }

    #[test]
    fn items_without_title_or_valid_url_are_rejected() {
        let base = Url::parse("https://example.com/feed").unwrap();
        let raw = RawItem {
            url: "/post".into(),
            external_id: Some(" ".into()),
            title: "  Un   titre ".into(),
            kind: ContentKind::Post,
            published_at: None,
            updated_at: None,
            text: "texte".into(),
            author: None,
        };
        let item = normalize_item(&raw, &base).unwrap();
        assert_eq!(item.canonical_url, "https://example.com/post");
        assert_eq!(item.title, "Un titre");
        assert_eq!(item.external_id, None);
        assert!(
            normalize_item(
                &RawItem {
                    title: " ".into(),
                    ..raw.clone()
                },
                &base
            )
            .is_none()
        );
        assert!(
            normalize_item(
                &RawItem {
                    url: "javascript:x".into(),
                    ..raw
                },
                &base
            )
            .is_none()
        );
    }
}
