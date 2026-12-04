//! Export / import JSONL déterministe : le format de référence durable (ADR-0002).
//!
//! - Une ligne JSON par enregistrement, clés triées, lignes triées par clé primaire.
//! - Tables volumineuses partitionnées par mois (`articles/2026-12.jsonl`).
//! - Aucun horodatage d'export : une base inchangée produit des fichiers identiques
//!   octet pour octet, donc aucun commit sur la branche `data`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Map, Value as Json};

use super::StoreError;
use super::migrations::{LATEST_SCHEMA_VERSION, schema_version};

/// Version du format d'export. L'import doit rester compatible avec la version précédente.
pub const FORMAT_VERSION: i64 = 1;
const META_FILE: &str = "meta.json";

struct TableSpec {
    name: &'static str,
    order_by: &'static str,
    /// Expression SQL donnant la date de partition ; `None` = un seul fichier.
    partition_by: Option<&'static str>,
}

const TABLES: &[TableSpec] = &[
    TableSpec {
        name: "sources",
        order_by: "id",
        partition_by: None,
    },
    TableSpec {
        name: "source_state",
        order_by: "source_id",
        partition_by: None,
    },
    TableSpec {
        name: "topics",
        order_by: "id",
        partition_by: None,
    },
    TableSpec {
        name: "articles",
        order_by: "id",
        partition_by: Some("first_seen_at"),
    },
    TableSpec {
        name: "article_sightings",
        order_by: "article_id, source_id",
        partition_by: Some("first_seen_at"),
    },
    TableSpec {
        name: "article_versions",
        order_by: "article_id, version_no",
        partition_by: Some("fetched_at"),
    },
    TableSpec {
        name: "article_topics",
        order_by: "article_id, topic_id, method",
        partition_by: Some("assigned_at"),
    },
    TableSpec {
        name: "observations",
        order_by: "id",
        partition_by: None,
    },
    TableSpec {
        name: "observation_articles",
        order_by: "observation_id, article_id",
        partition_by: None,
    },
    TableSpec {
        name: "observation_events",
        order_by: "observation_id, at, field",
        partition_by: None,
    },
    TableSpec {
        name: "collection_runs",
        order_by: "id",
        partition_by: Some("started_at"),
    },
    TableSpec {
        name: "source_runs",
        order_by: "run_id, source_id",
        partition_by: Some(
            "(SELECT r.started_at FROM collection_runs r WHERE r.id = source_runs.run_id)",
        ),
    },
    TableSpec {
        name: "llm_analyses",
        order_by: "id",
        partition_by: Some("created_at"),
    },
    TableSpec {
        name: "digests",
        order_by: "id",
        partition_by: None,
    },
];

#[derive(Debug, Default)]
pub struct ExportReport {
    pub rows: BTreeMap<&'static str, usize>,
    pub files_written: usize,
    pub files_unchanged: usize,
    pub files_removed: usize,
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub rows: BTreeMap<&'static str, usize>,
    pub files: usize,
}

pub fn export(conn: &Connection, dir: &Path) -> Result<ExportReport, StoreError> {
    let mut report = ExportReport::default();
    let mut files: BTreeMap<PathBuf, String> = BTreeMap::new();

    for spec in TABLES {
        let sql = format!(
            "SELECT {} AS __partition, * FROM {} ORDER BY {}",
            spec.partition_by.unwrap_or("NULL"),
            spec.name,
            spec.order_by
        );
        let mut stmt = conn.prepare(&sql)?;
        let columns: Vec<String> = stmt.column_names().skip(1).map(str::to_owned).collect();
        let mut rows = stmt.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            let mut object = Map::new();
            for (index, column) in columns.iter().enumerate() {
                let value = to_json(row.get_ref(index + 1)?)
                    .map_err(|msg| StoreError::Format(format!("{}.{column} : {msg}", spec.name)))?;
                object.insert(column.clone(), value);
            }
            let partition: Option<String> = row.get(0)?;
            let content = files
                .entry(file_for(spec, partition.as_deref()))
                .or_default();
            content.push_str(&Json::Object(object).to_string());
            content.push('\n');
            count += 1;
        }
        report.rows.insert(spec.name, count);
    }

    let meta = serde_json::json!({
        "format_version": FORMAT_VERSION,
        "schema_version": schema_version(conn)?,
    });
    let meta =
        serde_json::to_string_pretty(&meta).map_err(|err| StoreError::Format(err.to_string()))?;
    files.insert(PathBuf::from(META_FILE), meta + "\n");

    write_files(dir, &files, &mut report)?;
    Ok(report)
}

