//! Génération du contenu Zola (`site/content/`) à partir de SQLite.
//!
//! Chaque article est écrit dans `articles/YYYY/MM/<id>.md` avec un front matter TOML
//! sérialisé par `toml` (échappement garanti). Aucun texte intégral n'est jamais publié :
//! l'extrait est systématiquement borné à [`EXCERPT_MAX_CHARS`] caractères (ADR-0007).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use crate::pipeline::normalize::{EXCERPT_MAX_CHARS, excerpt};

#[derive(Debug, thiserror::Error)]
pub enum SiteError {
    #[error("lecture SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("écriture de {path} impossible")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("sérialisation TOML : {0}")]
    Toml(#[from] toml::ser::Error),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildReport {
    pub articles: usize,
    pub sources: usize,
    pub files_written: usize,
}

#[derive(Debug, Serialize)]
struct ArticleFrontMatter {
    title: String,
    date: String,
    slug: String,
    taxonomies: ArticleTaxonomies,
    extra: ArticleExtra,
}

#[derive(Debug, Serialize)]
struct ArticleTaxonomies {
    topics: Vec<String>,
    tools: Vec<String>,
    sources: Vec<String>,
    trust: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ArticleExtra {
    article_id: String,
    original_url: String,
    primary_source_id: String,
    primary_source_name: String,
    trust_level: String,
    is_community: bool,
    content_kind: String,
    published_at: Option<String>,
    first_seen_at: String,
    last_seen_at: String,
    month: String,
    score: i64,
    score_details: String,
    excerpt: String,
    possible_duplicate_of: Option<String>,
    topic_labels: Vec<TopicBadge>,
    sightings: Vec<SightingMeta>,
}

#[derive(Debug, Serialize)]
struct TopicBadge {
    id: String,
    label_fr: String,
    kind: String,
}

#[derive(Debug, Serialize)]
struct SightingMeta {
    source_id: String,
    source_name: String,
    item_url: String,
    first_seen_at: String,
}

#[derive(Debug, Serialize)]
struct SectionFrontMatter<E: Serialize> {
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort_by: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paginate_by: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page_template: Option<&'static str>,
    extra: E,
}

#[derive(Debug, Serialize)]
struct HomeExtra {
    article_count: usize,
    source_count: usize,
    last_run_at: Option<String>,
    last_run_status: Option<String>,
}

#[derive(Debug, Serialize)]
struct EmptyExtra {}

#[derive(Debug, Serialize)]
struct SourcesExtra {
    last_run_at: Option<String>,
    last_run_status: Option<String>,
    sources: Vec<SourceStatusMeta>,
}

#[derive(Debug, Serialize)]
struct SourceStatusMeta {
    id: String,
    name: String,
    url: String,
    strategy: String,
    trust_level: String,
    category: String,
    priority: i64,
    enabled: bool,
    update_frequency: String,
    limits: String,
    status: String,
    last_success_at: Option<String>,
    last_attempt_at: Option<String>,
    consecutive_failures: i64,
    last_error: Option<String>,
    article_count: i64,
}

/// Génère tout le contenu Zola dans `output_dir` (ex. `site/content`).
pub fn build(conn: &Connection, output_dir: &Path) -> Result<BuildReport, SiteError> {
    let articles_dir = output_dir.join("articles");
    if articles_dir.exists() {
        fs::remove_dir_all(&articles_dir).map_err(|source| SiteError::Io {
            path: articles_dir.clone(),
            source,
        })?;
    }
    fs::create_dir_all(&articles_dir).map_err(|source| SiteError::Io {
        path: articles_dir.clone(),
        source,
    })?;

    let mut report = BuildReport::default();

    let articles = load_articles(conn)?;
    let mut transparent_dirs = BTreeSet::new();
    for article in &articles {
        let (year, month) = year_month(&article.date);
        let year_dir = articles_dir.join(year);
        let dir = year_dir.join(month);
        fs::create_dir_all(&dir).map_err(|source| SiteError::Io {
            path: dir.clone(),
            source,
        })?;
        for subdir in [&year_dir, &dir] {
            if transparent_dirs.insert(subdir.clone()) {
                write_file(
                    &subdir.join("_index.md"),
                    "+++\ntransparent = true\nrender = false\n+++\n",
                )?;
                report.files_written += 1;
            }
        }
        let file = dir.join(format!("{}.md", article.slug));
        let content = render_article_markdown(article)?;
        write_file(&file, &content)?;
        report.articles += 1;
        report.files_written += 1;
    }

    let (last_run_at, last_run_status) = last_run(conn)?;
    let sources = load_sources(conn)?;
    report.sources = sources.len();

    // Racine
    let home = SectionFrontMatter {
        title: "Agentic Engineering Observatory".into(),
        sort_by: None,
        paginate_by: None,
        template: Some("index.html"),
        page_template: None,
        extra: HomeExtra {
            article_count: report.articles,
            source_count: sources.iter().filter(|s| s.enabled).count(),
            last_run_at: last_run_at.clone(),
            last_run_status: last_run_status.clone(),
        },
    };
    write_file(&output_dir.join("_index.md"), &render_front_matter(&home)?)?;
    report.files_written += 1;

    // Section articles
    let articles_index = SectionFrontMatter {
        title: "Flux de veille".into(),
        sort_by: Some("date"),
        paginate_by: Some(30),
        template: Some("articles.html"),
        page_template: Some("article.html"),
        extra: EmptyExtra {},
    };
    write_file(
        &articles_dir.join("_index.md"),
        &render_front_matter(&articles_index)?,
    )?;
    report.files_written += 1;

    // Page « État des sources » (distincte de la taxonomie `/sources/`)
    let sources_dir = output_dir.join("etat-sources");
    fs::create_dir_all(&sources_dir).map_err(|source| SiteError::Io {
        path: sources_dir.clone(),
        source,
    })?;
    let sources_index = SectionFrontMatter {
        title: "État des sources".into(),
        sort_by: None,
        paginate_by: None,
        template: Some("sources.html"),
        page_template: None,
        extra: SourcesExtra {
            last_run_at,
            last_run_status,
            sources,
        },
    };
    write_file(
        &sources_dir.join("_index.md"),
        &render_front_matter(&sources_index)?,
    )?;
    report.files_written += 1;

    // Page recherche Pagefind
    let search_dir = output_dir.join("recherche");
    fs::create_dir_all(&search_dir).map_err(|source| SiteError::Io {
        path: search_dir.clone(),
        source,
    })?;
    let search_index = SectionFrontMatter {
        title: "Recherche".into(),
        sort_by: None,
        paginate_by: None,
        template: Some("search.html"),
        page_template: None,
        extra: EmptyExtra {},
    };
    write_file(
        &search_dir.join("_index.md"),
        &render_front_matter(&search_index)?,
    )?;
    report.files_written += 1;

    Ok(report)
}

fn render_article_markdown(fm: &ArticleFrontMatter) -> Result<String, SiteError> {
    render_front_matter(fm)
}

fn render_front_matter<T: Serialize>(fm: &T) -> Result<String, SiteError> {
    // `to_string` échappe les retours à la ligne sur une seule ligne, empêchant toute
    // coupure du délimiteur Zola `+++` par une chaîne issue d'une source externe.
    let toml = toml::to_string(fm)?;
    Ok(format!("+++\n{toml}+++\n"))
}

fn write_file(path: &Path, content: &str) -> Result<(), SiteError> {
    fs::write(path, content).map_err(|source| SiteError::Io {
        path: path.to_owned(),
        source,
    })
}

fn year_month(rfc3339: &str) -> (&str, &str) {
    let b = rfc3339.as_bytes();
    if b.len() >= 7
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
    {
        (&rfc3339[0..4], &rfc3339[5..7])
    } else {
        ("0000", "00")
    }
}

fn month_key(rfc3339: &str) -> String {
    let (y, m) = year_month(rfc3339);
    format!("{y}-{m}")
}

fn load_articles(conn: &Connection) -> Result<Vec<ArticleFrontMatter>, SiteError> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.canonical_url, a.title, a.content_kind, a.published_at,
                a.first_seen_at, a.last_seen_at, a.primary_source_id, s.name, s.trust_level,
                a.score, a.score_details, a.possible_duplicate_of,
                (SELECT v.excerpt FROM article_versions v
                 WHERE v.article_id = a.id
                 ORDER BY v.version_no DESC LIMIT 1) AS latest_excerpt
         FROM articles a
         JOIN sources s ON s.id = a.primary_source_id
         ORDER BY COALESCE(a.published_at, a.first_seen_at) DESC, a.id ASC",
    )?;

