//! Stratégie `feed` : RSS, Atom et JSON Feed (feed-rs).

use crate::config::SourceConfig;
use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{rfc3339, text_from_html};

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
        let Some(url) = entry.links.first().map(|l| l.href.clone()) else {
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
            .map(|t| text_from_html(&t.content))
            .unwrap_or_default();
        let body_html = entry
            .content
            .and_then(|c| c.body)
            .or(entry.summary.map(|s| s.content))
            .unwrap_or_default();
        let text = text_from_html(&body_html);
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
