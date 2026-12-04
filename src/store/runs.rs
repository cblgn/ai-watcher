//! Exécutions de collecte (`collection_runs`, `source_runs`) et état par source.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use super::StoreError;

/// Nombre d'échecs consécutifs à partir duquel une source passe de `degraded` à `failing`.
pub const FAILING_THRESHOLD: i64 = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceState {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub last_attempt_at: Option<String>,
    pub last_success_at: Option<String>,
    pub consecutive_failures: i64,
    pub status: String,
}

/// Effet d'une tentative de collecte sur l'état de la source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateOutcome {
    /// Collecte réussie. `validators` : `None` conserve les validateurs (réponse 304),
    /// `Some` les remplace (une valeur absente efface l'ancienne).
    Success {
        validators: Option<(Option<String>, Option<String>)>,
    },
    Failure {
        error: String,
    },
    Blocked {
        error: String,
    },
    /// Aucune collecte utile (stratégie non disponible) : seule la tentative est notée.
    Skipped,
}

pub struct SourceRunRow<'a> {
    pub source_id: &'a str,
    pub status: &'a str,
    pub http_status: Option<u16>,
    pub items_seen: usize,
    pub items_new: usize,
    pub items_updated: usize,
    pub duplicates: usize,
    pub duration_ms: u64,
    pub error: Option<&'a str>,
}

pub fn source_states(conn: &Connection) -> Result<HashMap<String, SourceState>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT source_id, etag, last_modified, last_attempt_at, last_success_at, consecutive_failures, status
         FROM source_state",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            SourceState {
                etag: row.get(1)?,
                last_modified: row.get(2)?,
                last_attempt_at: row.get(3)?,
                last_success_at: row.get(4)?,
                consecutive_failures: row.get(5)?,
                status: row.get(6)?,
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Crée l'exécution (statut `running`) et renvoie son identifiant, unique même si deux
/// exécutions démarrent dans la même seconde.
pub fn begin_run(
    conn: &Connection,
    started_at: &str,
    trigger: &str,
    dry_run: bool,
    app_version: &str,
) -> Result<String, StoreError> {
    let compact: String = started_at
        .chars()
        .filter(|c| !matches!(c, '-' | ':'))
        .collect();
    let base = format!("r_{compact}");
    let mut id = base.clone();
    let mut suffix = 2;
    while conn
        .query_row("SELECT 1 FROM collection_runs WHERE id = ?1", [&id], |_| {
            Ok(())
        })
        .optional()?
        .is_some()
    {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    conn.execute(
        "INSERT INTO collection_runs (id, started_at, trigger, dry_run, status, app_version)
         VALUES (?1, ?2, ?3, ?4, 'running', ?5)",
        params![id, started_at, trigger, dry_run, app_version],
    )?;
    Ok(id)
}

pub fn finish_run(
    conn: &Connection,
    run_id: &str,
    finished_at: &str,
    status: &str,
    summary_json: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE collection_runs SET finished_at = ?2, status = ?3, summary = ?4 WHERE id = ?1",
        params![run_id, finished_at, status, summary_json],
    )?;
    Ok(())
}

pub fn record_source_run(
    conn: &Connection,
    run_id: &str,
    row: &SourceRunRow<'_>,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO source_runs (run_id, source_id, status, http_status, items_seen, items_new, items_updated,
                                  duplicates, duration_ms, error)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            run_id,
            row.source_id,
            row.status,
            row.http_status,
            row.items_seen as i64,
            row.items_new as i64,
            row.items_updated as i64,
            row.duplicates as i64,
            row.duration_ms as i64,
            row.error,
        ],
    )?;
    Ok(())
}

pub fn update_source_state(
    conn: &Connection,
    source_id: &str,
    now: &str,
    outcome: &StateOutcome,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT OR IGNORE INTO source_state (source_id) VALUES (?1)",
        [source_id],
    )?;
    conn.execute(
        "UPDATE source_state SET last_attempt_at = ?2 WHERE source_id = ?1",
        params![source_id, now],
    )?;
    match outcome {
        StateOutcome::Success { validators } => {
            conn.execute(
                "UPDATE source_state SET last_success_at = ?2, consecutive_failures = 0, status = 'ok',
                   last_error = NULL WHERE source_id = ?1",
                params![source_id, now],
            )?;
            if let Some((etag, last_modified)) = validators {
                conn.execute(
                    "UPDATE source_state SET etag = ?2, last_modified = ?3 WHERE source_id = ?1",
                    params![source_id, etag, last_modified],
                )?;
            }
        }
        StateOutcome::Failure { error } => {
            conn.execute(
                "UPDATE source_state SET consecutive_failures = consecutive_failures + 1,
                   status = CASE WHEN consecutive_failures + 1 >= ?3 THEN 'failing' ELSE 'degraded' END,
                   last_error = ?2 WHERE source_id = ?1",
                params![source_id, error, FAILING_THRESHOLD],
            )?;
        }
        StateOutcome::Blocked { error } => {
            conn.execute(
                "UPDATE source_state SET status = 'blocked', last_error = ?2 WHERE source_id = ?1",
                params![source_id, error],
            )?;
        }
        StateOutcome::Skipped => {}
    }
    Ok(())
}

/// Nombre d'entrées de la dernière collecte réussie avec contenu (hors 304) d'une source.
pub fn last_items_seen(conn: &Connection, source_id: &str) -> Result<Option<usize>, StoreError> {
    let seen: Option<i64> = conn
        .query_row(
            "SELECT sr.items_seen FROM source_runs sr JOIN collection_runs r ON r.id = sr.run_id
             WHERE sr.source_id = ?1 AND sr.status = 'ok' ORDER BY r.started_at DESC, r.id DESC LIMIT 1",
            [source_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(seen.map(|n| n.max(0) as usize))
}
