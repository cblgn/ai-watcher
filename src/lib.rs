//! Agentic Engineering Observatory.
//!
//! Bibliothèque utilisée par le binaire `observatory`. Organisation (ADR-0001) :
//! - [`domain`] : types purs, sans I/O ;
//! - [`config`] : chargement et validation des fichiers TOML ;
//! - [`collect`] : client HTTP, robots.txt, extraction par stratégie ;
//! - [`pipeline`] : enchaînement des traitements (collecte…) ;
//! - [`digest`] : briefings hebdomadaires déterministes ;
//! - [`editorial`] : observations éditoriales (ADR-0006) ;
//! - [`site`] : génération du contenu Zola ;
//! - [`store`] : SQLite (migrations, synchronisation de la config, export/import JSONL).

pub mod collect;
pub mod config;
pub mod digest;
pub mod domain;
pub mod editorial;
pub mod llm;
pub mod pipeline;
pub mod site;
pub mod store;
