//! Persistance SQLite.
//!
//! SQLite est la base **de travail**, reconstruite à chaque exécution en CI à partir de
//! l'export JSONL, qui est la base **de référence** versionnée (ADR-0002).

pub mod articles;
mod export;
pub mod gc;
mod migrations;
pub mod runs;
mod stats;
mod sync;

use std::path::{Path, PathBuf};

use rusqlite::Connection;

pub use export::{ExportReport, FORMAT_VERSION, ImportReport, export, import};
pub use migrations::{LATEST_SCHEMA_VERSION, migrate, schema_version};
pub use stats::{Stats, stats};
pub use sync::{SyncReport, sync_config};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("accès à {path} impossible")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}:{line} : JSON invalide")]
    Json {
        path: PathBuf,
        line: usize,
        #[source]
        source: serde_json::Error,
    },
    #[error("{0}")]
    Format(String),
    #[error("import refusé : la table `{0}` n'est pas vide (importer dans une base neuve)")]
    NotEmpty(String),
}

/// Ouvre (ou crée) la base et applique les migrations en attente.
pub fn open(path: &Path) -> Result<Connection, StoreError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|source| StoreError::Io {
            path: parent.to_owned(),
            source,
        })?;
    }
    let mut conn = Connection::open(path)?;
    conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

/// Base en mémoire, migrée : pour les tests et le mode simulation.
pub fn open_in_memory() -> Result<Connection, StoreError> {
    let mut conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(())
}
