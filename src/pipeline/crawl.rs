//! Commande `crawl` : planification, collecte concurrente, traitement et bilan.
//!
//! 1. [`plan`] (synchrone) : sources retenues et validateurs HTTP mémorisés ;
//! 2. [`fetch_all`] (asynchrone, sans accès à la base) : téléchargements en parallèle borné ;
//! 3. [`process`] (synchrone) : extraction puis écriture, une transaction par source.
//!
//! Une source en erreur n'empêche jamais le traitement des autres.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use rusqlite::Connection;
use serde::Serialize;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};
use url::Url;

use crate::collect::http::{FetchError, FetchOutcome, HttpClient, Validators};
use crate::collect::{self, ExtractError, sitemap};
use crate::config::{CollectionStrategy, Config, SourceConfig};
use crate::domain::{RawItem, UpdateFrequency};
use crate::pipeline::classify::Classifier;
use crate::pipeline::{normalize, score};
use crate::store::StoreError;
use crate::store::articles::{self, WriteOutcome};
use crate::store::runs::{self, SourceRunRow, SourceState, StateOutcome};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Sources actives dont la fréquence de collecte est échue.
    Due,
    /// Toutes les sources actives, sans tenir compte de la fréquence.
    All,
    /// Une source précise, même désactivée.
    Source(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Schedule,
    Manual,
    Local,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Manual => "manual",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceStatus {
    Ok,
    NotModified,
    Skipped,
    Error,
    Blocked,
}

impl SourceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotModified => "not_modified",
            Self::Skipped => "skipped",
            Self::Error => "error",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Ok,
    Partial,
    Failed,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Partial => "partial",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceReport {
    pub source_id: String,
    pub status: SourceStatus,
    pub http_status: Option<u16>,
    pub items_seen: usize,
    pub items_new: usize,
    pub items_updated: usize,
    pub duplicates: usize,
    pub duration_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Totals {
    pub sources_queried: usize,
    pub sources_in_error: usize,
    pub items_seen: usize,
    pub items_new: usize,
    pub items_updated: usize,
    pub duplicates: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrawlReport {
    /// `None` en simulation : rien n'est écrit.
    pub run_id: Option<String>,
    pub trigger: Trigger,
    pub dry_run: bool,
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: u64,
    pub status: RunStatus,
    pub totals: Totals,
    pub not_due: Vec<String>,
    pub sources: Vec<SourceReport>,
}

#[derive(Debug, thiserror::Error)]
pub enum CrawlError {
    #[error("source inconnue « {0} » (voir `observatory sources list`)")]
    UnknownSource(String),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("client HTTP : {0}")]
    Http(#[from] FetchError),
}

#[derive(Debug, Clone)]
pub struct PlannedSource {
    pub source: SourceConfig,
    pub fetch_url: String,
    pub validators: Validators,
    /// URLs déjà vues par cette source (rempli pour `sitemap` afin d'éviter les re-téléchargements).
    pub known_urls: HashSet<String>,
}

#[derive(Debug)]
pub struct Plan {
    pub sources: Vec<PlannedSource>,
    pub not_due: Vec<String>,
}

pub fn plan(
    conn: &Connection,
    config: &Config,
    selection: &Selection,
    now: Timestamp,
) -> Result<Plan, CrawlError> {
    let states = runs::source_states(conn)?;
    let validators = |id: &str| {
        states
            .get(id)
            .map(|s| Validators {
                etag: s.etag.clone(),
                last_modified: s.last_modified.clone(),
            })
            .unwrap_or_default()
    };
    let make_planned = |s: &SourceConfig| -> Result<PlannedSource, CrawlError> {
        let known_urls = if matches!(s.collection, CollectionStrategy::Sitemap { .. }) {
            articles::known_urls_for_source(conn, &s.id)?
        } else {
            HashSet::new()
        };
        let mut fetch_url = s.collection.fetch_url(&s.url);
        if matches!(s.collection, CollectionStrategy::XAccount { .. }) {
            let last_success = states.get(&s.id).and_then(|s| s.last_success_at.as_deref());
            fetch_url = collect::x::with_start_time(&fetch_url, last_success, now);
        }
        Ok(PlannedSource {
            source: s.clone(),
            fetch_url,
            validators: validators(&s.id),
            known_urls,
        })
    };

    let mut plan = Plan {
        sources: Vec::new(),
        not_due: Vec::new(),
    };
    match selection {
        Selection::Source(id) => {
            let source = config
                .source(id)
                .ok_or_else(|| CrawlError::UnknownSource(id.clone()))?;
            if !source.enabled {
                warn!(source = %id, "source désactivée, collectée sur demande explicite");
            }
            plan.sources.push(make_planned(source)?);
        }
        Selection::All => {
            for source in config.sources.iter().filter(|s| s.enabled) {
                plan.sources.push(make_planned(source)?);
            }
        }
        Selection::Due => {
            for source in config.sources.iter().filter(|s| s.enabled) {
                if is_due(source, states.get(&source.id), now) {
                    plan.sources.push(make_planned(source)?);
                } else {
                    plan.not_due.push(source.id.clone());
                }
            }
        }
    }
    Ok(plan)
}

/// Une source est due si elle n'a jamais été tentée ou si sa fréquence est écoulée.
/// Une marge de 10 % absorbe les décalages du planificateur (cron en retard).
fn is_due(source: &SourceConfig, state: Option<&SourceState>, now: Timestamp) -> bool {
    let Some(last) = state
        .and_then(|s| s.last_attempt_at.as_deref())
        .and_then(|t| t.parse::<Timestamp>().ok())
    else {
        return true;
    };
    let Ok(frequency) = UpdateFrequency::parse(&source.update_frequency) else {
        return true;
    };
    let margin = frequency.as_duration() / 10;
    let elapsed = now.duration_since(last);
    elapsed >= jiff::SignedDuration::try_from(frequency.as_duration() - margin).unwrap_or_default()
}

/// Résultat spécifique à la stratégie `sitemap` : entrées totales du sitemap + items extraits des nouvelles pages.
pub struct SitemapFetched {
    pub entries_total: usize,
    pub items: Vec<RawItem>,
    /// Vrai si `max_new_per_run` a interrompu le téléchargement ou si une sous-page a échoué :
    /// les validateurs du sitemap ne doivent pas être figés.
    pub incomplete: bool,
}

pub struct Fetched {
    pub planned: PlannedSource,
    pub result: Result<FetchOutcome, FetchError>,
    pub sitemap: Option<Result<SitemapFetched, ExtractError>>,
    pub duration: Duration,
}

/// Télécharge les sources en parallèle (au plus `max_concurrency`), dans l'ordre du plan.
pub async fn fetch_all(
    client: Arc<HttpClient>,
    sources: Vec<PlannedSource>,
    max_concurrency: usize,
) -> Vec<Fetched> {
    let semaphore = Arc::new(Semaphore::new(max_concurrency.max(1)));
    let mut tasks = JoinSet::new();
    for (index, planned) in sources.into_iter().enumerate() {
        let client = Arc::clone(&client);
        let semaphore = Arc::clone(&semaphore);
        tasks.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let started = Instant::now();
            let result = client.fetch(&planned.fetch_url, &planned.validators).await;
            let sitemap = match (&planned.source.collection, &result) {
                (
                    CollectionStrategy::Sitemap {
                        url_prefix,
                        max_new_per_run,
                        ..
                    },
                    Ok(FetchOutcome::Fetched(page)),
                ) => Some(
                    fetch_sitemap_pages(
                        &client,
                        &planned.source,
                        &page.body,
                        url_prefix,
                        *max_new_per_run as usize,
                        &planned.known_urls,
                    )
                    .await,
                ),
                _ => None,
            };
            (
                index,
                Fetched {
                    planned,
                    result,
                    sitemap,
                    duration: started.elapsed(),
                },
            )
        });
    }
    let mut results: Vec<(usize, Fetched)> = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(item) => results.push(item),
            Err(error) => warn!(%error, "tâche de collecte interrompue"),
        }
    }
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, f)| f).collect()
}

