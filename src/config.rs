//! Configuration externalisée : `settings.toml`, `sources.toml`, `topics.toml`.
//!
//! [`Config::load`] refuse les fichiers mal formés (champ inconnu, stratégie inconnue,
//! type invalide). [`Config::validate`] vérifie ensuite la cohérence et renvoie **toutes**
//! les anomalies plutôt que la première.

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::domain::{SourceCategory, SourceKind, TopicKind, TrustLevel, UpdateFrequency};

pub const SETTINGS_FILE: &str = "settings.toml";
pub const SOURCES_FILE: &str = "sources.toml";
pub const TOPICS_FILE: &str = "topics.toml";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("lecture de {path} impossible")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} invalide")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub http: HttpSettings,
    pub storage: StorageSettings,
    pub retention: RetentionSettings,
    #[serde(default)]
    pub llm: LlmSettings,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmSettings {
    #[serde(default = "default_llm_provider")]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_max_articles_per_run")]
    pub max_articles_per_run: usize,
    #[serde(default = "default_max_tokens_per_run")]
    pub max_tokens_per_run: u64,
    #[serde(default)]
    pub enable_score_v2: bool,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            provider: default_llm_provider(),
            model: String::new(),
            base_url: None,
            api_key_env: None,
            max_articles_per_run: default_max_articles_per_run(),
            max_tokens_per_run: default_max_tokens_per_run(),
            enable_score_v2: false,
        }
    }
}

fn default_llm_provider() -> String {
    "none".to_owned()
}

fn default_max_articles_per_run() -> usize {
    10
}

