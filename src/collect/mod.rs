//! Collecte : client HTTP, robots.txt et extraction par stratégie.

pub mod feed;
pub mod github;
pub mod github_search;
pub mod hn;
pub mod html;
pub mod http;
pub mod robots;
pub mod sitemap;
pub mod x;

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
            include_prereleases,
        } => github::extract(
            &page.body,
            repo,
            *group_patch_releases,
            *include_prereleases,
        ),
        CollectionStrategy::HtmlList {
            item,
            title,
            link,
            date,
            date_format,
        } => html::extract(
            &page.body,
            &html::HtmlListSpec {
                item,
                title,
                link,
                date: date.as_deref(),
                date_format: date_format.as_deref(),
                kind: content_kind_for_source(source),
            },
        ),
        CollectionStrategy::Sitemap { .. } => Err(ExtractError::Parse(
            "la stratégie `sitemap` requiert la collecte des pages découvertes".into(),
        )),
        CollectionStrategy::HnAlgolia { min_points, .. } => hn::extract(&page.body, *min_points),
        CollectionStrategy::GithubSearch { min_stars, .. } => {
            github_search::extract(&page.body, *min_stars)
        }
        CollectionStrategy::XAccount {
            username,
            display_name,
            ..
        } => x::extract(&page.body, username, display_name),
    }
}

pub fn content_kind_for_source(source: &SourceConfig) -> ContentKind {
    match source.kind {
        SourceKind::ChangelogHtml | SourceKind::GithubChangelog => ContentKind::ChangelogEntry,
        SourceKind::Community => ContentKind::Discussion,
        _ => ContentKind::Post,
    }
}
