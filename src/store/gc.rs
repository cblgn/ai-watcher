//! Politique de rétention (`observatory gc [--dry-run]`, `docs/data-model.md`).
//!
//! Purge :
//! - `source_runs` dont le run parent est plus ancien que `source_runs_days` ;
//! - `llm_analyses` obsolètes (`prompt_version != PROMPT_VERSION`) de plus de 365 jours.

use jiff::{Timestamp, ToSpan};
use rusqlite::{Connection, params};

use crate::llm::PROMPT_VERSION;
use crate::pipeline::normalize::rfc3339;

use super::StoreError;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    pub source_runs_deleted: usize,
    pub llm_analyses_deleted: usize,
    pub dry_run: bool,
}

/// Applique (ou simule si `dry_run`) la politique de rétention à la date `now`.
pub fn run_gc(
    conn: &mut Connection,
    source_runs_days: u32,
    now: Timestamp,
    dry_run: bool,
) -> Result<GcReport, StoreError> {
    let sr_cutoff = rfc3339(
        now.checked_sub((source_runs_days as i64).hours() * 24)
            .unwrap_or(now),
    );
    let llm_cutoff = rfc3339(now.checked_sub(365_i64.hours() * 24).unwrap_or(now));

    let source_runs_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM source_runs sr
         JOIN collection_runs cr ON cr.id = sr.run_id
         WHERE cr.started_at < ?1",
        [&sr_cutoff],
        |r| r.get(0),
    )?;

    let llm_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM llm_analyses
         WHERE prompt_version != ?1 AND created_at < ?2",
        params![PROMPT_VERSION, &llm_cutoff],
        |r| r.get(0),
    )?;

    if !dry_run {
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM source_runs
             WHERE run_id IN (SELECT id FROM collection_runs WHERE started_at < ?1)",
            [&sr_cutoff],
        )?;
        tx.execute(
            "DELETE FROM llm_analyses
             WHERE prompt_version != ?1 AND created_at < ?2",
            params![PROMPT_VERSION, &llm_cutoff],
        )?;
        tx.commit()?;
    }

    Ok(GcReport {
        source_runs_deleted: source_runs_count as usize,
        llm_analyses_deleted: llm_count as usize,
        dry_run,
    })
}