fn default_max_tokens_per_run() -> u64 {
    20_000
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpSettings {
    pub user_agent: String,
    pub timeout_secs: u64,
    pub max_retries: u32,
    pub per_host_delay_ms: u64,
    pub max_concurrency: usize,
    /// Délai de base du backoff exponentiel entre deux tentatives.
    #[serde(default = "default_retry_base_ms")]
    pub retry_base_ms: u64,
    /// Au-delà, un `Retry-After` fait abandonner la source pour cette exécution.
    #[serde(default = "default_max_retry_after_secs")]
    pub max_retry_after_secs: u64,
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: usize,
}

fn default_retry_base_ms() -> u64 {
    500
}

fn default_max_retry_after_secs() -> u64 {
    120
}

fn default_max_body_bytes() -> usize {
    10 * 1024 * 1024
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageSettings {
    pub database: PathBuf,
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionSettings {
    pub source_runs_days: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(rename = "type")]
    pub kind: SourceKind,
    pub category: SourceCategory,
    pub trust_level: TrustLevel,
    pub priority: u8,
    pub enabled: bool,
    pub topics: Vec<String>,
    pub update_frequency: String,
    /// Ce que le connecteur ne voit pas ou fait mal ; affiché sur le site.
    #[serde(default)]
    pub limits: Option<String>,
    pub collection: CollectionStrategy,
}

/// Stratégies de collecte (ensemble fermé, ADR-0005).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "strategy", rename_all = "snake_case", deny_unknown_fields)]
pub enum CollectionStrategy {
    /// RSS, Atom ou JSON Feed, éventuellement filtré.
    Feed {
        url: String,
        #[serde(default)]
        include_url_prefix: Option<String>,
        /// Si non vide, seuls les items contenant l'un de ces mots sont retenus.
        #[serde(default)]
        keywords: Vec<String>,
    },
    /// API REST GitHub des releases d'un dépôt.
    GithubReleases {
        repo: String,
        #[serde(default)]
        group_patch_releases: bool,
        /// Si `false` (défaut), ignore les pré-versions (`prerelease: true` et tags alpha/beta/rc/preview/nightly).
        #[serde(default)]
        include_prereleases: bool,
    },
    /// Nouvelles URL d'un sitemap, puis métadonnées de chaque page.
    Sitemap {
        sitemap_url: String,
        url_prefix: String,
        #[serde(default = "default_max_new_per_run")]
        max_new_per_run: u32,
    },
    /// Page listant des entrées, extraites par sélecteurs CSS.
    HtmlList {
        item: String,
        title: String,
        link: String,
        #[serde(default)]
        date: Option<String>,
        #[serde(default)]
        date_format: Option<String>,
    },
    /// Discussions Hacker News via l'API publique Algolia, filtrées par mots-clés et score.
    HnAlgolia {
        query: String,
        #[serde(default = "default_hn_min_points")]
        min_points: u32,
        #[serde(default = "default_hn_max_hits")]
        max_hits: u32,
    },
    /// Dépôts GitHub actifs / en vogue via l'API REST `search/repositories`.
    GithubSearch {
        query: String,
        #[serde(default = "default_github_min_stars")]
        min_stars: u32,
        #[serde(default = "default_github_max_results")]
        max_results: u32,
    },
    /// Posts d'un compte X via l'API officielle, facturée au post lu (ADR-0008).
    XAccount {
        username: String,
        /// Nom affiché dans le titre ; évite de payer la lecture du profil.
        display_name: String,
        /// Si non vide, seuls les posts contenant l'une de ces expressions sont lus (et payés).
        #[serde(default)]
        keywords: Vec<String>,
        /// Plafond de posts par collecte (10 à 100, bornes de l'API).
        #[serde(default = "default_x_max_posts")]
        max_posts: u32,
    },
}

fn default_x_max_posts() -> u32 {
    10
}

fn default_max_new_per_run() -> u32 {
    10
}

fn default_hn_min_points() -> u32 {
    50
}

fn default_hn_max_hits() -> u32 {
    25
}

fn default_github_min_stars() -> u32 {
    50
}

fn default_github_max_results() -> u32 {
    20
}

impl CollectionStrategy {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Feed { .. } => "feed",
            Self::GithubReleases { .. } => "github_releases",
            Self::Sitemap { .. } => "sitemap",
            Self::HtmlList { .. } => "html_list",
            Self::HnAlgolia { .. } => "hn_algolia",
            Self::GithubSearch { .. } => "github_search",
            Self::XAccount { .. } => "x_account",
        }
    }

    /// URL téléchargée à chaque collecte.
    pub fn fetch_url(&self, source_url: &str) -> String {
        match self {
            Self::Feed { url, .. } => url.clone(),
            Self::GithubReleases { repo, .. } => {
                // github.com/robots.txt interdit `/*.atom$` : l'API REST officielle est utilisée.
                format!("https://api.github.com/repos/{repo}/releases?per_page=30")
            }
            Self::Sitemap { sitemap_url, .. } => sitemap_url.clone(),
            Self::HtmlList { .. } => source_url.to_owned(),
            Self::HnAlgolia {
                query,
                min_points,
                max_hits,
            } => crate::collect::hn::build_query_url(query, *min_points, *max_hits),
            Self::GithubSearch {
                query,
                min_stars,
                max_results,
            } => crate::collect::github_search::build_query_url(query, *min_stars, *max_results),
            Self::XAccount {
                username,
                keywords,
                max_posts,
                ..
            } => crate::collect::x::build_query_url(username, keywords, *max_posts),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TopicConfig {
    pub id: String,
    pub label_fr: String,
    pub kind: TopicKind,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default = "default_true")]
    pub core: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub url_patterns: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourcesFile {
    #[serde(default)]
    sources: Vec<SourceConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TopicsFile {
    #[serde(default)]
    topics: Vec<TopicConfig>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub settings: Settings,
    pub sources: Vec<SourceConfig>,
    pub topics: Vec<TopicConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// Anomalie de configuration, localisée (`sources[<id>].<champ>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub location: String,
    pub message: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.severity {
            Severity::Error => "erreur",
            Severity::Warning => "avertissement",
        };
        write!(f, "[{label}] {} : {}", self.location, self.message)
    }
}

impl Config {
    pub fn load(dir: &Path) -> Result<Self, ConfigError> {
        let settings = parse_file(&dir.join(SETTINGS_FILE))?;
        let SourcesFile { sources } = parse_file(&dir.join(SOURCES_FILE))?;
        let TopicsFile { topics } = parse_file(&dir.join(TOPICS_FILE))?;
        Ok(Self {
            settings,
            sources,
            topics,
        })
    }

    pub fn source(&self, id: &str) -> Option<&SourceConfig> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Issues::default();
        validate_settings(&self.settings, &mut issues);
        let topic_ids = validate_topics(&self.topics, &mut issues);
        validate_sources(&self.sources, &topic_ids, &mut issues);
        issues.0
    }
}

fn parse_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_owned(),
        source,
    })?;
    toml::from_str(&text).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })
}

#[derive(Default)]
struct Issues(Vec<Issue>);

impl Issues {
    fn error(&mut self, location: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Error, location.into(), message.into());
    }

    fn warning(&mut self, location: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Warning, location.into(), message.into());
    }

    fn push(&mut self, severity: Severity, location: String, message: String) {
        self.0.push(Issue {
            severity,
            location,
            message,
        });
    }
}

