//! Génération de briefings hebdomadaires déterministes (sans LLM).
//!
//! Regroupe les articles des 7 derniers jours : top par thème, nouveautés des outils,
//! releases majeures, et sources en erreur ou dégradées.

use std::collections::{BTreeMap, BTreeSet};

use jiff::{ToSpan, civil::Date};
use rusqlite::{Connection, params};

use crate::pipeline::normalize::collapse_whitespace;

#[derive(Debug, thiserror::Error)]
pub enum DigestError {
    #[error("lecture SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("date invalide « {0} » (attendu : YYYY-MM-DD)")]
    InvalidDate(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedDigest {
    pub id: String,
    pub period_start: String,
    pub period_end: String,
    pub article_count: usize,
    pub body_md: String,
    pub article_ids: Vec<String>,
}

struct DigestArticle {
    id: String,
    title: String,
    url: String,
    content_kind: String,
    score: i64,
    source_name: String,
    trust_level: String,
    published_or_seen: String,
}

/// Génère et enregistre (idempotent sur `id`) le briefing hebdomadaire pour la fenêtre
/// de 7 jours se terminant à `end_date` (`YYYY-MM-DD`, UTC).
pub fn generate_weekly(
    conn: &Connection,
    end_date: &str,
    now_rfc3339: &str,
) -> Result<GeneratedDigest, DigestError> {
    let end: Date = end_date
        .trim()
        .parse()
        .map_err(|_| DigestError::InvalidDate(end_date.to_owned()))?;
    let start = end
        .checked_sub(6.days())
        .map_err(|_| DigestError::InvalidDate(end_date.to_owned()))?;

    let iso = end.iso_week_date();
    let id = format!("weekly-{:04}-W{:02}", iso.year(), iso.week());
    let period_start = format!("{start}T00:00:00Z");
    let period_end = format!("{end}T23:59:59Z");

    let articles = load_period_articles(conn, &period_start, &period_end)?;
    let topic_map = load_article_topics(conn, &articles)?;
    let unhealthy = load_unhealthy_sources(conn)?;

    let mut by_topic: BTreeMap<(String, String), Vec<&DigestArticle>> = BTreeMap::new();
    let mut by_tool: BTreeMap<(String, String), Vec<&DigestArticle>> = BTreeMap::new();
    let mut releases: Vec<&DigestArticle> = Vec::new();
    let mut tracked_ids: BTreeSet<String> = BTreeSet::new();

    for art in &articles {
        tracked_ids.insert(art.id.clone());
        if art.content_kind == "release" {
            releases.push(art);
        }
        if let Some(topics) = topic_map.get(&art.id) {
            for (tid, label, kind) in topics {
                by_topic
                    .entry((label.clone(), tid.clone()))
                    .or_default()
                    .push(art);
                if kind == "tool" {
                    by_tool
                        .entry((label.clone(), tid.clone()))
                        .or_default()
                        .push(art);
                }
            }
        }
    }

    let mut md = String::new();
    md.push_str(&format!(
        "Période : **{start}** → **{end}** ({} article(s) suivis).\n\n",
        articles.len()
    ));

    md.push_str("## Top par thème\n\n");
    if by_topic.is_empty() {
        md.push_str("_Aucun article thématisé sur cette période._\n\n");
    } else {
        for ((label, _tid), list) in &by_topic {
            md.push_str(&format!("### {}\n\n", escape_md(label)));
            for art in list.iter().take(5) {
                md.push_str(&format_article_line(art));
            }
            md.push('\n');
        }
    }

    md.push_str("## Nouveautés des outils\n\n");
    if by_tool.is_empty() {
        md.push_str("_Aucune nouveauté outil détectée sur cette période._\n\n");
    } else {
        for ((label, _tid), list) in &by_tool {
            md.push_str(&format!("### {}\n\n", escape_md(label)));
            for art in list.iter().take(5) {
                md.push_str(&format_article_line(art));
            }
            md.push('\n');
        }
    }

    md.push_str("## Releases majeures\n\n");
    if releases.is_empty() {
        md.push_str("_Aucune release majeure ou mineure sur cette période._\n\n");
    } else {
        for art in &releases {
            md.push_str(&format_article_line(art));
        }
        md.push('\n');
    }

    md.push_str("## État des sources en anomalie\n\n");
    if unhealthy.is_empty() {
        md.push_str("_Toutes les sources actives sont opérationnelles._\n");
    } else {
        for (sid, name, status, err) in &unhealthy {
            let detail = escape_md(err.as_deref().unwrap_or("aucun détail"));
            md.push_str(&format!(
                "- **{}** (`{}`) — `{}` : {detail}\n",
                escape_md(name),
                escape_md(sid),
                escape_md(status),
            ));
        }
    }

    let article_ids: Vec<String> = tracked_ids.into_iter().collect();
    let article_ids_json = serde_json::to_string(&article_ids).unwrap_or_else(|_| "[]".into());

    conn.execute(
        "INSERT INTO digests (id, kind, period_start, period_end, generated_at, generator,
                              llm_analysis_id, body_md, article_ids)
         VALUES (?1, 'weekly', ?2, ?3, ?4, 'deterministic', NULL, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET
           period_start = excluded.period_start,
           period_end = excluded.period_end,
           generated_at = excluded.generated_at,
           generator = excluded.generator,
           llm_analysis_id = excluded.llm_analysis_id,
           body_md = excluded.body_md,
           article_ids = excluded.article_ids",
        params![
            id,
            period_start,
            period_end,
            now_rfc3339,
            md,
            article_ids_json
        ],
    )?;

    Ok(GeneratedDigest {
        id,
        period_start,
        period_end,
        article_count: article_ids.len(),
        body_md: md,
        article_ids,
    })
}

fn format_article_line(art: &DigestArticle) -> String {
    let tag = if art.trust_level == "community" {
        " [signal communautaire]"
    } else {
        ""
    };
    let date_short: String = art.published_or_seen.chars().take(10).collect();
    format!(
        "- [{}](<{}>) — {} (score {}/100, {}){tag}\n",
        escape_md(&art.title),
        sanitize_md_url(&art.url),
        escape_md(&art.source_name),
        art.score,
        escape_md(&date_short)
    )
}

/// Compacte les espaces et échappe HTML et syntaxe Markdown pour tout texte issu d'une source externe.
fn escape_md(raw: &str) -> String {
    let clean = collapse_whitespace(raw);
    let mut out = String::with_capacity(clean.len());
    for ch in clean.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\\' | '[' | ']' | '`' | '*' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_md_url(url: &str) -> String {
    url.trim()
        .replace(' ', "%20")
        .replace('<', "%3C")
        .replace('>', "%3E")
}

fn load_period_articles(
    conn: &Connection,
    start: &str,
    end: &str,
) -> Result<Vec<DigestArticle>, DigestError> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.title, a.canonical_url, a.content_kind, a.score,
                s.name, s.trust_level, COALESCE(a.published_at, a.first_seen_at) AS eff_date
         FROM articles a
         JOIN sources s ON s.id = a.primary_source_id
         WHERE COALESCE(a.published_at, a.first_seen_at) >= ?1
           AND COALESCE(a.published_at, a.first_seen_at) <= ?2
         ORDER BY a.score DESC, eff_date DESC, a.id ASC",
    )?;
    let rows = stmt.query_map(params![start, end], |r| {
        Ok(DigestArticle {
            id: r.get(0)?,
            title: r.get(1)?,
            url: r.get(2)?,
            content_kind: r.get(3)?,
            score: r.get(4)?,
            source_name: r.get(5)?,
            trust_level: r.get(6)?,
            published_or_seen: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[allow(clippy::type_complexity)]
fn load_article_topics(
    conn: &Connection,
    articles: &[DigestArticle],
) -> Result<BTreeMap<String, Vec<(String, String, String)>>, DigestError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT t.id, t.label_fr, t.kind
         FROM article_topics at
         JOIN topics t ON t.id = at.topic_id
         WHERE at.article_id = ?1
         ORDER BY t.id ASC",
    )?;
    let mut map = BTreeMap::new();
    for art in articles {
        let topics: Vec<(String, String, String)> = stmt
            .query_map([&art.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        map.insert(art.id.clone(), topics);
    }
    Ok(map)
}

#[allow(clippy::type_complexity)]
fn load_unhealthy_sources(
    conn: &Connection,
) -> Result<Vec<(String, String, String, Option<String>)>, DigestError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, st.status, st.last_error
         FROM sources s
         JOIN source_state st ON st.source_id = s.id
         WHERE s.retired_at IS NULL AND s.enabled = 1 AND st.status != 'ok'
         ORDER BY s.id ASC",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
