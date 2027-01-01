//! Stratégie `x_account` : posts d'un compte X (Twitter) via l'API officielle v2
//! `api.x.com/2/tweets/search/recent` (ADR-0008).
//!
//! L'API est facturée au post lu : réponses, reposts et posts hors mots-clés sont exclus
//! dans la requête elle-même, et aucun objet supplémentaire (auteur, média) n'est demandé.
//! Le texte d'un post sert à classer puis est jeté : il n'est ni stocké ni publié.

use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, parse_date, rfc3339};

use super::ExtractError;

pub const API_HOST: &str = "api.x.com";
/// Longueur maximale d'une requête de recherche (offre à l'usage).
pub const MAX_QUERY_CHARS: usize = 512;

/// L'API refuse un `start_time` de plus de 7 jours ; marge pour la durée de l'exécution.
const LOOKBACK: SignedDuration = SignedDuration::from_mins(7 * 24 * 60 - 10);
/// Recouvrement avec la collecte précédente : rattrape les posts indexés en retard.
const OVERLAP: SignedDuration = SignedDuration::from_hours(1);

#[derive(Debug, Deserialize)]
struct SearchResponse {
    /// Absent quand aucun post ne correspond.
    #[serde(default)]
    data: Vec<Post>,
    meta: Option<Meta>,
    #[serde(default)]
    errors: Vec<Problem>,
}

#[derive(Debug, Deserialize)]
struct Meta {}

