//! Écriture des articles : provenance (sightings) et versions.
//!
//! Recherche d'un article existant, dans l'ordre : identifiant externe de la même source,
//! puis URL canonique. Une même URL vue depuis une autre source ajoute un *sighting*
//! (confirmation multi-sources), jamais un nouvel article. Si l'identifiant externe
//! correspond mais que l'URL a changé : l'article suit la nouvelle URL, sauf si elle
//! appartient déjà à un autre article (identifiant réutilisé), qui l'emporte alors.

use rusqlite::{Connection, OptionalExtension, params};

use super::StoreError;
use crate::pipeline::normalize::{NormalizedItem, article_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    New,
    /// Contenu modifié : nouvelle version.
    Updated,
    Unchanged,
    /// Article déjà connu via une autre source : provenance ajoutée.
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub article_id: String,
    pub outcome: WriteOutcome,
}

pub fn upsert_item(
    conn: &Connection,
    source_id: &str,
    item: &NormalizedItem,
    now: &str,
) -> Result<Written, StoreError> {
    let existing = find_existing(conn, source_id, item)?;
    let Some((mut id, by_external_id)) = existing else {
        let id = unique_article_id(conn, &item.canonical_url)?;
        conn.execute(
            "INSERT INTO articles (id, canonical_url, title, content_kind, published_at, source_updated_at,
                                   first_seen_at, last_seen_at, primary_source_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
            params![
                id,
                item.canonical_url,
                item.title,
                item.kind.as_str(),
                item.published_at,
                item.updated_at,
                now,
                source_id
            ],
        )?;
        insert_sighting(conn, &id, source_id, item, now)?;
        insert_version(conn, &id, 1, item, now)?;
        return Ok(Written {
            article_id: id,
            outcome: WriteOutcome::New,
        });
    };

    if by_external_id {
        let current_url: String = conn.query_row(
            "SELECT canonical_url FROM articles WHERE id = ?1",
            [&id],
            |r| r.get(0),
        )?;
        if current_url != item.canonical_url {
            let owner: Option<String> = conn
                .query_row(
                    "SELECT id FROM articles WHERE canonical_url = ?1",
                    [&item.canonical_url],
                    |r| r.get(0),
                )
                .optional()?;
            match owner {
                // Identifiant réutilisé pour un autre article déjà connu : l'URL l'emporte.
                Some(other) => id = other,
                // URL déplacée (ou identifiant réutilisé pour une URL nouvelle, indiscernable) :
                // l'article garde son id. Seule sa source principale déplace l'URL canonique,
                // sinon deux sources en désaccord la feraient osciller à chaque collecte.
                None => {
                    conn.execute(
                        "UPDATE articles SET canonical_url = ?2 WHERE id = ?1 AND primary_source_id = ?3",
                        params![id, item.canonical_url, source_id],
                    )?;
                    conn.execute(
                        "UPDATE article_sightings SET item_url = ?3 WHERE article_id = ?1 AND source_id = ?2",
                        params![id, source_id, item.item_url],
                    )?;
                }
            }
        }
    }

    let new_source = conn
        .query_row(
            "SELECT 1 FROM article_sightings WHERE article_id = ?1 AND source_id = ?2",
            params![id, source_id],
            |_| Ok(()),
        )
        .optional()?
        .is_none();
    if new_source {
        insert_sighting(conn, &id, source_id, item, now)?;
    } else {
        conn.execute(
            "UPDATE article_sightings SET last_seen_at = ?3,
               external_id = COALESCE(external_id, (SELECT ?4 WHERE NOT EXISTS (
                 SELECT 1 FROM article_sightings WHERE source_id = ?2 AND external_id = ?4)))
             WHERE article_id = ?1 AND source_id = ?2",
            params![id, source_id, now, item.external_id],
        )?;
    }
    conn.execute(
        "UPDATE articles SET last_seen_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;

    if new_source {
        return Ok(Written {
            article_id: id,
            outcome: WriteOutcome::Duplicate,
        });
    }
    let known_version = conn
        .query_row(
            "SELECT 1 FROM article_versions WHERE article_id = ?1 AND content_hash = ?2",
            params![id, item.content_hash],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if known_version {
        return Ok(Written {
            article_id: id,
            outcome: WriteOutcome::Unchanged,
        });
    }
    let next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version_no), 0) + 1 FROM article_versions WHERE article_id = ?1",
        [&id],
        |r| r.get(0),
    )?;
    insert_version(conn, &id, next, item, now)?;
    conn.execute(
        "UPDATE articles SET title = ?2, source_updated_at = COALESCE(?3, source_updated_at),
           published_at = COALESCE(published_at, ?4) WHERE id = ?1",
        params![id, item.title, item.updated_at, item.published_at],
    )?;
    Ok(Written {
        article_id: id,
        outcome: WriteOutcome::Updated,
    })
}

/// `(id, trouvé par identifiant externe)`.
fn find_existing(
    conn: &Connection,
    source_id: &str,
    item: &NormalizedItem,
) -> Result<Option<(String, bool)>, StoreError> {
    if let Some(external_id) = &item.external_id {
        let found: Option<String> = conn
            .query_row(
                "SELECT article_id FROM article_sightings WHERE source_id = ?1 AND external_id = ?2",
                params![source_id, external_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = found {
            return Ok(Some((id, true)));
        }
    }
    Ok(conn
        .query_row(
            "SELECT id FROM articles WHERE canonical_url = ?1",
            [&item.canonical_url],
            |r| r.get(0),
        )
        .optional()?
        .map(|id| (id, false)))
}

/// L'id dérive de l'URL de première découverte ; si un article déplacé l'occupe déjà,
/// un suffixe le rend unique.
fn unique_article_id(conn: &Connection, canonical_url: &str) -> Result<String, StoreError> {
    let base = article_id(canonical_url);
    let mut id = base.clone();
    let mut suffix = 2;
    while conn
        .query_row("SELECT 1 FROM articles WHERE id = ?1", [&id], |_| Ok(()))
        .optional()?
        .is_some()
    {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    Ok(id)
}

fn insert_sighting(
    conn: &Connection,
    id: &str,
    source_id: &str,
    item: &NormalizedItem,
    now: &str,
) -> Result<(), StoreError> {
    // Identifiant externe déjà porté par un autre article de la source (identifiant réutilisé
    // pour une URL déjà connue) : il n'est pas dupliqué, l'URL fait foi pour cet article.
    let external_free = match &item.external_id {
        Some(ext) => conn
            .query_row(
                "SELECT 1 FROM article_sightings WHERE source_id = ?1 AND external_id = ?2",
                params![source_id, ext],
                |_| Ok(()),
            )
            .optional()?
            .is_none(),
        None => true,
    };
    conn.execute(
        "INSERT INTO article_sightings (article_id, source_id, external_id, item_url, first_seen_at, last_seen_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![
            id,
            source_id,
            item.external_id.as_ref().filter(|_| external_free),
            item.item_url,
            now
        ],
    )?;
    Ok(())
}

fn insert_version(
    conn: &Connection,
    id: &str,
    version: i64,
    item: &NormalizedItem,
    now: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO article_versions (article_id, version_no, fetched_at, title, excerpt, content_hash, content_length)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            version,
            now,
            item.title,
            Some(item.excerpt.as_str()).filter(|e| !e.is_empty()),
            item.content_hash,
            item.content_length as i64
        ],
    )?;
    Ok(())
}
