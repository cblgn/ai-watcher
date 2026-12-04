//! Stratégie `feed` : RSS, Atom et JSON Feed (feed-rs).

use crate::config::SourceConfig;
use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, rfc3339, text_from_html};

use super::ExtractError;

/// Filtres optionnels de la source : préfixe d'URL et mots-clés (URL, titre ou texte).
pub struct FeedFilter<'a> {
    pub include_url_prefix: Option<&'a str>,
    pub keywords: &'a [String],
}

pub fn extract(body: &[u8], filter: &FeedFilter<'_>) -> Result<Vec<RawItem>, ExtractError> {
    let feed = feed_rs::parser::parse(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let keywords: Vec<String> = filter.keywords.iter().map(|k| k.to_lowercase()).collect();
    let mut items = Vec::new();
    for entry in feed.entries {
        // Lien de l'article : `alternate` (ou sans `rel`), pas `replies`, `edit`, `enclosure`…
        let link = entry
            .links
            .iter()
            .find(|l| l.rel.as_deref().is_none_or(|rel| rel == "alternate"))
            .or(entry.links.first());
        let Some(url) = link.map(|l| l.href.clone()) else {
            continue;
        };
        if filter
            .include_url_prefix
            .is_some_and(|prefix| !url.starts_with(prefix))
        {
            continue;
        }
        let title = entry
            .title
            .map(|t| plain_text(t.content_type.as_ref(), &t.content))
            .unwrap_or_default();
        let text = match (entry.content, entry.summary) {
            (Some(content), _) if content.body.is_some() => plain_text(
                content.content_type.as_ref(),
                content.body.as_deref().unwrap_or_default(),
            ),
            (_, Some(summary)) => plain_text(summary.content_type.as_ref(), &summary.content),
            _ => String::new(),
        };
        if !keywords.is_empty() {
            let haystack = format!("{url} {title} {text}").to_lowercase();
            if !keywords.iter().any(|k| haystack.contains(k.as_str())) {
                continue;
            }
        }
        items.push(RawItem {
            url,
            external_id: Some(entry.id),
            title,
            kind: ContentKind::Post,
            published_at: entry.published.map(|d| rfc3339(d.timestamp())),
            updated_at: entry.updated.map(|d| rfc3339(d.timestamp())),
            text,
            author: entry.authors.first().and_then(|a| a.name.clone()),
        });
    }
    Ok(items)
}

/// Texte brut : le HTML est réduit à son texte, le texte simple est gardé tel quel
/// (feed-rs l'a déjà décodé : `Vec<T>` n'est pas une balise).
fn plain_text(content_type: &str, content: &str) -> String {
    if content_type.contains("html") {
        text_from_html(content)
    } else {
        collapse_whitespace(content)
    }
}

impl<'a> FeedFilter<'a> {
    pub fn from_source(source: &'a SourceConfig) -> Self {
        match &source.collection {
            crate::config::CollectionStrategy::Feed {
                include_url_prefix,
                keywords,
                ..
            } => Self {
                include_url_prefix: include_url_prefix.as_deref(),
                keywords,
            },
            _ => Self {
                include_url_prefix: None,
                keywords: &[],
            },
        }
    }
}
