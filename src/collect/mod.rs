//! Collecte : client HTTP, robots.txt et extraction par stratégie.

pub mod feed;
pub mod github;
pub mod http;
pub mod robots;

use crate::config::{CollectionStrategy, SourceConfig};
use crate::domain::RawItem;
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
        other => Err(ExtractError::NotImplemented(other.name())),
    }
}
