//! Observations éditoriales (`editorial/observations/*.toml`, ADR-0006).
//!
//! Chargement, validation (thème existant, articles référencés existants en base),
//! synchronisation vers SQLite et journalisation automatique des changements dans
//! `observation_events`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum EditorialError {
    #[error("lecture de {path} impossible")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} invalide : {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("validation éditoriale échouée :\n{0}")]
    Validation(String),
    #[error("SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationFile {
    pub id: String,
    pub title: String,
    pub description: String,
    pub topic_id: String,
    pub status: String,
    pub confidence: String,
    pub maturity: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub articles: Vec<ObservationArticleRef>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservationArticleRef {
    pub article_id: String,
    pub stance: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default = "default_added_by")]
    pub added_by: String,
}

fn default_added_by() -> String {
    "manual".to_owned()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObservationSyncReport {
    pub observations: usize,
    pub changed: usize,
    pub events_recorded: usize,
}

const VALID_STATUS: &[&str] = &[
    "emerging",
    "confirmed",
    "mainstream",
    "declining",
    "disputed",
];
const VALID_CONFIDENCE: &[&str] = &["low", "medium", "high"];
const VALID_MATURITY: &[&str] = &["experimental", "early", "established"];
const VALID_STANCE: &[&str] = &["supports", "contradicts", "context"];
const VALID_ADDED_BY: &[&str] = &["manual", "llm_suggestion_accepted"];

/// Charge tous les fichiers `.toml` d'un répertoire d'observations (triés par nom).
pub fn load_observations(dir: &Path) -> Result<Vec<ObservationFile>, EditorialError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|source| EditorialError::Io {
            path: dir.to_owned(),
            source,
        })?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    paths.sort();

    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        let text = fs::read_to_string(&path).map_err(|source| EditorialError::Io {
            path: path.clone(),
            source,
        })?;
        let obs: ObservationFile =
            toml::from_str(&text).map_err(|source| EditorialError::Parse {
                path: path.clone(),
                source,
            })?;
        out.push(obs);
    }
    Ok(out)
}

