//! Requalification des articles déjà stockés : `classify`, `classify --explain`, `rescore`.
//!
//! Le texte intégral n'est pas conservé (ADR-0007) : une reclassification ne voit que le
//! titre, le dernier extrait et l'URL. Elle ajoute des thèmes, n'en retire jamais.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::pipeline::classify::Classifier;
use crate::pipeline::score;
use crate::store::StoreError;
use crate::store::articles;

/// `(id, titre, URL, sources séparées par des espaces, dernier extrait)`.
type ArticleRow = (String, String, String, Option<String>, Option<String>);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReclassifyReport {
    pub articles: usize,
    pub topics_added: usize,
}

pub fn reclassify_all(
    conn: &mut Connection,
    config: &Config,
    now: &str,
) -> Result<ReclassifyReport, StoreError> {
    let classifier = Classifier::new(&config.topics);
    let source_topics: HashMap<&str, &[String]> = config
        .sources
        .iter()
        .map(|s| (s.id.as_str(), s.topics.as_slice()))
        .collect();
    let rows: Vec<ArticleRow> = conn
        .prepare(
            "SELECT a.id, a.title, a.canonical_url,
                    (SELECT group_concat(s.source_id, ' ') FROM article_sightings s WHERE s.article_id = a.id),
                    (SELECT v.excerpt FROM article_versions v WHERE v.article_id = a.id
                     ORDER BY v.version_no DESC LIMIT 1)
             FROM articles a ORDER BY a.id",
        )?
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;

    let tx = conn.transaction()?;
    let mut report = ReclassifyReport {
        articles: rows.len(),
        ..ReclassifyReport::default()
    };
    for (id, title, url, sources, excerpt) in rows {
        // Les thèmes de chaque source ayant vu l'article s'appliquent, comme lors de la collecte.
        for source in sources
            .as_deref()
            .unwrap_or_default()
            .split(' ')
            .filter(|s| !s.is_empty())
        {
            let topics = source_topics.get(source).copied().unwrap_or(&[]);
            let matches = classifier.classify(
                &title,
                excerpt.as_deref().unwrap_or(""),
                &url,
                source,
                topics,
            );
            report.topics_added += articles::assign_rule_topics(&tx, &id, &matches, now)?;
        }
    }
    score::rescore_all_with_options(&tx, config.settings.llm.enable_score_v2)?;
    tx.commit()?;
    Ok(report)
}

#[derive(Debug, Clone, Serialize)]
pub struct Explanation {
    pub id: String,
    pub title: String,
    pub url: String,
    pub content_kind: String,
    pub primary_source: String,
    pub sources: Vec<String>,
    pub topics: Vec<(String, String, String)>,
    pub score: i64,
    pub score_details: serde_json::Value,
    pub possible_duplicate_of: Option<String>,
}

pub fn explain(conn: &Connection, id: &str) -> Result<Option<Explanation>, StoreError> {
    let Some((title, url, kind, source, score, details, duplicate)) = conn
        .query_row(
            "SELECT title, canonical_url, content_kind, primary_source_id, score, score_details,
                    possible_duplicate_of FROM articles WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let sources = conn
        .prepare("SELECT source_id FROM article_sightings WHERE article_id = ?1 ORDER BY first_seen_at, source_id")?
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let topics = conn
        .prepare(
            "SELECT topic_id, method, COALESCE(evidence, '') FROM article_topics
             WHERE article_id = ?1 ORDER BY topic_id, method",
        )?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    Ok(Some(Explanation {
        id: id.to_owned(),
        title,
        url,
        content_kind: kind,
        primary_source: source,
        sources,
        topics,
        score,
        score_details: serde_json::from_str(&details).unwrap_or(serde_json::Value::Null),
        possible_duplicate_of: duplicate,
    }))
}
