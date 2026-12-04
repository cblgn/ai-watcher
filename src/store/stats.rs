//! Indicateurs de la commande `observatory stats`.

use rusqlite::{Connection, OptionalExtension};

use super::StoreError;
use super::migrations::schema_version;

const COUNTED_TABLES: &[&str] = &[
    "articles",
    "article_versions",
    "article_sightings",
    "observations",
    "collection_runs",
    "digests",
    "llm_analyses",
];

#[derive(Debug)]
pub struct Stats {
    pub schema_version: i64,
    pub active_sources: i64,
    pub retired_sources: i64,
    /// Statut de collecte des sources actives (`ok`, `failing`...).
    pub source_status: Vec<(String, i64)>,
    pub table_rows: Vec<(&'static str, i64)>,
    pub last_run: Option<LastRun>,
}

#[derive(Debug)]
pub struct LastRun {
    pub id: String,
    pub started_at: String,
    pub status: String,
}

pub fn stats(conn: &Connection) -> Result<Stats, StoreError> {
    let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0));
    let active_sources = count("SELECT COUNT(*) FROM sources WHERE retired_at IS NULL")?;
    let retired_sources = count("SELECT COUNT(*) FROM sources WHERE retired_at IS NOT NULL")?;

    let source_status = conn
        .prepare(
            "SELECT st.status, COUNT(*) FROM source_state st JOIN sources s ON s.id = st.source_id
             WHERE s.retired_at IS NULL GROUP BY st.status ORDER BY st.status",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;

    let mut table_rows = Vec::with_capacity(COUNTED_TABLES.len());
    for table in COUNTED_TABLES {
        table_rows.push((*table, count(&format!("SELECT COUNT(*) FROM {table}"))?));
    }

    let last_run = conn
        .query_row(
            "SELECT id, started_at, status FROM collection_runs ORDER BY started_at DESC LIMIT 1",
            [],
            |row| {
                Ok(LastRun {
                    id: row.get(0)?,
                    started_at: row.get(1)?,
                    status: row.get(2)?,
                })
            },
        )
        .optional()?;

    Ok(Stats {
        schema_version: schema_version(conn)?,
        active_sources,
        retired_sources,
        source_status,
        table_rows,
        last_run,
    })
}
