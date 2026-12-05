//! Interface en ligne de commande. Aucune logique métier ici : uniquement le câblage
//! entre arguments, configuration, base et affichage.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use rusqlite::Connection;
use tracing::{info, warn};

use observatory::collect::http::{HttpClient, HttpConfig};
use observatory::config::{Config, Severity};
use observatory::pipeline::classify::Classifier;
use observatory::pipeline::crawl::{
    self, CrawlReport, ProcessOptions, RunStatus, Selection, Trigger,
};
use observatory::pipeline::{requalify, score};
use observatory::store;

/// Code de sortie d'une configuration invalide (distinct d'une erreur d'exécution, 1).
pub const EXIT_INVALID_CONFIG: u8 = 2;

#[derive(Debug, Parser)]
#[command(
    name = "observatory",
    version,
    about = "Observatoire de l'ingénierie logicielle agentique"
)]
pub struct Cli {
    /// Répertoire contenant settings.toml, sources.toml et topics.toml.
    #[arg(long, global = true, default_value = "config")]
    pub config_dir: PathBuf,
    /// Base SQLite (défaut : `storage.database` de settings.toml).
    #[arg(long, global = true)]
    pub db: Option<PathBuf>,
    #[arg(long, global = true, value_enum, default_value_t = LogFormat::Text)]
    pub log_format: LogFormat,
    /// Augmente la verbosité (-v : debug, -vv : trace). `RUST_LOG` est prioritaire.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum LogFormat {
    Text,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Gestion des sources déclarées.
    #[command(subcommand)]
    Sources(SourcesCommand),
    /// Gestion de la base : migrations, export et import JSONL.
    #[command(subcommand)]
    Db(DbCommand),
    /// Collecte les sources dont la fréquence est échue (voir --all, --source).
    Crawl(CrawlArgs),
    /// Reclasse les articles stockés (ajoute des thèmes) et recalcule les scores.
    Classify {
        /// Affiche les thèmes, leurs preuves et le détail du score d'un article.
        #[arg(long, value_name = "ARTICLE_ID")]
        explain: Option<String>,
    },
    /// Recalcule tous les scores (après un changement de pondération).
    Rescore,
    /// Génère le contenu Zola dans `site/content/`.
    Build {
        /// Répertoire cible du contenu généré.
        #[arg(long, default_value = "site/content")]
        output: PathBuf,
    },
    /// Génération des briefings déterministes.
    #[command(subcommand)]
    Digest(DigestCommand),
    /// Gestion des observations éditoriales (`editorial/observations/*.toml`).
    #[command(subcommand)]
    Observations(ObservationsCommand),
    /// Qualification LLM optionnelle (`settings.toml` -> `[llm]`).
    #[command(subcommand)]
    Llm(LlmCommand),
    /// Applique la politique de rétention (`source_runs`, `llm_analyses` obsolètes).
    Gc {
        /// Affiche ce qui serait supprimé sans modifier la base.
        #[arg(long)]
        dry_run: bool,
    },
    /// Indicateurs de la base.
    Stats,
}

