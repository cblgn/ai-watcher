//! Stratégie `github_releases` : API REST `GET /repos/{owner}/{repo}/releases`.
//!
//! `github.com/robots.txt` interdit les flux `.atom` aux robots ; l'API est la voie officielle.

use serde::Deserialize;

use crate::domain::{ContentKind, RawItem};
use crate::pipeline::normalize::parse_date;

use super::ExtractError;

#[derive(Debug, Deserialize)]
struct Release {
    id: u64,
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
}

/// `repo` : `propriétaire/dépôt`. Avec `group_patch_releases`, correctifs et pré-versions
/// sont marqués `release_patch` (score faible, regroupés à l'affichage).
/// Si `include_prereleases` vaut `false`, les pré-versions (`prerelease: true` ou tag
/// alpha/beta/rc/preview/canary/nightly) sont ignorées.
pub fn extract(
    body: &[u8],
    repo: &str,
    group_patch_releases: bool,
    include_prereleases: bool,
) -> Result<Vec<RawItem>, ExtractError> {
    let releases: Vec<Release> =
        serde_json::from_slice(body).map_err(|e| ExtractError::Parse(e.to_string()))?;
    let repo_name = repo.rsplit('/').next().unwrap_or(repo);
    Ok(releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter(|r| include_prereleases || !(r.prerelease || is_prerelease_tag(&r.tag_name)))
        .map(|r| {
            let name = r
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(&r.tag_name)
                .to_owned();
            let title = if name.to_lowercase().contains(&repo_name.to_lowercase()) {
                name
            } else {
                format!("{repo_name} {name}")
            };
            let is_pre = r.prerelease || is_prerelease_tag(&r.tag_name);
            let minor = is_pre || is_patch(&r.tag_name);
            RawItem {
                url: r.html_url,
                external_id: Some(r.id.to_string()),
                title,
                kind: if group_patch_releases && minor {
                    ContentKind::ReleasePatch
                } else {
                    ContentKind::Release
                },
                published_at: r.published_at.as_deref().and_then(parse_date),
                updated_at: None,
                text: markdown_to_text(r.body.as_deref().unwrap_or_default()),
                author: None,
            }
        })
        .collect())
}

/// Détecte les tags de pré-version (`-alpha.27`, `-beta.1`, `-rc1`, `-preview`, `-canary`, `nightly`).
fn is_prerelease_tag(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    let without_build = lower.split('+').next().unwrap_or(&lower);
    if without_build == "nightly" {
        return true;
    }
    let after_version = match without_build.find(|c: char| c.is_ascii_digit()) {
        Some(pos) => &without_build[pos..],
        None => without_build,
    };
    let Some((_, suffix)) = after_version.split_once('-') else {
        return false;
    };
    suffix.split(['-', '.', '_']).any(|part| {
        matches!(
            part,
            "alpha"
                | "beta"
                | "rc"
                | "pre"
                | "prerelease"
                | "preview"
                | "canary"
                | "dev"
                | "nightly"
        ) || ["alpha", "beta", "rc", "pre"].iter().any(|prefix| {
            part.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
    })
}

/// `v2.1.3`, `rust-v0.174.1` → correctif ; `v2.1.0`, `rust-v0.174.0` → version mineure.
fn is_patch(tag: &str) -> bool {
    let Some(start) = tag.find(|c: char| c.is_ascii_digit()) else {
        return false;
    };
    let version = tag[start..].split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<&str> = version.split('.').collect();
    matches!(parts.as_slice(), [_, _, patch, ..] if patch.parse::<u64>().is_ok_and(|p| p > 0))
}

/// Retire le balisage Markdown le plus courant ; le texte sert à la classification et à l'extrait.
fn markdown_to_text(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            line.trim_start_matches(['#', '>', '-', '*', ' '])
                .replace(['`', '*'], "")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_detection() {
        assert!(is_patch("v2.1.336"));
        assert!(is_patch("rust-v0.174.1"));
        assert!(!is_patch("rust-v0.174.0"));
        assert!(!is_patch("v3.0.0-beta.1"));
        assert!(!is_patch("nightly"));
        assert!(!is_patch("v2.1"));
    }

    #[test]
    fn prerelease_tag_detection() {
        assert!(is_prerelease_tag("rust-v0.175.0-alpha.27"));
        assert!(is_prerelease_tag("v1.0.0-beta.1"));
        assert!(is_prerelease_tag("v1.0.0-rc1"));
        assert!(is_prerelease_tag("v2.0.0-preview.3"));
        assert!(is_prerelease_tag("nightly"));
        assert!(!is_prerelease_tag("rust-v0.174.0"));
        assert!(!is_prerelease_tag("v2.1.336"));
        assert!(!is_prerelease_tag("claude-code-v2.1.0"));
    }
}
