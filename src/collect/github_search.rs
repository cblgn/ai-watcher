//! Stratégie `github_search` : veille de dépôts GitHub actifs et en vogue
//! via l'API REST officielle `api.github.com/search/repositories`.

use serde::Deserialize;

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::{collapse_whitespace, parse_date};

use super::ExtractError;

#[derive(Debug, Deserialize)]
struct SearchResponse {
    items: Vec<RepoItem>,
}

#[derive(Debug, Deserialize)]
struct RepoItem {
    id: u64,
    full_name: String,
    html_url: String,
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    language: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    pushed_at: Option<String>,
    updated_at: Option<String>,
    created_at: Option<String>,
    #[serde(default)]
    archived: bool,
    owner: Option<RepoOwner>,
}

#[derive(Debug, Deserialize)]
struct RepoOwner {
    login: String,
}

/// Construit l'URL d'interrogation de l'API GitHub Search Repositories.
pub fn build_query_url(query: &str, min_stars: u32, max_results: u32) -> String {
    let mut url =
        url::Url::parse("https://api.github.com/search/repositories").expect("URL statique valide");
    let q = if min_stars > 0 {
        format!("{} stars:>={min_stars}", query.trim())
    } else {
        query.trim().to_owned()
    };
    let per_page = max_results.clamp(1, 100);
    url.query_pairs_mut()
        .append_pair("q", &q)
        .append_pair("sort", "updated")
        .append_pair("order", "desc")
        .append_pair("per_page", &per_page.to_string());
    url.to_string()
}

/// Extrait les dépôts GitHub depuis la réponse JSON de l'API Search.
pub fn extract(body: &[u8], min_stars: u32) -> Result<Vec<RawItem>, ExtractError> {
    let resp: SearchResponse =
        serde_json::from_slice(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let mut items = Vec::new();
    for repo in resp.items {
        if repo.archived || repo.stargazers_count < u64::from(min_stars) {
            continue;
        }
        let full_name = collapse_whitespace(&repo.full_name);
        let html_url = repo.html_url.trim();
        if full_name.is_empty() || html_url.is_empty() {
            continue;
        }
        let desc = repo
            .description
            .as_deref()
            .map(collapse_whitespace)
            .unwrap_or_default();
        let mut meta = vec![format!("{} ★", repo.stargazers_count)];
        if let Some(lang) = repo
            .language
            .as_deref()
            .map(collapse_whitespace)
            .filter(|s| !s.is_empty())
        {
            meta.push(lang);
        }
        let tags: Vec<String> = repo
            .topics
            .iter()
            .map(|t| collapse_whitespace(t))
            .filter(|t| !t.is_empty())
            .take(6)
            .collect();
        if !tags.is_empty() {
            meta.push(tags.join(", "));
        }
        let meta_str = meta.join(" · ");
        let text = if desc.is_empty() {
            format!("Dépôt GitHub {full_name} ({meta_str}).")
        } else {
            format!("{desc} ({meta_str})")
        };

        let published_at = repo
            .pushed_at
            .as_deref()
            .or(repo.updated_at.as_deref())
            .or(repo.created_at.as_deref())
            .and_then(parse_date);

        items.push(RawItem {
            url: html_url.to_owned(),
            external_id: Some(repo.id.to_string()),
            title: full_name,
            kind: ContentKind::Project,
            published_at,
            updated_at: repo.updated_at.as_deref().and_then(parse_date),
            text,
            author: repo
                .owner
                .map(|o| collapse_whitespace(&o.login))
                .filter(|a| !a.is_empty()),
        });
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_encoded_github_search_url() {
        let url = build_query_url("topic:agent-skills", 50, 20);
        assert!(url.starts_with("https://api.github.com/search/repositories?"));
        assert!(url.contains("topic%3Aagent-skills+stars%3A%3E%3D50"));
        assert!(url.contains("sort=updated"));
        assert!(url.contains("order=desc"));
        assert!(url.contains("per_page=20"));
    }

    #[test]
    fn extracts_active_repos_and_skips_archived_or_low_stars() {
        let payload = br#"{
          "items": [
            {
              "id": 9001,
              "full_name": "obra/superpowers",
              "html_url": "https://github.com/obra/superpowers",
              "description": "An agentic skills framework",
              "stargazers_count": 1200,
              "language": "TypeScript",
              "topics": ["agent-skills", "claude-code"],
              "pushed_at": "2026-12-05T10:00:00Z",
              "updated_at": "2026-12-05T11:00:00Z",
              "archived": false,
              "owner": { "login": "obra" }
            },
            {
              "id": 9002,
              "full_name": "old/archived-repo",
              "html_url": "https://github.com/old/archived-repo",
              "description": "Archived",
              "stargazers_count": 500,
              "archived": true
            },
            {
              "id": 9003,
              "full_name": "tiny/repo",
              "html_url": "https://github.com/tiny/repo",
              "description": "Too few stars",
              "stargazers_count": 10,
              "archived": false
            }
          ]
        }"#;
        let items = extract(payload, 50).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "obra/superpowers");
        assert_eq!(items[0].kind, ContentKind::Project);
        assert_eq!(items[0].external_id.as_deref(), Some("9001"));
        assert_eq!(items[0].author.as_deref(), Some("obra"));
        assert!(items[0].text.contains("1200 ★"));
        assert!(items[0].text.contains("TypeScript"));
        assert!(items[0].text.contains("agent-skills"));
    }
}
