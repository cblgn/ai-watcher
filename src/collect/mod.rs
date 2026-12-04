//! Collecte : client HTTP, robots.txt et extraction par stratégie.

pub mod feed;
pub mod github;
pub mod html;
pub mod http;
pub mod robots;

use crate::config::{CollectionStrategy, SourceConfig};
use crate::domain::{ContentKind, RawItem, SourceKind};
use http::FetchedPage;

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("stratégie `{0}` pas encore implémentée")]
    NotImplemented(&'static str),
    #[error("contenu illisible : {0}")]
    Parse(String),
}

/// Extrait les entrées d'une page selon la stratégie de la source.
pub fn extract(source: &SourceConfig, page: &FetchedPage) -> Result<Vec<RawItem>, ExtractError> {
    match &source.collection {
        CollectionStrategy::Feed { .. } => {
            feed::extract(&page.body, &feed::FeedFilter::from_source(source))
        }
        CollectionStrategy::GithubReleases {
            repo,
            group_patch_releases,
        } => github::extract(&page.body, repo, *group_patch_releases),
        CollectionStrategy::HtmlList {
            item,
            title,
            link,
            date,
            date_format,
            summary,
        } => {
            let kind = match source.kind {
                SourceKind::ChangelogHtml | SourceKind::GithubChangelog => {
                    ContentKind::ChangelogEntry
                }
                _ => ContentKind::Post,
            };
            html::extract(
                &page.body,
                &html::HtmlSelectors {
                    item,
                    title,
                    link,
                    date: date.as_deref(),
                    date_format: date_format.as_deref(),
                    summary: summary.as_deref(),
                },
                kind,
            )
        }
        other => Err(ExtractError::NotImplemented(other.name())),
    }
}

/// Stratégies pour lesquelles une page sans entrée signale presque toujours des
/// sélecteurs obsolètes (refonte du site).
pub fn expects_items(strategy: &CollectionStrategy) -> bool {
    matches!(strategy, CollectionStrategy::HtmlList { .. })
}