async fn fetch_sitemap_pages(
    client: &HttpClient,
    source: &SourceConfig,
    body: &[u8],
    url_prefix: &str,
    max_new_per_run: usize,
    known_urls: &HashSet<String>,
) -> Result<SitemapFetched, ExtractError> {
    let entries = sitemap::parse_urls(body, url_prefix)?;
    let entries_total = entries.len();
    let kind = collect::content_kind_for_source(source);
    let mut items = Vec::new();
    let mut fetched_count = 0;
    let mut incomplete = false;
    let mut seen_in_run = HashSet::new();

    for entry in entries {
        if !seen_in_run.insert(entry.url.clone()) {
            continue;
        }
        let canonical = Url::parse(&entry.url)
            .ok()
            .and_then(|u| normalize::canonical_url(&u));
        if known_urls.contains(&entry.url)
            || canonical.as_deref().is_some_and(|c| known_urls.contains(c))
        {
            continue;
        }
        if fetched_count >= max_new_per_run {
            incomplete = true;
            break;
        }
        fetched_count += 1;
        match client.fetch(&entry.url, &Validators::default()).await {
            Ok(FetchOutcome::Fetched(subpage)) => {
                if let Some(item) = sitemap::extract_page(
                    &subpage.body,
                    subpage.final_url.as_str(),
                    Some(&entry.url),
                    entry.lastmod.as_deref(),
                    kind,
                ) {
                    items.push(item);
                }
            }
            Ok(FetchOutcome::NotModified) => {}
            Err(error) => {
                incomplete = true;
                warn!(
                    source = %source.id,
                    url = %entry.url,
                    %error,
                    "échec de récupération d'une page du sitemap"
                );
            }
        }
    }
    Ok(SitemapFetched {
        entries_total,
        items,
        incomplete,
    })
}

