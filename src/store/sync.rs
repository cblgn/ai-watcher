//! Synchronisation de la configuration (sources, thèmes) vers la base.
//!
//! La configuration est la vérité. Une entrée retirée de la config n'est jamais supprimée
//! (elle reste référencée par des articles) : elle est marquée `retired_at`.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::StoreError;
use crate::config::{Config, SourceConfig};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncReport {
    pub sources_added: usize,
    pub sources_updated: usize,
    pub sources_retired: usize,
    pub topics_retired: usize,
}

pub fn sync_config(
    conn: &mut Connection,
    config: &Config,
    now: &str,
) -> Result<SyncReport, StoreError> {
    let tx = conn.transaction()?;
    // Les thèmes enfants peuvent précéder leur parent dans le fichier.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    let mut report = SyncReport::default();

    for topic in &config.topics {
        tx.execute(
            "INSERT INTO topics (id, label_fr, kind, parent_id, core, retired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)
             ON CONFLICT(id) DO UPDATE SET label_fr = excluded.label_fr, kind = excluded.kind,
               parent_id = excluded.parent_id, core = excluded.core, retired_at = NULL",
            params![
                topic.id,
                topic.label_fr,
                topic.kind.as_str(),
                topic.parent,
                topic.core
            ],
        )?;
    }
    let topic_ids: HashSet<&str> = config.topics.iter().map(|t| t.id.as_str()).collect();
    report.topics_retired = retire_missing(&tx, "topics", &topic_ids, now)?;

    for source in &config.sources {
        let hash = config_hash(source)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT config_hash FROM sources WHERE id = ?1",
                [&source.id],
                |row| row.get(0),
            )
            .optional()?;
        match previous.as_deref() {
            None => report.sources_added += 1,
            Some(old) if old != hash => report.sources_updated += 1,
            Some(_) => {}
        }
        tx.execute(
            "INSERT INTO sources (id, name, url, kind, strategy, category, trust_level, priority, enabled,
                                  update_frequency, limits, config_hash, first_seen_at, retired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, NULL)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, url = excluded.url, kind = excluded.kind,
               strategy = excluded.strategy, category = excluded.category, trust_level = excluded.trust_level,
               priority = excluded.priority, enabled = excluded.enabled,
               update_frequency = excluded.update_frequency, limits = excluded.limits,
               config_hash = excluded.config_hash, retired_at = NULL",
            params![
                source.id,
                source.name,
                source.url,
                source.kind.as_str(),
                source.collection.name(),
                source.category.as_str(),
                source.trust_level.as_str(),
                source.priority,
                source.enabled,
                source.update_frequency,
                source.limits,
                hash,
                now,
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO source_state (source_id) VALUES (?1)",
            [&source.id],
        )?;
    }
    let source_ids: HashSet<&str> = config.sources.iter().map(|s| s.id.as_str()).collect();
    report.sources_retired = retire_missing(&tx, "sources", &source_ids, now)?;

    tx.commit()?;
    Ok(report)
}

/// `table` est un nom interne (jamais une donnée externe).
fn retire_missing(
    conn: &Connection,
    table: &str,
    keep: &HashSet<&str>,
    now: &str,
) -> Result<usize, StoreError> {
    let active: Vec<String> = conn
        .prepare(&format!("SELECT id FROM {table} WHERE retired_at IS NULL"))?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut retired = 0;
    for id in active.iter().filter(|id| !keep.contains(id.as_str())) {
        retired += conn.execute(
            &format!("UPDATE {table} SET retired_at = ?1 WHERE id = ?2"),
            params![now, id],
        )?;
    }
    Ok(retired)
}

fn config_hash(source: &SourceConfig) -> Result<String, StoreError> {
    let canonical = serde_json::to_string(source).map_err(|err| {
        StoreError::Format(format!("sérialisation de la source {} : {err}", source.id))
    })?;
    Ok(hex(&Sha256::digest(canonical.as_bytes())))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
