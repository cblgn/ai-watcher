//! Interface en ligne de commande. Aucune logique métier ici : uniquement le câblage
//! entre arguments, configuration, base et affichage.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use rusqlite::Connection;
use tracing::{info, warn};

use observatory::config::{Config, Severity};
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
    /// Indicateurs de la base.
    Stats,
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
            list_sources(&config);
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
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn list_sources(config: &Config) {
    println!(
        "{:<30} {:<10} {:>4} {:<16} {:<6} {:<7} NOM",
        "ID", "CONFIANCE", "PRIO", "STRATÉGIE", "FRÉQ.", "ACTIVE"
    );
    for s in &config.sources {
        println!(
            "{:<30} {:<10} {:>4} {:<16} {:<6} {:<7} {}",
            s.id,
            s.trust_level.as_str(),
            s.priority,
            s.collection.name(),
            s.update_frequency,
            if s.enabled { "oui" } else { "non" },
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