pub struct ProcessOptions<'a> {
    pub trigger: Trigger,
    pub classifier: &'a Classifier,
    pub dry_run: bool,
    pub app_version: &'static str,
}

/// Extrait, écrit et produit le bilan. `started_at` et `finished_at` : RFC 3339 UTC.
pub fn process(
    conn: &mut Connection,
    fetched: Vec<Fetched>,
    not_due: Vec<String>,
    options: &ProcessOptions<'_>,
    started_at: &str,
    finished_at: &str,
    total_duration: Duration,
) -> Result<CrawlReport, CrawlError> {
    let run_id = if options.dry_run {
        None
    } else {
        Some(runs::begin_run(
            conn,
            started_at,
            options.trigger.as_str(),
            false,
            options.app_version,
        )?)
    };

    let mut reports = Vec::with_capacity(fetched.len());
    let written = write_sources(
        conn,
        run_id.as_deref(),
        fetched,
        finished_at,
        options.classifier,
        &mut reports,
    );
    if let (Err(error), Some(run_id)) = (&written, &run_id) {
        // Best effort : l'exécution ne doit pas rester `running` dans l'historique.
        if let Err(finish_error) = runs::finish_run(conn, run_id, finished_at, "failed", "{}") {
            warn!(%finish_error, "impossible de clore l'exécution");
        }
        warn!(%error, run = %run_id, "exécution interrompue");
    }
    written?;

    let totals = totals(&reports);
    let status = run_status(&reports);
    if let Some(run_id) = &run_id {
        let summary = serde_json::to_string(&totals).unwrap_or_else(|_| "{}".to_owned());
        runs::finish_run(conn, run_id, finished_at, status.as_str(), &summary)?;
    }
    Ok(CrawlReport {
        run_id,
        trigger: options.trigger,
        dry_run: options.dry_run,
        started_at: started_at.to_owned(),
        finished_at: finished_at.to_owned(),
        duration_ms: total_duration.as_millis() as u64,
        status,
        totals,
        not_due,
        sources: reports,
    })
}

