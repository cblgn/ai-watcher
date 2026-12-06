//! Génération du contenu Zola (`site/content/`) à partir de SQLite.
//!
//! Chaque article est écrit dans `articles/YYYY/MM/<id>.md` avec un front matter TOML
//! sérialisé par `toml` (échappement garanti). Aucun texte intégral n'est jamais publié :
//! l'extrait est systématiquement borné à [`EXCERPT_MAX_CHARS`] caractères (ADR-0007).

pub mod charts;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    llm_qualification: Option<LlmQualificationMeta>,
}

#[derive(Debug, Serialize)]
struct LlmQualificationMeta {
    model: String,
    provider: String,
    created_at: String,
    summary_fr: String,
    content_nature: String,
    key_claims: Vec<String>,
    suggested_topics: Vec<String>,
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
    release_count: usize,
    project_count: usize,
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

/// Indique si une nature de contenu relève des releases / changelogs d'outils.
fn is_release_kind(content_kind: &str) -> bool {
    matches!(
        content_kind,
        "release" | "release_patch" | "changelog_entry"
    )
}

/// Indique si une nature de contenu relève d'un projet / dépôt GitHub.
fn is_project_kind(content_kind: &str) -> bool {
    content_kind == "project"
}

/// Génère tout le contenu Zola dans `output_dir` (ex. `site/content`), en incluant
/// les contenus éditoriaux éventuels depuis `editorial/`.
pub fn build(conn: &Connection, output_dir: &Path) -> Result<BuildReport, SiteError> {
    build_with_editorial(conn, output_dir, Path::new("editorial"))
}

/// Génère le contenu Zola dans `output_dir` avec un répertoire éditorial explicite.
pub fn build_with_editorial(
    conn: &Connection,
    output_dir: &Path,
    editorial_dir: &Path,
) -> Result<BuildReport, SiteError> {
    let articles_dir = output_dir.join("articles");
    let releases_dir = output_dir.join("releases");
    let projects_dir = output_dir.join("projets");
    for dir in [&articles_dir, &releases_dir, &projects_dir] {
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|source| SiteError::Io {
                path: dir.clone(),
                source,
            })?;
        }
        fs::create_dir_all(dir).map_err(|source| SiteError::Io {
            path: dir.clone(),
            source,
        })?;
    }

    let mut report = BuildReport::default();

    let articles = load_articles(conn)?;
    let mut transparent_dirs = BTreeSet::new();
    let mut post_count = 0usize;
    let mut release_count = 0usize;
    let mut project_count = 0usize;
    for article in &articles {
        let base_section = if is_release_kind(&article.extra.content_kind) {
            release_count += 1;
            &releases_dir
        } else if is_project_kind(&article.extra.content_kind) {
            project_count += 1;
            &projects_dir
        } else {
            post_count += 1;
            &articles_dir
        };
        let (year, month) = year_month(&article.date);
        let year_dir = base_section.join(year);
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
            article_count: post_count,
            release_count,
            project_count,
            source_count: sources.iter().filter(|s| s.enabled).count(),
            last_run_at: last_run_at.clone(),
            last_run_status: last_run_status.clone(),
        },
    };
    write_file(&output_dir.join("_index.md"), &render_front_matter(&home)?)?;
    report.files_written += 1;

    // Section articles (blogs, news, discussions)
    let articles_index = SectionFrontMatter {
        title: "Articles et veille".into(),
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

    // Section releases & changelogs d'outils (séparée du flux articles)
    let releases_index = SectionFrontMatter {
        title: "Releases et changelogs d'outils".into(),
        sort_by: Some("date"),
        paginate_by: Some(30),
        template: Some("releases.html"),
        page_template: Some("article.html"),
        extra: EmptyExtra {},
    };
    write_file(
        &releases_dir.join("_index.md"),
        &render_front_matter(&releases_index)?,
    )?;
    report.files_written += 1;

    // Section projets GitHub actifs / en vogue (séparée du flux articles)
    let projects_index = SectionFrontMatter {
        title: "Projets GitHub actifs".into(),
        sort_by: Some("date"),
        paginate_by: Some(30),
        template: Some("projects.html"),
        page_template: Some("article.html"),
        extra: EmptyExtra {},
    };
    write_file(
        &projects_dir.join("_index.md"),
        &render_front_matter(&projects_index)?,
    )?;
    report.files_written += 1;

    // Vue statique des articles triés par score décroissant (`/top/`, utilisée aussi par l'accueil)
    report.files_written += build_top_by_score(&articles, output_dir)?;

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

    // Briefings hebdomadaires
    report.files_written += build_briefings(conn, output_dir)?;

    // Observations éditoriales (Tendances)
    report.files_written += build_observations(conn, output_dir)?;

    // Graphiques SVG historiques (volume par mois et par thème, sans JS)
    report.files_written += build_trends(conn, output_dir)?;

    // Comparatifs outils et dossiers thématiques (`editorial/comparisons`, `editorial/dossiers`)
    report.files_written += build_editorial_section(
        &editorial_dir.join("comparisons"),
        &output_dir.join("comparatifs"),
        "Comparatifs outils",
    )?;
    report.files_written += build_editorial_section(
        &editorial_dir.join("dossiers"),
        &output_dir.join("dossiers"),
        "Dossiers thématiques",
    )?;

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

        let llm_qualification = load_llm_qualification(conn, &id)?;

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
                llm_qualification,
            },
        });
    }
    Ok(out)
}

