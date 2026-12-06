//! Stratégie `hn_algolia` : collecte de discussions Hacker News via l'API publique Algolia,
//! filtrées par requête et score minimal (Phase 6).

use serde::Deserialize;

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, parse_date, text_from_html};

use super::ExtractError;

#[derive(Debug, Deserialize)]
struct AlgoliaResponse {
    hits: Vec<AlgoliaHit>,
}

#[derive(Debug, Deserialize)]
struct AlgoliaHit {
    #[serde(rename = "objectID")]
    object_id: String,
    title: Option<String>,
    url: Option<String>,
    author: Option<String>,
    points: Option<u64>,
    num_comments: Option<u64>,
    created_at: Option<String>,
    story_text: Option<String>,
}

/// Construit l'URL d'interrogation de l'API Algolia HN.
pub fn build_query_url(query: &str, min_points: u32, max_hits: u32) -> String {
    let mut url = url::Url::parse("https://hn.algolia.com/api/v1/search_by_date")
        .expect("URL statique valide");
    url.query_pairs_mut()
        .append_pair("tags", "story")
        .append_pair("query", query)
        .append_pair("numericFilters", &format!("points>={min_points}"))
        .append_pair("hitsPerPage", &max_hits.to_string());
    url.to_string()
}

/// Extrait les discussions HN depuis la réponse JSON Algolia.
pub fn extract(body: &[u8], min_points: u32) -> Result<Vec<RawItem>, ExtractError> {
    let resp: AlgoliaResponse =
        serde_json::from_slice(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let mut items = Vec::new();
    for hit in resp.hits {
        let points = hit.points.unwrap_or(0);
        if points < u64::from(min_points) {
            continue;
        }
        let Some(title) = hit
            .title
            .as_deref()
            .map(collapse_whitespace)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let object_id = hit.object_id.trim();
        let hn_url = (!object_id.is_empty())
            .then(|| format!("https://news.ycombinator.com/item?id={object_id}"));
        let Some(url) = hit
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .or(hn_url)
        else {
            continue;
        };
        let comments = hit.num_comments.unwrap_or(0);
        let story = hit
            .story_text
            .as_deref()
            .map(text_from_html)
            .unwrap_or_default();
        let text = if story.is_empty() {
            format!("Discussion Hacker News ({points} points, {comments} commentaires).")
        } else {
            format!("{story} ({points} points, {comments} commentaires)")
        };

        items.push(RawItem {
            url,
            external_id: (!object_id.is_empty()).then(|| object_id.to_owned()),
            title,
            kind: ContentKind::Discussion,
            published_at: hit.created_at.as_deref().and_then(parse_date),
            updated_at: None,
            text,
            author: hit
                .author
                .as_deref()
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .map(str::to_owned),
        });
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_encoded_algolia_query_url() {
        let url = build_query_url("claude code", 50, 20);
        assert!(url.starts_with("https://hn.algolia.com/api/v1/search_by_date?"));
        assert!(url.contains("query=claude+code"));
        assert!(url.contains("points%3E%3D50"));
        assert!(url.contains("hitsPerPage=20"));
    }

    #[test]
    fn extracts_hits_and_filters_below_min_points() {
        let payload = br#"{
          "hits": [
            {
              "objectID": "42001",
              "title": "Building MCP servers in Rust",
              "url": "https://example.com/mcp-rust",
              "author": "alice",
              "points": 120,
              "num_comments": 45,
              "created_at": "2026-12-03T11:00:00.000Z"
            },
            {
              "objectID": "42002",
              "title": "Low score post",
              "url": "https://example.com/low",
              "points": 10,
              "num_comments": 2,
              "created_at": "2026-12-03T12:00:00.000Z"
            },
            {
              "objectID": "42003",
              "title": "Ask HN: Best AGENTS.md practices?",
              "url": null,
              "author": "bob",
              "points": 85,
              "num_comments": 60,
              "created_at": "2026-12-03T13:00:00.000Z",
              "story_text": "<p>How do you keep it short?</p>"
            }
          ]
        }"#;
        let items = extract(payload, 50).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].external_id.as_deref(), Some("42001"));
        assert_eq!(items[0].kind, ContentKind::Discussion);
        assert_eq!(
            items[0].published_at.as_deref(),
            Some("2026-12-03T11:00:00Z")
        );
        assert_eq!(items[1].url, "https://news.ycombinator.com/item?id=42003");
        assert!(items[1].text.contains("How do you keep it short?"));
    }
}
