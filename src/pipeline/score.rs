//! Score de pertinence v1, sur 100, décomposé et stocké (`articles.score_details`).
//!
//! | Facteur | Points |
//! |---|---|
//! | Confiance de la source principale | primary 30, secondary 20, community 8 |
//! | Priorité de la source (1 à 3) | 15, 10, 5 |
//! | Thèmes cœur attribués | 10 par thème, plafonné à 30 |
//! | Nature du contenu | post 15, release 12, changelog 10, project 10, doc 8, discussion 5, correctif 3 |
//! | Confirmation par d'autres sources | 5 par source supplémentaire, plafonné à 10 |
//!
//! Popularité et réactions sont exclues. La récence sert au tri, pas au score.
//! Toute modification des poids incrémente [`SCORING_VERSION`] ; `observatory rescore`
//! recalcule l'ensemble.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::store::StoreError;

pub const SCORING_VERSION: i64 = 1;
pub const SCORING_VERSION_V2: i64 = 2;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ScoreDetails {
    pub trust: i64,
    pub priority: i64,
    pub topics: i64,
    pub kind: i64,
    pub confirmation: i64,
    /// Facteur LLM étiqueté (score v2, désactivable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub llm_nature: Option<i64>,
}

impl ScoreDetails {
    pub fn total(&self) -> i64 {
        (self.trust
            + self.priority
            + self.topics
            + self.kind
            + self.confirmation
            + self.llm_nature.unwrap_or(0))
        .clamp(0, 100)
    }
}

pub struct ScoreInputs<'a> {
    pub trust_level: &'a str,
    pub priority: i64,
    pub core_topics: i64,
    pub content_kind: &'a str,
    pub sources: i64,
}

pub fn compute(inputs: &ScoreInputs<'_>) -> ScoreDetails {
    ScoreDetails {
        trust: match inputs.trust_level {
            "primary" => 30,
            "secondary" => 20,
            _ => 8,
        },
        priority: match inputs.priority {
            1 => 15,
            2 => 10,
            _ => 5,
        },
        topics: (inputs.core_topics * 10).clamp(0, 30),
        kind: match inputs.content_kind {
            "post" => 15,
            "release" => 12,
            "changelog_entry" | "project" => 10,
            "doc" => 8,
            "discussion" => 5,
            _ => 3,
        },
        confirmation: ((inputs.sources - 1) * 5).clamp(0, 10),
        llm_nature: None,
    }
}

/// Bonus étiqueté du score v2 selon la nature LLM détectée (`experimentation` / `experience_report` / `announcement` / `opinion`).
pub fn llm_nature_bonus(content_nature: &str) -> i64 {
    match content_nature {
        "experimentation" | "experience_report" => 8,
        "announcement" => 5,
        "opinion" => 2,
        _ => 0,
    }
}

/// Recalcule et enregistre le score v1 d'un article à partir de la base.
pub fn rescore_article(conn: &Connection, article_id: &str) -> Result<ScoreDetails, StoreError> {
    rescore_article_with_options(conn, article_id, false)
}

/// Recalcule et enregistre le score d'un article (v1, ou v2 avec facteur LLM étiqueté si `enable_llm_v2`).
pub fn rescore_article_with_options(
    conn: &Connection,
    article_id: &str,
    enable_llm_v2: bool,
) -> Result<ScoreDetails, StoreError> {
    let (trust_level, priority, content_kind): (String, i64, String) = conn.query_row(
        "SELECT s.trust_level, s.priority, a.content_kind
         FROM articles a JOIN sources s ON s.id = a.primary_source_id WHERE a.id = ?1",
        [article_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let core_topics: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT at.topic_id) FROM article_topics at JOIN topics t ON t.id = at.topic_id
         WHERE at.article_id = ?1 AND t.core = 1 AND t.retired_at IS NULL",
        [article_id],
        |r| r.get(0),
    )?;
    let sources: i64 = conn.query_row(
        "SELECT COUNT(*) FROM article_sightings WHERE article_id = ?1",
        [article_id],
        |r| r.get(0),
    )?;
    let mut details = compute(&ScoreInputs {
        trust_level: &trust_level,
        priority,
        core_topics,
        content_kind: &content_kind,
        sources,
    });
    let version = if enable_llm_v2 {
        let llm_output: Option<String> = conn
            .query_row(
                "SELECT output FROM llm_analyses
                 WHERE target_type = 'article' AND target_id = ?1 AND task = 'qualify'
                 ORDER BY created_at DESC, id ASC LIMIT 1",
                [article_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = llm_output
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(nature) = val["content_nature"].as_str()
        {
            details.llm_nature = Some(llm_nature_bonus(nature));
        }
        SCORING_VERSION_V2
    } else {
        SCORING_VERSION
    };
    let json = serde_json::to_string(&details).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "UPDATE articles SET score = ?2, score_details = ?3, scoring_version = ?4 WHERE id = ?1",
        params![article_id, details.total(), json, version],
    )?;
    Ok(details)
}

/// Recalcule tous les scores v1 (après un changement de pondération ou de taxonomie).
pub fn rescore_all(conn: &Connection) -> Result<usize, StoreError> {
    rescore_all_with_options(conn, false)
}

/// Recalcule tous les scores (v1 ou v2 selon `enable_llm_v2`).
pub fn rescore_all_with_options(
    conn: &Connection,
    enable_llm_v2: bool,
) -> Result<usize, StoreError> {
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM articles ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &ids {
        rescore_article_with_options(conn, id, enable_llm_v2)?;
    }
    Ok(ids.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_is_bounded_and_explained() {
        let best = compute(&ScoreInputs {
            trust_level: "primary",
            priority: 1,
            core_topics: 9,
            content_kind: "post",
            sources: 9,
        });
        assert_eq!(best.total(), 100);
        let patch = compute(&ScoreInputs {
            trust_level: "primary",
            priority: 2,
            core_topics: 0,
            content_kind: "release_patch",
            sources: 1,
        });
        assert_eq!(
            patch,
            ScoreDetails {
                trust: 30,
                priority: 10,
                topics: 0,
                kind: 3,
                confirmation: 0,
                llm_nature: None,
            }
        );
        let community = compute(&ScoreInputs {
            trust_level: "community",
            priority: 3,
            core_topics: 1,
            content_kind: "discussion",
            sources: 2,
        });
        assert_eq!(community.total(), 8 + 5 + 10 + 5 + 5);
    }
}