/// Importe un export dans une base **vide** (déjà migrée). Tout ou rien.
pub fn import(conn: &mut Connection, dir: &Path) -> Result<ImportReport, StoreError> {
    let mut report = ImportReport::default();
    let meta_path = dir.join(META_FILE);
    if !meta_path.exists() {
        if managed_data_files(dir)?.is_empty() {
            return Ok(report);
        }
        return Err(StoreError::Format(format!(
            "{} absent alors que {} contient des données",
            meta_path.display(),
            dir.display()
        )));
    }
    check_meta(&meta_path)?;

    for spec in TABLES {
        let count: i64 =
            conn.query_row(&format!("SELECT COUNT(*) FROM {}", spec.name), [], |row| {
                row.get(0)
            })?;
        if count > 0 {
            return Err(StoreError::NotEmpty(spec.name.to_owned()));
        }
    }

    let tx = conn.transaction()?;
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    for spec in TABLES {
        let allowed = table_columns(&tx, spec.name)?;
        let mut count = 0;
        for path in files_of(dir, spec)? {
            report.files += 1;
            let text = fs::read_to_string(&path).map_err(io_error(&path))?;
            for (index, line) in text
                .lines()
                .enumerate()
                .filter(|(_, l)| !l.trim().is_empty())
            {
                let at = format!("{}:{}", path.display(), index + 1);
                let object: Map<String, Json> =
                    serde_json::from_str(line).map_err(|source| StoreError::Json {
                        path: path.clone(),
                        line: index + 1,
                        source,
                    })?;
                if let Some(unknown) = object.keys().find(|c| !allowed.contains(*c)) {
                    return Err(StoreError::Format(format!(
                        "{at} : colonne inconnue `{unknown}` pour la table `{}`",
                        spec.name
                    )));
                }
                let values = object
                    .values()
                    .map(to_sql)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|msg| StoreError::Format(format!("{at} : {msg}")))?;
                // Les noms de colonnes ont été vérifiés contre le schéma : l'interpolation est sûre.
                let sql = format!(
                    "INSERT INTO {} ({}) VALUES ({})",
                    spec.name,
                    object
                        .keys()
                        .map(|c| format!("\"{c}\""))
                        .collect::<Vec<_>>()
                        .join(", "),
                    vec!["?"; object.len()].join(", ")
                );
                tx.prepare_cached(&sql)?
                    .execute(params_from_iter(values))
                    .map_err(|err| StoreError::Format(format!("{at} : {err}")))?;
                count += 1;
            }
        }
        report.rows.insert(spec.name, count);
    }

    let violations: i64 =
        tx.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if violations > 0 {
        return Err(StoreError::Format(format!(
            "import annulé : {violations} référence(s) cassée(s) dans {}",
            dir.display()
        )));
    }
    tx.commit()?;
    Ok(report)
}

fn check_meta(path: &Path) -> Result<(), StoreError> {
    let text = fs::read_to_string(path).map_err(io_error(path))?;
    let meta: Json = serde_json::from_str(&text).map_err(|source| StoreError::Json {
        path: path.to_owned(),
        line: 1,
        source,
    })?;
    let format = meta.get("format_version").and_then(Json::as_i64);
    if format != Some(FORMAT_VERSION) {
        return Err(StoreError::Format(format!(
            "{} : format_version {format:?} non supporté (attendu {FORMAT_VERSION})",
            path.display()
        )));
    }
    match meta.get("schema_version").and_then(Json::as_i64) {
        Some(version) if (1..=LATEST_SCHEMA_VERSION).contains(&version) => Ok(()),
        other => Err(StoreError::Format(format!(
            "{} : schema_version {other:?} incompatible avec ce binaire (max {LATEST_SCHEMA_VERSION})",
            path.display()
        ))),
    }
}

fn table_columns(conn: &Connection, table: &str) -> Result<BTreeSet<String>, StoreError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let columns = stmt
        .query_map([table], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(columns)
}