fn validate_settings(settings: &Settings, issues: &mut Issues) {
    let http = &settings.http;
    if http.user_agent.trim().is_empty() {
        issues.error("settings.http.user_agent", "ne doit pas être vide");
    } else if http.user_agent.contains("OWNER") {
        issues.warning(
            "settings.http.user_agent",
            "contient encore le marqueur OWNER : indiquer un contact réel avant la collecte",
        );
    }
    if http.timeout_secs == 0 {
        issues.error("settings.http.timeout_secs", "doit être supérieur à 0");
    }
    if http.max_concurrency == 0 {
        issues.error("settings.http.max_concurrency", "doit être supérieur à 0");
    }
    if http.max_body_bytes == 0 {
        issues.error("settings.http.max_body_bytes", "doit être supérieur à 0");
    }
    if settings.retention.source_runs_days == 0 {
        issues.error(
            "settings.retention.source_runs_days",
            "doit être supérieur à 0",
        );
    }
    let llm = &settings.llm;
    if !matches!(
        llm.provider.as_str(),
        "none" | "openai_compatible" | "anthropic"
    ) {
        issues.error(
            "settings.llm.provider",
            format!(
                "fournisseur inconnu « {} » (attendu : none, openai_compatible, anthropic)",
                llm.provider
            ),
        );
    }
    if llm.provider != "none" && llm.model.trim().is_empty() {
        issues.error(
            "settings.llm.model",
            "doit être renseigné quand provider != none",
        );
    }
    if let Some(url) = &llm.base_url {
        check_http_url(url, "settings.llm.base_url", issues);
    }
}

fn validate_topics<'a>(topics: &'a [TopicConfig], issues: &mut Issues) -> HashSet<&'a str> {
    let mut ids = HashSet::new();
    for (index, topic) in topics.iter().enumerate() {
        let loc = item_location("topics", index, &topic.id);
        if !is_slug(&topic.id) {
            issues.error(
                format!("{loc}.id"),
                "identifiant invalide (attendu : a-z, 0-9, tirets)",
            );
        } else if !ids.insert(topic.id.as_str()) {
            issues.error(format!("{loc}.id"), "identifiant dupliqué");
        }
        if topic.label_fr.trim().is_empty() {
            issues.error(format!("{loc}.label_fr"), "ne doit pas être vide");
        }
        if topic.keywords.iter().any(|k| k.trim().is_empty()) {
            issues.error(format!("{loc}.keywords"), "mot-clé vide");
        }
    }
    for (index, topic) in topics.iter().enumerate() {
        if let Some(parent) = &topic.parent {
            let loc = item_location("topics", index, &topic.id);
            if parent == &topic.id {
                issues.error(
                    format!("{loc}.parent"),
                    "un thème ne peut pas être son propre parent",
                );
            } else if !ids.contains(parent.as_str()) {
                issues.error(
                    format!("{loc}.parent"),
                    format!("thème parent inconnu « {parent} »"),
                );
            }
        }
    }
    ids
}

fn validate_sources(sources: &[SourceConfig], topic_ids: &HashSet<&str>, issues: &mut Issues) {
    let mut ids = HashSet::new();
    for (index, source) in sources.iter().enumerate() {
        let loc = item_location("sources", index, &source.id);
        if !is_slug(&source.id) {
            issues.error(
                format!("{loc}.id"),
                "identifiant invalide (attendu : a-z, 0-9, tirets)",
            );
        } else if !ids.insert(source.id.as_str()) {
            issues.error(format!("{loc}.id"), "identifiant dupliqué");
        }
        if source.name.trim().is_empty() {
            issues.error(format!("{loc}.name"), "ne doit pas être vide");
        }
        check_http_url(&source.url, &format!("{loc}.url"), issues);
        if !(1..=3).contains(&source.priority) {
            issues.error(format!("{loc}.priority"), "doit être comprise entre 1 et 3");
        }
        // Liste vide autorisée : source généraliste, seules les règles de topics.toml classent ses articles.
        for topic in &source.topics {
            if !topic_ids.contains(topic.as_str()) {
                issues.error(
                    format!("{loc}.topics"),
                    format!("thème inconnu « {topic} »"),
                );
            }
        }
        if let Err(message) = UpdateFrequency::parse(&source.update_frequency) {
            issues.error(format!("{loc}.update_frequency"), message);
        }
        validate_strategy(&source.collection, &format!("{loc}.collection"), issues);
    }
}

