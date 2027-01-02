//! Stratégie `x_feed` : posts X relevés par un flux JSON public tiers, au format du projet
//! `follow-builders` (ADR-0008). Aucun accès à X : ni API, ni lecture de ses pages.
//!
//! Le texte d'un post sert à classer puis est jeté : il n'est ni stocké ni publié.

use jiff::Timestamp;
use serde::Deserialize;

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, parse_date};

use super::ExtractError;

#[derive(Debug, Deserialize)]
struct Feed {
    x: Vec<Account>,
}

#[derive(Debug, Deserialize)]
struct Account {
    name: String,
    handle: String,
    #[serde(default)]
    tweets: Vec<Post>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Post {
    id: String,
    text: String,
    created_at: Option<String>,
}

pub fn is_valid_username(name: &str) -> bool {
    (1..=15).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Posts des comptes demandés, sans les réponses (texte commençant par `@`).
pub fn extract(body: &[u8], accounts: &[String]) -> Result<Vec<RawItem>, ExtractError> {
    let feed: Feed =
        serde_json::from_slice(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let mut items = Vec::new();
    for account in feed.x {
        // Le nom vient du flux, l'adresse de la configuration : un flux altéré ne peut
        // pas faire pointer le site ailleurs que vers un compte choisi.
        let Some(handle) = accounts
            .iter()
            .find(|a| a.eq_ignore_ascii_case(&account.handle))
        else {
            continue;
        };
        for post in account.tweets {
            let text = collapse_whitespace(&post.text);
            let valid_id = !post.id.is_empty() && post.id.bytes().all(|b| b.is_ascii_digit());
            if !valid_id || text.starts_with('@') {
                continue;
            }
            let published_at = post.created_at.as_deref().and_then(parse_date);
            items.push(RawItem {
                url: format!("https://x.com/{handle}/status/{}", post.id),
                external_id: Some(post.id),
                title: title(handle, &account.name, published_at.as_deref()),
                kind: ContentKind::Discussion,
                published_at,
                updated_at: None,
                text,
                author: Some(account.name.clone()),
            });
        }
    }
    Ok(items)
}

/// Titre sans contenu du post : « Nom (@compte) sur X, 24/12/2026 à 14:05 UTC ».
fn title(handle: &str, name: &str, published_at: Option<&str>) -> String {
    let when = published_at
        .and_then(|t| t.parse::<Timestamp>().ok())
        .map(|t| t.strftime(", %d/%m/%Y à %H:%M UTC").to_string())
        .unwrap_or_default();
    format!("{} (@{handle}) sur X{when}", collapse_whitespace(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_chosen_accounts_without_replies_nor_post_text_in_the_title() {
        let body = r#"{"generatedAt":"2027-01-01T06:29:02.608Z","x":[
            {"name":"Boris Cherny","handle":"BCherny","tweets":[
              {"id":"2135821783450460597","text":"Claude Code\nen parallèle","createdAt":"2026-12-24T14:05:09.000Z","url":"https://evil.test/"},
              {"id":"2","text":"@swyx merci"},
              {"id":"../evil","text":"x"}]},
            {"name":"Autre","handle":"autre","tweets":[{"id":"3","text":"Claude Code"}]}]}"#;
        let items = extract(body.as_bytes(), &["bcherny".into()]).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].url,
            "https://x.com/bcherny/status/2135821783450460597"
        );
        assert_eq!(
            items[0].title,
            "Boris Cherny (@bcherny) sur X, 24/12/2026 à 14:05 UTC"
        );
        assert_eq!(items[0].text, "Claude Code en parallèle");
    }

    #[test]
    fn a_changed_format_is_an_error() {
        assert!(extract(br#"{"posts":[]}"#, &[]).is_err());
    }
}
