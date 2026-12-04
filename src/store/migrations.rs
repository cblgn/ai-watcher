//! Migrations SQL versionnées, embarquées dans le binaire et suivies par `PRAGMA user_version`.

use rusqlite::Connection;
use tracing::info;

use super::StoreError;

const MIGRATIONS: &[(&str, &str)] =
    &[("0001_init", include_str!("../../migrations/0001_init.sql"))];

pub const LATEST_SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

pub fn schema_version(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Applique les migrations manquantes, chacune dans sa transaction. Renvoie le nombre appliqué.
pub fn migrate(conn: &mut Connection) -> Result<usize, StoreError> {
    let current = schema_version(conn)?;
    if current > LATEST_SCHEMA_VERSION {
        return Err(StoreError::Format(format!(
            "la base est en version de schéma {current}, ce binaire ne connaît que la version {LATEST_SCHEMA_VERSION}"
        )));
    }
    let pending = MIGRATIONS
        .iter()
        .enumerate()
        .skip(usize::try_from(current).unwrap_or(0));
    let mut applied = 0;
    for (index, (name, sql)) in pending {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", index as i64 + 1)?;
        tx.commit()?;
        info!(migration = name, "migration appliquée");
        applied += 1;
    }
    Ok(applied)
}