fn validate_strategy(strategy: &CollectionStrategy, loc: &str, issues: &mut Issues) {
    match strategy {
        CollectionStrategy::Feed {
            url,
            include_url_prefix,
            keywords,
        } => {
            check_http_url(url, &format!("{loc}.url"), issues);
            if let Some(prefix) = include_url_prefix {
                check_http_url(prefix, &format!("{loc}.include_url_prefix"), issues);
            }
            if keywords.iter().any(|k| k.trim().is_empty()) {
                issues.error(format!("{loc}.keywords"), "mot-clé vide");
            }
        }
        CollectionStrategy::GithubReleases { repo, .. } => {
            if !is_github_repo(repo) {
                issues.error(
                    format!("{loc}.repo"),
                    format!("« {repo} » n'est pas de la forme propriétaire/dépôt"),
                );
            }
        }
        CollectionStrategy::Sitemap {
            sitemap_url,
            url_prefix,
            max_new_per_run,
        } => {
            check_http_url(sitemap_url, &format!("{loc}.sitemap_url"), issues);
            check_http_url(url_prefix, &format!("{loc}.url_prefix"), issues);
            if *max_new_per_run == 0 {
                issues.error(format!("{loc}.max_new_per_run"), "doit être supérieur à 0");
            }
        }
        CollectionStrategy::HtmlList {
            item,
            title,
            link,
            date,
            date_format,
        } => {
            for (field, selector) in [("item", item), ("title", title), ("link", link)] {
                if selector.trim().is_empty() {
                    issues.error(format!("{loc}.{field}"), "sélecteur CSS manquant");
                } else if let Err(err) = scraper::Selector::parse(selector) {
                    issues.error(
                        format!("{loc}.{field}"),
                        format!("sélecteur CSS invalide : {err}"),
                    );
                }
            }
            match (date, date_format) {
                (Some(d), _) if d.trim().is_empty() => {
                    issues.error(format!("{loc}.date"), "sélecteur CSS vide");
                }
                (Some(d), df) => {
                    if let Err(err) = scraper::Selector::parse(d) {
                        issues.error(
                            format!("{loc}.date"),
                            format!("sélecteur CSS invalide : {err}"),
                        );
                    }
                    if df.as_deref().is_some_and(|f| f.trim().is_empty()) {
                        issues.error(format!("{loc}.date_format"), "format de date vide");
                    }
                }
                (None, Some(_)) => {
                    issues.warning(format!("{loc}.date_format"), "ignoré sans sélecteur `date`");
                }
                _ => {}
            }
        }
        CollectionStrategy::HnAlgolia {
            query, max_hits, ..
        } => {
            if query.trim().is_empty() {
                issues.error(format!("{loc}.query"), "requête HN Algolia vide");
            }
            if *max_hits == 0 {
                issues.error(format!("{loc}.max_hits"), "doit être supérieur à 0");
            }
        }
        CollectionStrategy::GithubSearch {
            query, max_results, ..
        } => {
            if query.trim().is_empty() {
                issues.error(format!("{loc}.query"), "requête GitHub Search vide");
            }
            if *max_results == 0 || *max_results > 100 {
                issues.error(
                    format!("{loc}.max_results"),
                    "doit être compris entre 1 et 100",
                );
            }
        }
        CollectionStrategy::XAccount {
            username,
            display_name,
            keywords,
            max_posts,
        } => {
            use crate::collect::x;
            if !x::is_valid_username(username) {
                issues.error(
                    format!("{loc}.username"),
                    format!("« {username} » n'est pas un nom de compte X (sans @, 15 caractères au plus)"),
                );
            }
            if display_name.trim().is_empty() {
                issues.error(format!("{loc}.display_name"), "ne doit pas être vide");
            }
            if keywords
                .iter()
                .any(|k| k.trim().is_empty() || k.contains('"'))
            {
                issues.error(format!("{loc}.keywords"), "mot-clé vide ou avec guillemet");
            }
            if x::search_query(username, keywords).chars().count() > x::MAX_QUERY_CHARS {
                issues.error(
                    format!("{loc}.keywords"),
                    format!("requête de plus de {} caractères", x::MAX_QUERY_CHARS),
                );
            }
            if !(10..=100).contains(max_posts) {
                issues.error(
                    format!("{loc}.max_posts"),
                    "doit être compris entre 10 et 100",
                );
            }
        }
    }
}

fn item_location(collection: &str, index: usize, id: &str) -> String {
    if id.is_empty() {
        format!("{collection}[#{index}]")
    } else {
        format!("{collection}[{id}]")
    }
}

fn is_slug(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_github_repo(repo: &str) -> bool {
    let valid_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(repo.split('/').collect::<Vec<_>>().as_slice(), [owner, name] if valid_part(owner) && valid_part(name))
}

fn check_http_url(value: &str, location: &str, issues: &mut Issues) {
    match Url::parse(value) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host().is_some() => {}
        Ok(_) => issues.error(location, format!("« {value} » n'est pas une URL http(s)")),
        Err(err) => issues.error(location, format!("URL invalide « {value} » ({err})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_rules() {
        assert!(is_slug("anthropic-engineering"));
        assert!(is_slug("mcp2"));
        for bad in ["", "-a", "a-", "Anthropic", "a_b", "a b", "é"] {
            assert!(!is_slug(bad), "{bad:?}");
        }
    }

    #[test]
    fn github_repo_rules() {
        assert!(is_github_repo("openai/codex"));
        assert!(is_github_repo("bmad-code-org/BMAD-METHOD"));
        for bad in ["openai", "openai/", "/codex", "a/b/c", "a b/c"] {
            assert!(!is_github_repo(bad), "{bad:?}");
        }
    }
}