#[derive(Debug, Subcommand)]
pub enum LlmCommand {
    /// Qualifie les articles non encore analysés (sauté proprement si `provider = "none"` ou clé absente).
    Qualify {
        /// Surcharge le plafond d'articles pour cette exécution.
        #[arg(long)]
        max_articles: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
pub enum DigestCommand {
    /// Génère le briefing hebdomadaire (7 derniers jours jusqu'à `--date` ou aujourd'hui UTC).
    Weekly {
        /// Date de fin de période (YYYY-MM-DD, défaut : aujourd'hui UTC).
        #[arg(long)]
        date: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ObservationsCommand {
    /// Valide les fichiers TOML d'observations contre la base SQLite.
    Validate {
        #[arg(long, default_value = "editorial/observations")]
        dir: PathBuf,
    },
    /// Synchronise les observations éditoriales dans SQLite et journalise les changements.
    Sync {
        #[arg(long, default_value = "editorial/observations")]
        dir: PathBuf,
    },
}

#[derive(Debug, clap::Args)]
pub struct CrawlArgs {
    /// Collecte cette source uniquement, même désactivée ou non échue.
    #[arg(long, conflicts_with = "all")]
    pub source: Option<String>,
    /// Collecte toutes les sources actives, sans tenir compte de leur fréquence.
    #[arg(long)]
    pub all: bool,
    /// Simulation : télécharge et extrait, mais n'écrit rien en base.
    #[arg(long)]
    pub dry_run: bool,
    /// Écrit le bilan JSON dans ce fichier.
    #[arg(long)]
    pub report: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum SourcesCommand {
    /// Liste les sources de la configuration.
    List,
    /// Vérifie la configuration et affiche toutes les anomalies.
    Validate,
}

#[derive(Debug, Subcommand)]
pub enum DbCommand {
    /// Crée ou met à jour le schéma et synchronise la configuration.
    Migrate,
    /// Écrit l'export JSONL déterministe.
    Export {
        /// Répertoire cible (défaut : `storage.data_dir`).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Charge un export JSONL dans une base vide.
    Import {
        /// Répertoire source (défaut : `storage.data_dir`).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

/// Configuration invalide : produit le code de sortie [`EXIT_INVALID_CONFIG`].
#[derive(Debug, thiserror::Error)]
#[error("configuration invalide ({0} erreur(s)) : lancer `observatory sources validate`")]
pub struct InvalidConfig(pub usize);

pub fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Sources(SourcesCommand::Validate) => validate(&cli.config_dir),
        Command::Sources(SourcesCommand::List) => {
            let config = load_valid_config(&cli.config_dir)?;
            let path = db_path(&cli.db, &config);
            let states = if path.is_file() {
                store::open(&path)
                    .ok()
                    .and_then(|conn| store::runs::source_states(&conn).ok())
                    .unwrap_or_default()
            } else {
                std::collections::HashMap::new()
            };
            list_sources(&config, &states);
            Ok(ExitCode::SUCCESS)
        }
        Command::Db(DbCommand::Migrate) => {
            let config = load_valid_config(&cli.config_dir)?;
            let path = db_path(&cli.db, &config);
            open_synced(&path, &config)?;
            println!(
                "Base {} à jour (schéma v{}).",
                path.display(),
                store::LATEST_SCHEMA_VERSION
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Db(DbCommand::Export { dir }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let dir = dir.unwrap_or_else(|| config.settings.storage.data_dir.clone());
            let report = store::export(&conn, &dir)
                .with_context(|| format!("export vers {}", dir.display()))?;
            println!(
                "Export {} : {} fichier(s) écrit(s), {} inchangé(s), {} supprimé(s).",
                dir.display(),
                report.files_written,
                report.files_unchanged,
                report.files_removed
            );
            print_rows(&report.rows);
            Ok(ExitCode::SUCCESS)
        }
        Command::Db(DbCommand::Import { dir }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let path = db_path(&cli.db, &config);
            let mut conn =
                store::open(&path).with_context(|| format!("ouverture de {}", path.display()))?;
            let dir = dir.unwrap_or_else(|| config.settings.storage.data_dir.clone());
            let report = store::import(&mut conn, &dir)
                .with_context(|| format!("import depuis {}", dir.display()))?;
            if report.files == 0 {
                warn!(dir = %dir.display(), "aucune donnée à importer");
            }
            sync(&mut conn, &config)?;
            println!(
                "Import {} → {} : {} fichier(s).",
                dir.display(),
                path.display(),
                report.files
            );
            print_rows(&report.rows);
            Ok(ExitCode::SUCCESS)
        }
        Command::Crawl(args) => {
            let config = load_valid_config(&cli.config_dir)?;
            let mut conn = open_synced(&db_path(&cli.db, &config), &config)?;
            crawl(&mut conn, &config, args)
        }
        Command::Classify { explain } => {
            let config = load_valid_config(&cli.config_dir)?;
            let mut conn = open_synced(&db_path(&cli.db, &config), &config)?;
            match explain {
                Some(id) => {
                    let Some(e) = requalify::explain(&conn, &id)? else {
                        anyhow::bail!("article inconnu « {id} »");
                    };
                    print_explanation(&e);
                }
                None => {
                    let report = requalify::reclassify_all(&mut conn, &config, &now())?;
                    println!(
                        "{} article(s) reclassé(s) : {} thème(s) ajouté(s), scores recalculés.",
                        report.articles, report.topics_added
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Rescore => {
            let config = load_valid_config(&cli.config_dir)?;
            let mut conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let v2 = config.settings.llm.enable_score_v2;
            let tx = conn.transaction()?;
            let count = score::rescore_all_with_options(&tx, v2)?;
            tx.commit()?;
            println!(
                "{count} score(s) recalculé(s) (barème v{}).",
                if v2 {
                    score::SCORING_VERSION_V2
                } else {
                    score::SCORING_VERSION
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Build { output } => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let report = observatory::site::build(&conn, &output)
                .with_context(|| format!("génération dans {}", output.display()))?;
            println!(
                "Contenu généré dans {} : {} article(s), {} source(s), {} fichier(s).",
                output.display(),
                report.articles,
                report.sources,
                report.files_written
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Digest(DigestCommand::Weekly { date }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let now_ts = now();
            let end_date = date.unwrap_or_else(|| now_ts[..10].to_owned());
            let d = observatory::digest::generate_weekly(&conn, &end_date, &now_ts)?;
            println!(
                "Briefing {} généré ({} → {}, {} article(s)).",
                d.id, d.period_start, d.period_end, d.article_count
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Observations(ObservationsCommand::Validate { dir }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let obs = observatory::editorial::load_observations(&dir)?;
            observatory::editorial::validate_observations(&conn, &obs)?;
            println!("{} observation(s) valide(s).", obs.len());
            Ok(ExitCode::SUCCESS)
        }
        Command::Observations(ObservationsCommand::Sync { dir }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let mut conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let obs = observatory::editorial::load_observations(&dir)?;
            let report = observatory::editorial::sync_observations(&mut conn, &obs, &now())?;
            println!(
                "{} observation(s) synchronisée(s), {} modifiée(s), {} événement(s) enregistré(s).",
                report.observations, report.changed, report.events_recorded
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Llm(LlmCommand::Qualify { max_articles }) => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let Some(provider) = observatory::llm::from_settings(&config.settings.llm)? else {
                println!("Qualification LLM sautée (provider = none ou clé API absente).");
                return Ok(ExitCode::SUCCESS);
            };
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .context("démarrage du runtime tokio")?;
            let limit = max_articles.unwrap_or(config.settings.llm.max_articles_per_run);
            let report = runtime.block_on(observatory::llm::qualify_articles(
                &conn,
                provider.as_ref(),
                limit,
                config.settings.llm.max_tokens_per_run,
                &now(),
            ))?;
            println!(
                "LLM ({}/{}) : {} analysé(s), {} en cache, tokens in/out {}/{}{}.",
                provider.provider_name(),
                provider.model_name(),
                report.analyzed,
                report.skipped_cached,
                report.tokens_in,
                report.tokens_out,
                if report.stopped_by_budget {
                    " (plafond atteint)"
                } else {
                    ""
                }
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Gc { dry_run } => {
            let config = load_valid_config(&cli.config_dir)?;
            let mut conn = open_synced(&db_path(&cli.db, &config), &config)?;
            let report = store::gc::run_gc(
                &mut conn,
                config.settings.retention.source_runs_days,
                jiff::Timestamp::now(),
                dry_run,
            )?;
            let mode = if report.dry_run { " (simulation)" } else { "" };
            println!(
                "Rétention{mode} : {} source_runs, {} llm_analyses obsolète(s) supprimé(s).",
                report.source_runs_deleted, report.llm_analyses_deleted
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Stats => {
            let config = load_valid_config(&cli.config_dir)?;
            let conn = open_synced(&db_path(&cli.db, &config), &config)?;
            print_stats(&store::stats(&conn)?);
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn validate(dir: &Path) -> Result<ExitCode> {
    let config = match Config::load(dir) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("[erreur] {:#}", anyhow::Error::from(err));
            return Ok(ExitCode::from(EXIT_INVALID_CONFIG));
        }
    };
    let issues = config.validate();
    for issue in &issues {
        println!("{issue}");
    }
    let errors = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .count();
    println!(
        "{} source(s), {} thème(s) : {errors} erreur(s), {} avertissement(s).",
        config.sources.len(),
        config.topics.len(),
        issues.len() - errors
    );
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_INVALID_CONFIG)
    })
}

fn load_valid_config(dir: &Path) -> Result<Config> {
    let config = Config::load(dir)?;
    let issues = config.validate();
    for issue in &issues {
        match issue.severity {
            Severity::Error => tracing::error!("{issue}"),
            Severity::Warning => warn!("{issue}"),
        }
    }
    let errors = issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .count();
    if errors > 0 {
        return Err(InvalidConfig(errors).into());
    }
    Ok(config)
}

fn db_path(cli_db: &Option<PathBuf>, config: &Config) -> PathBuf {
    cli_db
        .clone()
        .unwrap_or_else(|| config.settings.storage.database.clone())
}

fn open_synced(path: &Path, config: &Config) -> Result<Connection> {
    let mut conn = store::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
    sync(&mut conn, config)?;
    Ok(conn)
}

fn sync(conn: &mut Connection, config: &Config) -> Result<()> {
    let report =
        store::sync_config(conn, config, &now()).context("synchronisation de la configuration")?;
    if report != store::SyncReport::default() {
        info!(
            added = report.sources_added,
            updated = report.sources_updated,
            retired = report.sources_retired,
            topics_retired = report.topics_retired,
            "configuration synchronisée"
        );
    }
    Ok(())
}

/// Horodatage UTC RFC 3339 à la seconde, format de toutes les dates stockées.
fn now() -> String {
    format_timestamp(jiff::Timestamp::now())
}

fn format_timestamp(ts: jiff::Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Code de sortie quand toutes les sources interrogées ont échoué.
pub const EXIT_CRAWL_FAILED: u8 = 3;

fn crawl(conn: &mut Connection, config: &Config, args: CrawlArgs) -> Result<ExitCode> {
    let selection = match (args.source, args.all) {
        (Some(id), _) => Selection::Source(id),
        (None, true) => Selection::All,
        (None, false) => Selection::Due,
    };
    let started = std::time::Instant::now();
    let started_ts = jiff::Timestamp::now();
    let plan = crawl::plan(conn, config, &selection, started_ts)?;
    if plan.sources.is_empty() {
        println!(
            "Aucune source à collecter ({} non échue(s)). Utiliser --all pour forcer.",
            plan.not_due.len()
        );
        return Ok(ExitCode::SUCCESS);
    }

    let client = Arc::new(HttpClient::new(HttpConfig::from(&config.settings.http))?);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("démarrage du runtime tokio")?;
    let fetched = runtime.block_on(crawl::fetch_all(
        client,
        plan.sources,
        config.settings.http.max_concurrency,
    ));

    let classifier = Classifier::new(&config.topics);
    let options = ProcessOptions {
        trigger: trigger_from_env(),
        classifier: &classifier,
        dry_run: args.dry_run,
        app_version: env!("CARGO_PKG_VERSION"),
    };
    let report = crawl::process(
        conn,
        fetched,
        plan.not_due,
        &options,
        &format_timestamp(started_ts),
        &now(),
        started.elapsed(),
    )?;

    print_crawl_report(&report);
    if let Some(path) = args.report {
        let json = serde_json::to_string_pretty(&report)?;
        std::fs::write(&path, json + "\n")
            .with_context(|| format!("écriture de {}", path.display()))?;
    }
    Ok(match report.status {
        RunStatus::Failed => ExitCode::from(EXIT_CRAWL_FAILED),
        RunStatus::Ok | RunStatus::Partial => ExitCode::SUCCESS,
    })
}

/// GitHub Actions expose l'événement déclencheur ; ailleurs, l'exécution est locale.
fn trigger_from_env() -> Trigger {
    match (
        std::env::var("GITHUB_ACTIONS").as_deref(),
        std::env::var("GITHUB_EVENT_NAME").as_deref(),
    ) {
        (Ok("true"), Ok("schedule")) => Trigger::Schedule,
        (Ok("true"), _) => Trigger::Manual,
        _ => Trigger::Local,
    }
}

fn print_explanation(e: &requalify::Explanation) {
    println!("{} — {}", e.id, e.title);
    println!("URL : {}", e.url);
    println!(
        "Nature : {} ; source principale : {}",
        e.content_kind, e.primary_source
    );
    println!("Vu par : {}", e.sources.join(", "));
    if let Some(other) = &e.possible_duplicate_of {
        println!("Doublon possible de : {other} (titre très proche, non fusionné)");
    }
    println!("Thèmes :");
    if e.topics.is_empty() {
        println!("  (aucun)");
    }
    for (topic, method, evidence) in &e.topics {
        println!("  {topic:<24} {method:<7} {evidence}");
    }
    println!("Score : {} / 100 — {}", e.score, e.score_details);
}

fn print_crawl_report(report: &CrawlReport) {
    let mode = if report.dry_run {
        " (simulation, rien n'est écrit)"
    } else {
        ""
    };
    println!(
        "Collecte {}{mode} : {}",
        report.run_id.as_deref().unwrap_or("-"),
        report.status.as_str()
    );
    println!(
        "{:<30} {:<13} {:>5} {:>6} {:>6} {:>8}  ERREUR",
        "SOURCE", "STATUT", "HTTP", "VUS", "NOUV.", "MS"
    );
    for s in &report.sources {
        println!(
            "{:<30} {:<13} {:>5} {:>6} {:>6} {:>8}  {}",
            s.source_id,
            s.status.as_str(),
            s.http_status
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".into()),
            s.items_seen,
            s.items_new,
            s.duration_ms,
            s.error.as_deref().unwrap_or("")
        );
    }
    let t = &report.totals;
    println!(
        "Sources interrogées : {} ; en erreur : {} ; non échues : {}",
        t.sources_queried,
        t.sources_in_error,
        report.not_due.len()
    );
    println!(
        "Articles détectés : {} ; nouveaux : {} ; mis à jour : {} ; doublons : {} ; durée : {} ms",
        t.items_seen, t.items_new, t.items_updated, t.duplicates, report.duration_ms
    );
}

fn list_sources(
    config: &Config,
    states: &std::collections::HashMap<String, store::runs::SourceState>,
) {
    println!(
        "{:<30} {:<10} {:>4} {:<16} {:<6} {:<7} {:<9} {:<20} NOM",
        "ID", "CONFIANCE", "PRIO", "STRATÉGIE", "FRÉQ.", "ACTIVE", "ÉTAT", "DERN. RÉUSSITE"
    );
    for s in &config.sources {
        let state = states.get(&s.id);
        let status = state.map(|st| st.status.as_str()).unwrap_or("-");
        let last_ok = state
            .and_then(|st| st.last_success_at.as_deref())
            .unwrap_or("-");
        println!(
            "{:<30} {:<10} {:>4} {:<16} {:<6} {:<7} {:<9} {:<20} {}",
            s.id,
            s.trust_level.as_str(),
            s.priority,
            s.collection.name(),
            s.update_frequency,
            if s.enabled { "oui" } else { "non" },
            status,
            last_ok,
            s.name
        );
    }
}

fn print_rows(rows: &std::collections::BTreeMap<&'static str, usize>) {
    for (table, count) in rows.iter().filter(|(_, c)| **c > 0) {
        println!("  {table:<22} {count:>8}");
    }
}

fn print_stats(stats: &store::Stats) {
    println!("Schéma : v{}", stats.schema_version);
    println!(
        "Sources : {} active(s), {} retirée(s)",
        stats.active_sources, stats.retired_sources
    );
    for (status, count) in &stats.source_status {
        println!("  {status:<22} {count:>8}");
    }
    println!("Contenu :");
    for (table, count) in &stats.table_rows {
        println!("  {table:<22} {count:>8}");
    }
    match &stats.last_run {
        Some(run) => println!(
            "Dernière collecte : {} ({}, {})",
            run.started_at, run.id, run.status
        ),
        None => println!("Dernière collecte : aucune"),
    }
}