fn write_sources(
    conn: &mut Connection,
    run_id: Option<&str>,
    fetched: Vec<Fetched>,
    finished_at: &str,
    classifier: &Classifier,
    reports: &mut Vec<SourceReport>,
) -> Result<(), CrawlError> {
    let Some(run_id) = run_id else {
        // Simulation : une seule transaction pour toutes les sources, annulée à la fin.
        // Les compteurs tiennent compte des doublons entre sources ; rien n'est écrit.
        let tx = conn.transaction()?;
        for item in fetched {
            let (report, _) = evaluate(&tx, &item, finished_at, classifier)?;
            log_source(&report);
            reports.push(report);
        }
        return Ok(());
    };
    for item in fetched {
        // Articles, bilan et état de la source dans une seule transaction.
        let tx = conn.transaction()?;
        let (report, state) = evaluate(&tx, &item, finished_at, classifier)?;
        log_source(&report);
        runs::record_source_run(
            &tx,
            run_id,
            &SourceRunRow {
                source_id: &report.source_id,
                status: report.status.as_str(),
                http_status: report.http_status,
                items_seen: report.items_seen,
                items_new: report.items_new,
                items_updated: report.items_updated,
                duplicates: report.duplicates,
                duration_ms: report.duration_ms,
                error: report.error.as_deref(),
            },
        )?;
        runs::update_source_state(&tx, &report.source_id, finished_at, &state)?;
        tx.commit()?;
        reports.push(report);
    }
    Ok(())
}

fn evaluate(
    conn: &Connection,
    item: &Fetched,
    now: &str,
    classifier: &Classifier,
) -> Result<(SourceReport, StateOutcome), CrawlError> {
    let source = &item.planned.source;
    let mut report = SourceReport {
        source_id: source.id.clone(),
        status: SourceStatus::Ok,
        http_status: None,
        items_seen: 0,
        items_new: 0,
        items_updated: 0,
        duplicates: 0,
        duration_ms: item.duration.as_millis() as u64,
        error: None,
    };
    let state = match &item.result {
        Ok(FetchOutcome::NotModified) => {
            report.status = SourceStatus::NotModified;
            report.http_status = Some(304);
            StateOutcome::Success { validators: None }
        }
        Ok(FetchOutcome::Fetched(page)) => {
            report.http_status = Some(page.status);
            let extracted = match &item.sitemap {
                Some(Ok(sm)) => Ok((sm.entries_total, sm.items.clone(), !sm.incomplete)),
                Some(Err(err)) => Err(err.to_string()),
                None => match collect::extract(source, page) {
                    Ok(raw_items) => Ok((raw_items.len(), raw_items, true)),
                    Err(error @ ExtractError::NotImplemented(_)) => {
                        report.status = SourceStatus::Skipped;
                        report.error = Some(error.to_string());
                        return Ok((report, StateOutcome::Skipped));
                    }
                    Err(error) => Err(error.to_string()),
                },
            };
            match extracted {
                Ok((items_seen, raw_items, cache_validators)) => {
                    report.items_seen = items_seen;
                    if items_seen == 0
                        && matches!(
                            source.collection,
                            CollectionStrategy::HtmlList { .. }
                                | CollectionStrategy::Sitemap { .. }
                        )
                        && runs::had_items_previously(conn, &source.id)?
                    {
                        let alert = "alerte : 0 entrée extraite alors que la source en renvoyait précédemment".to_owned();
                        warn!(source = %source.id, "{alert}");
                        report.error = Some(alert.clone());
                        StateOutcome::Degraded { error: alert }
                    } else {
                        store_items(
                            conn,
                            source,
                            &raw_items,
                            &page.final_url,
                            now,
                            classifier,
                            &mut report,
                        )?;
                        // Mémorisés seulement maintenant : les articles sont écrits dans la même transaction.
                        let validators = if cache_validators {
                            let v = &page.validators;
                            Some((v.etag.clone(), v.last_modified.clone()))
                        } else {
                            None
                        };
                        StateOutcome::Success { validators }
                    }
                }
                Err(error) => {
                    report.status = SourceStatus::Error;
                    report.error = Some(error.clone());
                    StateOutcome::Failure { error }
                }
            }
        }
        Err(error @ FetchError::MissingXToken) => {
            // Aucune requête faite : ni échec de collecte, ni source saine.
            report.status = SourceStatus::Skipped;
            report.error = Some(error.to_string());
            StateOutcome::Degraded {
                error: error.to_string(),
            }
        }
        Err(error) => {
            report.http_status = error.http_status();
            report.error = Some(error.to_string());
            if error.is_blocked() {
                report.status = SourceStatus::Blocked;
                StateOutcome::Blocked {
                    error: error.to_string(),
                }
            } else {
                report.status = SourceStatus::Error;
                StateOutcome::Failure {
                    error: error.to_string(),
                }
            }
        }
    };
    Ok((report, state))
}