/// Valide la cohérence de toutes les observations contre la base SQLite (thèmes et articles).
pub fn validate_observations(
    conn: &Connection,
    observations: &[ObservationFile],
) -> Result<(), EditorialError> {
    let mut errors = Vec::new();
    let mut seen_ids = HashSet::new();

    for obs in observations {
        if obs.id.trim().is_empty()
            || !obs
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            errors.push(format!("observations[{}].id : slug invalide", obs.id));
        } else if !seen_ids.insert(obs.id.as_str()) {
            errors.push(format!(
                "observations[{}].id : identifiant dupliqué",
                obs.id
            ));
        }
        if obs.title.trim().is_empty() {
            errors.push(format!("observations[{}].title : vide", obs.id));
        }
        if obs.description.trim().is_empty() {
            errors.push(format!("observations[{}].description : vide", obs.id));
        }
        if !VALID_STATUS.contains(&obs.status.as_str()) {
            errors.push(format!(
                "observations[{}].status : valeur inconnue « {} »",
                obs.id, obs.status
            ));
        }
        if !VALID_CONFIDENCE.contains(&obs.confidence.as_str()) {
            errors.push(format!(
                "observations[{}].confidence : valeur inconnue « {} »",
                obs.id, obs.confidence
            ));
        }
        if !VALID_MATURITY.contains(&obs.maturity.as_str()) {
            errors.push(format!(
                "observations[{}].maturity : valeur inconnue « {} »",
                obs.id, obs.maturity
            ));
        }
        let topic_exists: bool = conn
            .query_row(
                "SELECT 1 FROM topics WHERE id = ?1",
                [&obs.topic_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !topic_exists {
            errors.push(format!(
                "observations[{}].topic_id : thème inconnu « {} »",
                obs.id, obs.topic_id
            ));
        }
        let mut seen_articles = HashSet::new();
        for link in &obs.articles {
            if !seen_articles.insert(link.article_id.as_str()) {
                errors.push(format!(
                    "observations[{}].articles : article dupliqué « {} »",
                    obs.id, link.article_id
                ));
            }
            if !VALID_STANCE.contains(&link.stance.as_str()) {
                errors.push(format!(
                    "observations[{}].articles[{}].stance : valeur inconnue « {} »",
                    obs.id, link.article_id, link.stance
                ));
            }
            if !VALID_ADDED_BY.contains(&link.added_by.as_str()) {
                errors.push(format!(
                    "observations[{}].articles[{}].added_by : valeur inconnue « {} »",
                    obs.id, link.article_id, link.added_by
                ));
            }
            let art_exists: bool = conn
                .query_row(
                    "SELECT 1 FROM articles WHERE id = ?1",
                    [&link.article_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !art_exists {
                errors.push(format!(
                    "observations[{}].articles : article inexistant en base « {} »",
                    obs.id, link.article_id
                ));
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(EditorialError::Validation(errors.join("\n")))
    }
}

/// Synchronise les observations éditoriales en base de façon strictement idempotente
/// et enregistre les changements de champs dans `observation_events`.
pub fn sync_observations(
    conn: &mut Connection,
    observations: &[ObservationFile],
    now: &str,
) -> Result<ObservationSyncReport, EditorialError> {
    validate_observations(conn, observations)?;
    let tx = conn.transaction()?;
    let mut report = ObservationSyncReport::default();

    for obs in observations {
        struct ExistingObservation {
            title: String,
            description: String,
            topic_id: String,
            status: String,
            confidence: String,
            maturity: String,
            first_seen_at: String,
            last_seen_at: String,
        }

        let existing = tx
            .query_row(
                "SELECT title, description, topic_id, status, confidence, maturity,
                        first_seen_at, last_seen_at
                 FROM observations WHERE id = ?1",
                [&obs.id],
                |r| {
                    Ok(ExistingObservation {
                        title: r.get(0)?,
                        description: r.get(1)?,
                        topic_id: r.get(2)?,
                        status: r.get(3)?,
                        confidence: r.get(4)?,
                        maturity: r.get(5)?,
                        first_seen_at: r.get(6)?,
                        last_seen_at: r.get(7)?,
                    })
                },
            )
            .optional()?;

        let fallback_bounds = existing
            .as_ref()
            .map(|e| (e.first_seen_at.as_str(), e.last_seen_at.as_str()))
            .unwrap_or((now, now));
        let (first_seen, last_seen) = compute_date_bounds(&tx, &obs.articles, fallback_bounds)?;

        let mut existing_links: std::collections::BTreeMap<
            String,
            (String, Option<String>, String, String),
        > = std::collections::BTreeMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT article_id, stance, note, added_by, added_at
                 FROM observation_articles WHERE observation_id = ?1",
            )?;
            let rows = stmt.query_map([&obs.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ),
                ))
            })?;
            for row in rows {
                let (k, v) = row?;
                existing_links.insert(k, v);
            }
        }

        let desired_links: std::collections::BTreeMap<String, (String, Option<String>, String)> =
            obs.articles
                .iter()
                .map(|l| {
                    (
                        l.article_id.clone(),
                        (l.stance.clone(), l.note.clone(), l.added_by.clone()),
                    )
                })
                .collect();

        let links_changed = existing_links.len() != desired_links.len()
            || desired_links.iter().any(|(aid, want)| {
                existing_links
                    .get(aid)
                    .is_none_or(|(st, n, by, _)| (&want.0, &want.1, &want.2) != (st, n, by))
            });

        if let Some(old) = existing {
            let diffs = [
                ("title", old.title.as_str(), obs.title.as_str()),
                (
                    "description",
                    old.description.as_str(),
                    obs.description.as_str(),
                ),
                ("topic_id", old.topic_id.as_str(), obs.topic_id.as_str()),
                ("status", old.status.as_str(), obs.status.as_str()),
                (
                    "confidence",
                    old.confidence.as_str(),
                    obs.confidence.as_str(),
                ),
                ("maturity", old.maturity.as_str(), obs.maturity.as_str()),
            ];
            let mut fields_changed =
                old.first_seen_at != first_seen || old.last_seen_at != last_seen;
            for (field, old_val, new_val) in diffs {
                if old_val != new_val {
                    fields_changed = true;
                    tx.execute(
                        "INSERT OR REPLACE INTO observation_events
                         (observation_id, at, field, old_value, new_value, reason)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![obs.id, now, field, old_val, new_val, obs.reason],
                    )?;
                    report.events_recorded += 1;
                }
            }
            if fields_changed || links_changed {
                tx.execute(
                    "UPDATE observations
                     SET title = ?2, description = ?3, topic_id = ?4, status = ?5,
                         confidence = ?6, maturity = ?7, first_seen_at = ?8,
                         last_seen_at = ?9, updated_at = ?10
                     WHERE id = ?1",
                    params![
                        obs.id,
                        obs.title,
                        obs.description,
                        obs.topic_id,
                        obs.status,
                        obs.confidence,
                        obs.maturity,
                        first_seen,
                        last_seen,
                        now
                    ],
                )?;
                report.changed += 1;
            }
        } else {
            tx.execute(
                "INSERT INTO observations
                 (id, title, description, topic_id, status, confidence, maturity,
                  first_seen_at, last_seen_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    obs.id,
                    obs.title,
                    obs.description,
                    obs.topic_id,
                    obs.status,
                    obs.confidence,
                    obs.maturity,
                    first_seen,
                    last_seen,
                    now
                ],
            )?;
            report.changed += 1;
        }

        if links_changed {
            tx.execute(
                "DELETE FROM observation_articles WHERE observation_id = ?1",
                [&obs.id],
            )?;
            for link in &obs.articles {
                let added_at = existing_links
                    .get(&link.article_id)
                    .map(|(_, _, _, ts)| ts.as_str())
                    .unwrap_or(now);
                tx.execute(
                    "INSERT INTO observation_articles
                     (observation_id, article_id, stance, note, added_at, added_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        obs.id,
                        link.article_id,
                        link.stance,
                        link.note,
                        added_at,
                        link.added_by
                    ],
                )?;
            }
        }
        report.observations += 1;
    }

    tx.commit()?;
    Ok(report)
}

fn compute_date_bounds(
    conn: &Connection,
    links: &[ObservationArticleRef],
    fallback: (&str, &str),
) -> Result<(String, String), EditorialError> {
    let mut dates = Vec::new();
    for link in links {
        if let Some(d) = conn
            .query_row(
                "SELECT COALESCE(published_at, first_seen_at) FROM articles WHERE id = ?1",
                [&link.article_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            dates.push(d);
        }
    }
    dates.sort();
    match (dates.first(), dates.last()) {
        (Some(first), Some(last)) => Ok((first.clone(), last.clone())),
        _ => Ok((fallback.0.to_owned(), fallback.1.to_owned())),
    }
}
