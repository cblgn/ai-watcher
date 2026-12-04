//! Collecte : client HTTP, robots.txt et extraction par stratégie.

pub mod http;
pub mod robots;

use crate::config::SourceConfig;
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
pub fn extract(source: &SourceConfig, _page: &FetchedPage) -> Result<Vec<RawItem>, ExtractError> {
    Err(ExtractError::NotImplemented(source.collection.name()))
}