fn file_for(spec: &TableSpec, partition: Option<&str>) -> PathBuf {
    match spec.partition_by {
        None => PathBuf::from(format!("{}.jsonl", spec.name)),
        Some(_) => PathBuf::from(spec.name).join(format!("{}.jsonl", month_of(partition))),
    }
}

/// `YYYY-MM` d'un horodatage RFC 3339, ou `undated`.
fn month_of(timestamp: Option<&str>) -> &str {
    timestamp
        .and_then(|t| t.get(..7))
        .filter(|m| {
            let b = m.as_bytes();
            b[4] == b'-' && b[..4].iter().chain(&b[5..]).all(u8::is_ascii_digit)
        })
        .unwrap_or("undated")
}

/// Fichiers d'une table, dans les deux formes possibles (unique ou partitionnée), triés.
fn files_of(dir: &Path, spec: &TableSpec) -> Result<Vec<PathBuf>, StoreError> {
    let mut files = Vec::new();
    let single = dir.join(format!("{}.jsonl", spec.name));
    if single.is_file() {
        files.push(single);
    }
    let partitions = dir.join(spec.name);
    if partitions.is_dir() {
        let mut parts = Vec::new();
        for entry in fs::read_dir(&partitions).map_err(io_error(&partitions))? {
            let path = entry.map_err(io_error(&partitions))?.path();
            if path.extension().is_some_and(|e| e == "jsonl") {
                parts.push(path);
            }
        }
        parts.sort();
        files.extend(parts);
    }
    Ok(files)
}

fn managed_data_files(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let mut files = Vec::new();
    for spec in TABLES {
        files.extend(files_of(dir, spec)?);
    }
    Ok(files)
}

fn write_files(
    dir: &Path,
    files: &BTreeMap<PathBuf, String>,
    report: &mut ExportReport,
) -> Result<(), StoreError> {
    fs::create_dir_all(dir).map_err(io_error(dir))?;

    for stale in managed_data_files(dir)? {
        let relative = stale.strip_prefix(dir).unwrap_or(&stale);
        if !files.contains_key(relative) {
            fs::remove_file(&stale).map_err(io_error(&stale))?;
            report.files_removed += 1;
            if let Some(parent) = stale.parent().filter(|p| *p != dir) {
                // Échoue sans conséquence si le répertoire n'est pas vide.
                let _ = fs::remove_dir(parent);
            }
        }
    }

    for (relative, content) in files {
        let path = dir.join(relative);
        if fs::read_to_string(&path).is_ok_and(|existing| existing == *content) {
            report.files_unchanged += 1;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error(parent))?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, content).map_err(io_error(&tmp))?;
        fs::rename(&tmp, &path).map_err(io_error(&path))?;
        report.files_written += 1;
    }
    Ok(())
}

fn to_json(value: ValueRef<'_>) -> Result<Json, String> {
    Ok(match value {
        ValueRef::Null => Json::Null,
        ValueRef::Integer(i) => Json::from(i),
        ValueRef::Real(f) => serde_json::Number::from_f64(f)
            .map(Json::Number)
            .ok_or_else(|| format!("réel non représentable en JSON ({f})"))?,
        ValueRef::Text(bytes) => {
            Json::String(String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())?)
        }
        ValueRef::Blob(_) => return Err("les BLOB ne sont pas exportables".to_owned()),
    })
}

fn to_sql(value: &Json) -> Result<Value, String> {
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Integer(i64::from(*b)),
        Json::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Value::Integer(i),
            (None, Some(f)) => Value::Real(f),
            _ => return Err(format!("nombre non supporté : {n}")),
        },
        Json::String(s) => Value::Text(s.clone()),
        Json::Array(_) | Json::Object(_) => return Err("valeur composite non supportée".to_owned()),
    })
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_of_the_schema_is_exported() {
        let conn = crate::store::open_in_memory().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let schema: BTreeSet<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let exported: BTreeSet<String> = TABLES.iter().map(|t| t.name.to_owned()).collect();
        assert_eq!(
            schema, exported,
            "toute nouvelle table doit être déclarée dans TABLES"
        );
    }

    #[test]
    fn month_partitions() {
        assert_eq!(month_of(Some("2026-12-04T05:17:00Z")), "2026-12");
        assert_eq!(month_of(None), "undated");
        assert_eq!(month_of(Some("garbage")), "undated");
        assert_eq!(month_of(Some("2026/12/04")), "undated");
    }
}