fn load_llm_qualification(
    conn: &Connection,
    article_id: &str,
) -> Result<Option<LlmQualificationMeta>, SiteError> {
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT model, provider, created_at, output
             FROM llm_analyses
             WHERE target_type = 'article' AND target_id = ?1 AND task = 'qualify'
             ORDER BY created_at DESC, id ASC LIMIT 1",
            [article_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((model, provider, created_at, output)) = row else {
        return Ok(None);
    };
    let Ok(parsed) = serde_json::from_str::<crate::llm::QualifyOutput>(&output) else {
        return Ok(None);
    };
    Ok(Some(LlmQualificationMeta {
        model: crate::pipeline::normalize::collapse_whitespace(&model),
        provider: crate::pipeline::normalize::collapse_whitespace(&provider),
        created_at,
        summary_fr: excerpt(
            &crate::pipeline::normalize::collapse_whitespace(&parsed.summary_fr),
            EXCERPT_MAX_CHARS,
        ),
        content_nature: crate::pipeline::normalize::collapse_whitespace(&parsed.content_nature),
        key_claims: parsed
            .key_claims
            .iter()
            .map(|c| crate::pipeline::normalize::collapse_whitespace(c))
            .collect(),
        suggested_topics: parsed
            .suggested_topics
            .iter()
            .map(|t| crate::pipeline::normalize::collapse_whitespace(t))
            .collect(),
    }))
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

#[derive(Debug, Serialize)]
struct BriefingFrontMatter {
    title: String,
    date: String,
    slug: String,
    extra: BriefingExtra,
}

#[derive(Debug, Serialize)]
struct BriefingExtra {
    digest_id: String,
    period_start: String,
    period_end: String,
    generated_at: String,
    generator: String,
}

fn build_briefings(conn: &Connection, output_dir: &Path) -> Result<usize, SiteError> {
    let dir = output_dir.join("briefings");
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|source| SiteError::Io {
            path: dir.clone(),
            source,
        })?;
    }
    fs::create_dir_all(&dir).map_err(|source| SiteError::Io {
        path: dir.clone(),
        source,
    })?;

    let index = SectionFrontMatter {
        title: "Briefings hebdomadaires".into(),
        sort_by: Some("date"),
        paginate_by: Some(20),
        template: Some("briefings.html"),
        page_template: Some("briefing.html"),
        extra: EmptyExtra {},
    };
    write_file(&dir.join("_index.md"), &render_front_matter(&index)?)?;
    let mut files = 1;

    let mut stmt = conn.prepare(
        "SELECT id, period_start, period_end, generated_at, generator, body_md
         FROM digests
         ORDER BY period_end DESC, id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    for row in rows {
        let (id, period_start, period_end, generated_at, generator, body_md) = row?;
        let fm = BriefingFrontMatter {
            title: format!("Briefing {id}"),
            date: period_end.clone(),
            slug: id.clone(),
            extra: BriefingExtra {
                digest_id: id.clone(),
                period_start,
                period_end,
                generated_at,
                generator,
            },
        };
        let content = format!("{}\n{body_md}", render_front_matter(&fm)?);
        write_file(&dir.join(format!("{id}.md")), &content)?;
        files += 1;
    }
    Ok(files)
}

#[derive(Debug, Serialize)]
struct ObservationFrontMatter {
    title: String,
    date: String,
    slug: String,
    extra: ObservationExtra,
}

#[derive(Debug, Serialize)]
struct ObservationExtra {
    observation_id: String,
    description: String,
    topic_id: String,
    topic_label: String,
    status: String,
    declared_confidence: String,
    /// Automatiquement `low` si <= 1 article support (critère M5).
    effective_confidence: String,
    low_confidence_auto: bool,
    maturity: String,
    support_count: usize,
    first_seen_at: String,
    last_seen_at: String,
    updated_at: String,
    articles: Vec<ObservationLinkedArticle>,
    events: Vec<ObservationEventMeta>,
}

#[derive(Debug, Serialize)]
struct ObservationLinkedArticle {
    article_id: String,
    title: String,
    original_url: String,
    stance: String,
    note: Option<String>,
    added_by: String,
}

#[derive(Debug, Serialize)]
struct ObservationEventMeta {
    at: String,
    field: String,
    old_value: Option<String>,
    new_value: Option<String>,
    reason: Option<String>,
}

fn build_observations(conn: &Connection, output_dir: &Path) -> Result<usize, SiteError> {
    let dir = output_dir.join("observations");
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|source| SiteError::Io {
            path: dir.clone(),
            source,
        })?;
    }
    fs::create_dir_all(&dir).map_err(|source| SiteError::Io {
        path: dir.clone(),
        source,
    })?;

    let index = SectionFrontMatter {
        title: "Tendances et observations".into(),
        sort_by: Some("date"),
        paginate_by: None,
        template: Some("observations.html"),
        page_template: Some("observation.html"),
        extra: EmptyExtra {},
    };
    write_file(&dir.join("_index.md"), &render_front_matter(&index)?)?;
    let mut files = 1;

    let mut stmt = conn.prepare(
        "SELECT o.id, o.title, o.description, o.topic_id, t.label_fr, o.status,
                o.confidence, o.maturity, o.first_seen_at, o.last_seen_at, o.updated_at
         FROM observations o
         JOIN topics t ON t.id = o.topic_id
         ORDER BY o.updated_at DESC, o.id ASC",
    )?;
    let mut art_stmt = conn.prepare(
        "SELECT oa.article_id, a.title, a.canonical_url, oa.stance, oa.note, oa.added_by
         FROM observation_articles oa
         JOIN articles a ON a.id = oa.article_id
         WHERE oa.observation_id = ?1
         ORDER BY oa.stance ASC, a.id ASC",
    )?;
    let mut ev_stmt = conn.prepare(
        "SELECT at, field, old_value, new_value, reason
         FROM observation_events
         WHERE observation_id = ?1
         ORDER BY at DESC, field ASC",
    )?;

    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
            r.get::<_, String>(9)?,
            r.get::<_, String>(10)?,
        ))
    })?;

    for row in rows {
        let (
            id,
            title,
            description,
            topic_id,
            topic_label,
            status,
            declared_confidence,
            maturity,
            first_seen_at,
            last_seen_at,
            updated_at,
        ) = row?;

        let articles: Vec<ObservationLinkedArticle> = art_stmt
            .query_map([&id], |r| {
                Ok(ObservationLinkedArticle {
                    article_id: r.get(0)?,
                    title: crate::pipeline::normalize::collapse_whitespace(&r.get::<_, String>(1)?),
                    original_url: r.get(2)?,
                    stance: r.get(3)?,
                    note: r
                        .get::<_, Option<String>>(4)?
                        .map(|n| crate::pipeline::normalize::collapse_whitespace(&n)),
                    added_by: r.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let events: Vec<ObservationEventMeta> = ev_stmt
            .query_map([&id], |r| {
                Ok(ObservationEventMeta {
                    at: r.get(0)?,
                    field: r.get(1)?,
                    old_value: r
                        .get::<_, Option<String>>(2)?
                        .map(|v| crate::pipeline::normalize::collapse_whitespace(&v)),
                    new_value: r
                        .get::<_, Option<String>>(3)?
                        .map(|v| crate::pipeline::normalize::collapse_whitespace(&v)),
                    reason: r
                        .get::<_, Option<String>>(4)?
                        .map(|v| crate::pipeline::normalize::collapse_whitespace(&v)),
                })
            })?
            .collect::<Result<_, _>>()?;

        let support_count = articles.iter().filter(|a| a.stance == "supports").count();
        let low_confidence_auto = support_count <= 1;
        let effective_confidence = if low_confidence_auto {
            "low".to_owned()
        } else {
            declared_confidence.clone()
        };

        let fm = ObservationFrontMatter {
            title: crate::pipeline::normalize::collapse_whitespace(&title),
            date: updated_at.clone(),
            slug: id.clone(),
            extra: ObservationExtra {
                observation_id: id.clone(),
                description: crate::pipeline::normalize::collapse_whitespace(&description),
                topic_id,
                topic_label,
                status,
                declared_confidence,
                effective_confidence,
                low_confidence_auto,
                maturity,
                support_count,
                first_seen_at,
                last_seen_at,
                updated_at,
                articles,
                events,
            },
        };
        write_file(&dir.join(format!("{id}.md")), &render_front_matter(&fm)?)?;
        files += 1;
    }
    Ok(files)
}

#[derive(Debug, Serialize)]
struct TrendsExtra {
    monthly_svg: String,
    topics_svg: String,
    has_data: bool,
}

fn build_trends(conn: &Connection, output_dir: &Path) -> Result<usize, SiteError> {
    let dir = output_dir.join("tendances");
    fs::create_dir_all(&dir).map_err(|source| SiteError::Io {
        path: dir.clone(),
        source,
    })?;
    let data = charts::build_trends_svg(conn)?;
    let has_data = !data.monthly_svg.is_empty() || !data.topics_svg.is_empty();
    let fm = SectionFrontMatter {
        title: "Tendances historiques".into(),
        sort_by: None,
        paginate_by: None,
        template: Some("trends.html"),
        page_template: None,
        extra: TrendsExtra {
            monthly_svg: data.monthly_svg,
            topics_svg: data.topics_svg,
            has_data,
        },
    };
    write_file(&dir.join("_index.md"), &render_front_matter(&fm)?)?;
    Ok(1)
}

fn build_editorial_section(
    src_dir: &Path,
    dst_dir: &Path,
    title: &str,
) -> Result<usize, SiteError> {
    if dst_dir.exists() {
        fs::remove_dir_all(dst_dir).map_err(|source| SiteError::Io {
            path: dst_dir.to_owned(),
            source,
        })?;
    }
    fs::create_dir_all(dst_dir).map_err(|source| SiteError::Io {
        path: dst_dir.to_owned(),
        source,
    })?;

    let index = SectionFrontMatter {
        title: title.to_owned(),
        sort_by: Some("date"),
        paginate_by: None,
        template: Some("editorial_list.html"),
        page_template: Some("editorial_page.html"),
        extra: EmptyExtra {},
    };
    write_file(&dst_dir.join("_index.md"), &render_front_matter(&index)?)?;
    let mut files = 1;

    if !src_dir.is_dir() {
        return Ok(files);
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(src_dir)
        .map_err(|source| SiteError::Io {
            path: src_dir.to_owned(),
            source,
        })?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "md"))
        .collect();
    paths.sort();

    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('_') || name.eq_ignore_ascii_case("readme.md") {
            continue;
        }
        let content = fs::read_to_string(&path).map_err(|source| SiteError::Io {
            path: path.clone(),
            source,
        })?;
        write_file(&dst_dir.join(name), &content)?;
        files += 1;
    }
    Ok(files)
}

#[derive(Debug, Serialize)]
struct TopExtra {
    items: Vec<TopArticleMeta>,
}

#[derive(Debug, Serialize)]
struct TopArticleMeta {
    title: String,
    path: String,
    score: i64,
    score_details: String,
    primary_source_name: String,
    trust_level: String,
    is_community: bool,
    published_at: Option<String>,
    first_seen_at: String,
    original_url: String,
    excerpt: String,
    topic_labels: Vec<TopicBadge>,
}

fn build_top_by_score(
    articles: &[ArticleFrontMatter],
    output_dir: &Path,
) -> Result<usize, SiteError> {
    let dir = output_dir.join("top");
    fs::create_dir_all(&dir).map_err(|source| SiteError::Io {
        path: dir.clone(),
        source,
    })?;

    let mut ranked: Vec<&ArticleFrontMatter> = articles
        .iter()
        .filter(|a| {
            !is_release_kind(&a.extra.content_kind) && !is_project_kind(&a.extra.content_kind)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.extra
            .score
            .cmp(&a.extra.score)
            .then_with(|| b.date.cmp(&a.date))
            .then_with(|| a.slug.cmp(&b.slug))
    });

    let items: Vec<TopArticleMeta> = ranked
        .into_iter()
        .take(60)
        .map(|a| {
            let (year, month) = year_month(&a.date);
            TopArticleMeta {
                title: a.title.clone(),
                path: format!("articles/{year}/{month}/{}/", a.slug),
                score: a.extra.score,
                score_details: a.extra.score_details.clone(),
                primary_source_name: a.extra.primary_source_name.clone(),
                trust_level: a.extra.trust_level.clone(),
                is_community: a.extra.is_community,
                published_at: a.extra.published_at.clone(),
                first_seen_at: a.extra.first_seen_at.clone(),
                original_url: a.extra.original_url.clone(),
                excerpt: a.extra.excerpt.clone(),
                topic_labels: a
                    .extra
                    .topic_labels
                    .iter()
                    .map(|t| TopicBadge {
                        id: t.id.clone(),
                        label_fr: t.label_fr.clone(),
                        kind: t.kind.clone(),
                    })
                    .collect(),
            }
        })
        .collect();

    let fm = SectionFrontMatter {
        title: "Articles triés par score".into(),
        sort_by: None,
        paginate_by: None,
        template: Some("top.html"),
        page_template: None,
        extra: TopExtra { items },
    };
    write_file(&dir.join("_index.md"), &render_front_matter(&fm)?)?;
    Ok(1)
}