    let mut topic_stmt = conn.prepare(
        "SELECT DISTINCT t.id, t.label_fr, t.kind
         FROM article_topics at
         JOIN topics t ON t.id = at.topic_id
         WHERE at.article_id = ?1
         ORDER BY t.id ASC",
    )?;

    let mut sighting_stmt = conn.prepare(
        "SELECT si.source_id, s.name, si.item_url, si.first_seen_at
         FROM article_sightings si
         JOIN sources s ON s.id = si.source_id
         WHERE si.article_id = ?1
         ORDER BY si.first_seen_at ASC, si.source_id ASC",
    )?;

    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, String>(9)?,
            row.get::<_, i64>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, Option<String>>(12)?,
            row.get::<_, Option<String>>(13)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            canonical_url,
            title,
            content_kind,
            published_at,
            first_seen_at,
            last_seen_at,
            primary_source_id,
            primary_source_name,
            trust_level,
            score,
            score_details,
            possible_duplicate_of,
            raw_excerpt,
        ) = row?;

        let topic_badges: Vec<TopicBadge> = topic_stmt
            .query_map([&id], |r| {
                Ok(TopicBadge {
                    id: r.get(0)?,
                    label_fr: r.get(1)?,
                    kind: r.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let topics: Vec<String> = topic_badges.iter().map(|t| t.id.clone()).collect();
        let tools: Vec<String> = topic_badges
            .iter()
            .filter(|t| t.kind == "tool")
            .map(|t| t.id.clone())
            .collect();

        let sightings: Vec<SightingMeta> = sighting_stmt
            .query_map([&id], |r| {
                Ok(SightingMeta {
                    source_id: r.get(0)?,
                    source_name: r.get(1)?,
                    item_url: r.get(2)?,
                    first_seen_at: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let mut source_ids: BTreeSet<String> =
            sightings.iter().map(|s| s.source_id.clone()).collect();
        source_ids.insert(primary_source_id.clone());

        let date = published_at
            .clone()
            .unwrap_or_else(|| first_seen_at.clone());
        let month = month_key(&date);
        // Garde-fou ADR-0007 : aucun texte intégral ne peut sortir dans les pages générées.
        let bounded_excerpt = excerpt(
            raw_excerpt.as_deref().unwrap_or_default(),
            EXCERPT_MAX_CHARS,
        );
        let is_community = trust_level == "community";

        out.push(ArticleFrontMatter {
            title,
            date,
            slug: id.clone(),
            taxonomies: ArticleTaxonomies {
                topics,
                tools,
                sources: source_ids.into_iter().collect(),
                trust: vec![trust_level.clone()],
            },
            extra: ArticleExtra {
                article_id: id,
                original_url: canonical_url,
                primary_source_id,
                primary_source_name,
                trust_level,
                is_community,
                content_kind,
                published_at,
                first_seen_at,
                last_seen_at,
                month,
                score,
                score_details,
                excerpt: bounded_excerpt,
                possible_duplicate_of,
                topic_labels: topic_badges,
                sightings,
            },
        });
    }
    Ok(out)
}

fn load_sources(conn: &Connection) -> Result<Vec<SourceStatusMeta>, SiteError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.name, s.url, s.strategy, s.trust_level, s.category, s.priority,
                s.enabled, s.update_frequency, COALESCE(s.limits, ''),
                COALESCE(st.status, 'ok'), st.last_success_at, st.last_attempt_at,
                COALESCE(st.consecutive_failures, 0), st.last_error,
                (SELECT COUNT(*) FROM article_sightings si WHERE si.source_id = s.id)
         FROM sources s
         LEFT JOIN source_state st ON st.source_id = s.id
         WHERE s.retired_at IS NULL
         ORDER BY s.priority ASC, s.id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SourceStatusMeta {
            id: r.get(0)?,
            name: r.get(1)?,
            url: r.get(2)?,
            strategy: r.get(3)?,
            trust_level: r.get(4)?,
            category: r.get(5)?,
            priority: r.get(6)?,
            enabled: r.get::<_, i64>(7)? != 0,
            update_frequency: r.get(8)?,
            limits: crate::pipeline::normalize::collapse_whitespace(&r.get::<_, String>(9)?),
            status: r.get(10)?,
            last_success_at: r.get(11)?,
            last_attempt_at: r.get(12)?,
            consecutive_failures: r.get(13)?,
            last_error: r
                .get::<_, Option<String>>(14)?
                .map(|e| crate::pipeline::normalize::collapse_whitespace(&e)),
            article_count: r.get(15)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn last_run(conn: &Connection) -> Result<(Option<String>, Option<String>), SiteError> {
    let row = conn
        .query_row(
            "SELECT started_at, status FROM collection_runs ORDER BY started_at DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((at, st)) => (Some(at), Some(st)),
        None => (None, None),
    })
}
