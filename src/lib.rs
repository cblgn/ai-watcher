//! Agentic Engineering Observatory.
//!
//! Bibliothèque utilisée par le binaire `observatory`. Organisation (ADR-0001) :
//! - [`domain`] : types purs, sans I/O ;
//! - [`config`] : chargement et validation des fichiers TOML ;
//! - [`store`] : SQLite (migrations, synchronisation de la config, export/import JSONL).

pub mod config;
pub mod domain;
pub mod store;