fn store_items(
    conn: &Connection,
    source: &SourceConfig,
    raw_items: &[RawItem],
    base: &Url,
    now: &str,
    classifier: &Classifier,
    report: &mut SourceReport,
) -> Result<(), CrawlError> {
    for raw in raw_items {
        let Some(mut item) = normalize::normalize_item(raw, base) else {
            debug!(source = %source.id, url = %raw.url, "entrée ignorée (URL ou titre invalide)");
            continue;
        };
        let is_x_post = matches!(source.collection, CollectionStrategy::XAccount { .. });
        if is_x_post {
            // L'export est public et garde son historique : aucun texte de post n'y entre (ADR-0008).
            item.excerpt.clear();
        }
        let written = articles::upsert_item(conn, &source.id, &item, now)?;
        match written.outcome {
            WriteOutcome::New => report.items_new += 1,
            WriteOutcome::Updated => report.items_updated += 1,
            WriteOutcome::Duplicate => report.duplicates += 1,
            WriteOutcome::Unchanged => continue,
        }
        // Le texte complet n'est disponible qu'ici : il sert à classer, puis il est jeté.
        let topics = classifier.classify(
            &item.title,
            &item.text,
            &item.canonical_url,
            &source.id,
            &source.topics,
        );
        articles::assign_rule_topics(conn, &written.article_id, &topics, now)?;
        // Les titres des posts X ne portent que l'auteur et la date : rien à comparer.
        if written.outcome == WriteOutcome::New && !is_x_post {
            articles::flag_similar_title(conn, &written.article_id, now)?;
        }
        score::rescore_article(conn, &written.article_id)?;
    }
    Ok(())
}

fn log_source(report: &SourceReport) {
    match report.status {
        SourceStatus::Error | SourceStatus::Blocked => warn!(
            source = %report.source_id,
            status = report.status.as_str(),
            error = report.error.as_deref().unwrap_or_default(),
            "source en échec"
        ),
        _ => info!(
            source = %report.source_id,
            status = report.status.as_str(),
            items = report.items_seen,
            new = report.items_new,
            duration_ms = report.duration_ms,
            "source traitée"
        ),
    }
}

fn totals(reports: &[SourceReport]) -> Totals {
    let mut totals = Totals {
        sources_queried: reports.len(),
        ..Totals::default()
    };
    for r in reports {
        if matches!(r.status, SourceStatus::Error | SourceStatus::Blocked) {
            totals.sources_in_error += 1;
        }
        totals.items_seen += r.items_seen;
        totals.items_new += r.items_new;
        totals.items_updated += r.items_updated;
        totals.duplicates += r.duplicates;
    }
    totals
}

/// `failed` si toutes les sources interrogées ont échoué, `partial` si certaines.
fn run_status(reports: &[SourceReport]) -> RunStatus {
    let failed = reports
        .iter()
        .filter(|r| matches!(r.status, SourceStatus::Error | SourceStatus::Blocked))
        .count();
    match failed {
        0 => RunStatus::Ok,
        n if n == reports.len() => RunStatus::Failed,
        _ => RunStatus::Partial,
    }
}

/// Indexe les rapports par source, pour les tests et l'affichage.
pub fn by_source(report: &CrawlReport) -> HashMap<&str, &SourceReport> {
    report
        .sources
        .iter()
        .map(|r| (r.source_id.as_str(), r))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(status: SourceStatus) -> SourceReport {
        SourceReport {
            source_id: "s".into(),
            status,
            http_status: None,
            items_seen: 0,
            items_new: 0,
            items_updated: 0,
            duplicates: 0,
            duration_ms: 0,
            error: None,
        }
    }

    #[test]
    fn run_status_reflects_failures() {
        use SourceStatus::*;
        assert_eq!(
            run_status(&[report(Ok), report(NotModified)]),
            RunStatus::Ok
        );
        assert_eq!(run_status(&[report(Ok), report(Error)]), RunStatus::Partial);
        assert_eq!(
            run_status(&[report(Error), report(Blocked)]),
            RunStatus::Failed
        );
        assert_eq!(run_status(&[]), RunStatus::Ok);
    }
}