#[derive(Debug, Deserialize)]
struct Problem {
    title: Option<String>,
    detail: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Post {
    id: String,
    text: String,
    created_at: Option<String>,
    /// Texte complet d'un post long, `text` étant alors tronqué.
    note_post: Option<NotePost>,
}

#[derive(Debug, Deserialize)]
struct NotePost {
    text: Option<String>,
}

pub fn is_valid_username(name: &str) -> bool {
    (1..=15).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn search_query(username: &str, keywords: &[String]) -> String {
    let mut query = format!("from:{username} -is:retweet -is:reply");
    if !keywords.is_empty() {
        let terms: Vec<String> = keywords
            .iter()
            .map(|k| format!("\"{}\"", k.trim()))
            .collect();
        query.push_str(&format!(" ({})", terms.join(" OR ")));
    }
    query
}

/// URL de recherche ; sans `start_time`, l'API remonte sur 7 jours.
pub fn build_query_url(username: &str, keywords: &[String], max_posts: u32) -> String {
    let mut url = url::Url::parse(&format!("https://{API_HOST}/2/tweets/search/recent"))
        .expect("URL statique valide");
    url.query_pairs_mut()
        .append_pair("query", &search_query(username, keywords))
        .append_pair("max_results", &max_posts.clamp(10, 100).to_string())
        .append_pair("sort_order", "recency")
        .append_pair("post.fields", "created_at,note_post");
    url.to_string()
}

/// Limite la recherche aux posts parus depuis la dernière collecte réussie, pour ne pas
/// payer deux fois les mêmes.
pub fn with_start_time(url: &str, last_success_at: Option<&str>, now: Timestamp) -> String {
    let Some(last) = last_success_at.and_then(|t| t.parse::<Timestamp>().ok()) else {
        return url.to_owned();
    };
    let start = (last - OVERLAP).max(now - LOOKBACK);
    let Ok(mut url) = url::Url::parse(url) else {
        return url.to_owned();
    };
    url.query_pairs_mut()
        .append_pair("start_time", &rfc3339(start));
    url.to_string()
}

pub fn extract(
    body: &[u8],
    username: &str,
    display_name: &str,
) -> Result<Vec<RawItem>, ExtractError> {
    let response: SearchResponse =
        serde_json::from_slice(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    if response.data.is_empty() && (response.meta.is_none() || !response.errors.is_empty()) {
        // Réponse 200 sans résultat ni décompte : une erreur, pas une absence de posts.
        let reason = response
            .errors
            .into_iter()
            .find_map(|p| p.detail.or(p.title))
            .unwrap_or_else(|| "réponse de l'API X sans `data` ni `meta`".to_owned());
        return Err(ExtractError::Parse(reason));
    }
    let mut items = Vec::new();
    for post in response.data {
        let id = post.id.trim();
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let published_at = post.created_at.as_deref().and_then(parse_date);
        let text = post.note_post.and_then(|n| n.text).unwrap_or(post.text);
        items.push(RawItem {
            url: format!("https://x.com/{username}/status/{id}"),
            external_id: Some(id.to_owned()),
            title: title(username, display_name, published_at.as_deref()),
            kind: ContentKind::Discussion,
            published_at,
            updated_at: None,
            text: collapse_whitespace(&text),
            author: Some(display_name.to_owned()),
        });
    }
    Ok(items)
}

/// Titre sans contenu du post : « Nom (@compte) sur X, 24/12/2026 à 14:05 UTC ».
fn title(username: &str, display_name: &str, published_at: Option<&str>) -> String {
    let when = published_at
        .and_then(|t| t.parse::<Timestamp>().ok())
        .map(|t| t.strftime(", %d/%m/%Y à %H:%M UTC").to_string())
        .unwrap_or_default();
    format!("{display_name} (@{username}) sur X{when}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(url: &str, name: &str) -> Option<String> {
        url::Url::parse(url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    }

    #[test]
    fn query_excludes_replies_and_reposts_and_filters_by_keyword() {
        let url = build_query_url("bcherny", &["claude code".into(), "mcp".into()], 10);
        assert!(url.starts_with("https://api.x.com/2/tweets/search/recent?"));
        assert_eq!(
            param(&url, "query").unwrap(),
            r#"from:bcherny -is:retweet -is:reply ("claude code" OR "mcp")"#
        );
        assert_eq!(param(&url, "max_results").unwrap(), "10");
        assert!(
            param(&url, "expansions").is_none(),
            "objets facturés en plus"
        );
    }

    #[test]
    fn start_time_follows_the_last_success_within_the_seven_day_window() {
        let now: Timestamp = "2026-12-20T05:17:00Z".parse().unwrap();
        let url = build_query_url("bcherny", &[], 10);
        let start = |last| param(&with_start_time(&url, last, now), "start_time");
        assert_eq!(start(None), None);
        assert_eq!(
            start(Some("2026-12-19T05:17:00Z")).as_deref(),
            Some("2026-12-19T04:17:00Z")
        );
        assert_eq!(
            start(Some("2026-11-01T00:00:00Z")).as_deref(),
            Some("2026-12-13T05:27:00Z")
        );
    }

    #[test]
    fn extracts_posts_without_putting_their_text_in_the_title() {
        let body = r#"{"data":[
            {"id":"2135821783450460597","text":"Court…","created_at":"2026-12-24T14:05:09.000Z",
             "note_post":{"text":"Texte long sur\nClaude Code"}},
            {"id":"../evil","text":"x"}],
            "meta":{"result_count":2}}"#;
        let items = extract(body.as_bytes(), "bcherny", "Boris Cherny").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].url,
            "https://x.com/bcherny/status/2135821783450460597"
        );
        assert_eq!(
            items[0].title,
            "Boris Cherny (@bcherny) sur X, 24/12/2026 à 14:05 UTC"
        );
        assert_eq!(items[0].text, "Texte long sur Claude Code");
    }

    #[test]
    fn no_match_is_empty_but_an_api_error_is_reported() {
        let none = extract(br#"{"meta":{"result_count":0}}"#, "a", "A").unwrap();
        assert!(none.is_empty());
        let err = extract(
            br#"{"errors":[{"title":"Invalid","detail":"compte introuvable"}]}"#,
            "a",
            "A",
        )
        .unwrap_err();
        assert!(err.to_string().contains("compte introuvable"));
        assert!(extract(b"{}", "a", "A").is_err());
    }

    #[test]
    fn username_rules() {
        assert!(is_valid_username("_mohansolo"));
        for bad in ["", "@bcherny", "a b", "seize_caracteres", "a-b"] {
            assert!(!is_valid_username(bad), "{bad:?}");
        }
    }
}
