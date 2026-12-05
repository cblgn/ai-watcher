//! Qualification LLM optionnelle (Phase 5).
//!
//! - `provider = "none"` par défaut : aucune requête, pipeline strictement identique.
//! - Deux implémentations réelles : [`OpenAiCompatibleProvider`] (OpenAI et Ollama)
//!   et [`AnthropicProvider`].
//! - Cache strict par `(target_type, target_id, task, prompt_version, model, input_hash)` :
//!   rejouer sans changement d'entrée ni de prompt = 0 appel API.
//! - Plafonds stricts par exécution (`max_articles_per_run`, `max_tokens_per_run`).

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::config::LlmSettings;

pub const PROMPT_VERSION: &str = "v1";
pub const TASK_QUALIFY: &str = "qualify";

const SYSTEM_PROMPT: &str = "Tu es un analyste technique en ingénierie logicielle agentique. \
Réponds uniquement en JSON valide avec les champs exacts : \
{\"summary_fr\": string, \"content_nature\": \"announcement\"|\"experimentation\"|\"experience_report\"|\"opinion\", \
\"suggested_topics\": [string], \"key_claims\": [string], \"observation_suggestions\": [string]}.";

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("configuration LLM invalide : {0}")]
    Config(String),
    #[error("requête HTTP LLM échouée : {0}")]
    Http(#[from] reqwest::Error),
    #[error("réponse LLM HTTP {status} : {body}")]
    Api { status: u16, body: String },
    #[error("réponse LLM illisible : {0}")]
    Parse(String),
    #[error("SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone)]
pub struct LlmCompletion {
    pub content: String,
    pub model: String,
    pub tokens_in: Option<u64>,
    pub tokens_out: Option<u64>,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Interface minimale des fournisseurs LLM (Phase 5).
pub trait LlmProvider: Send + Sync {
    fn provider_name(&self) -> &'static str;
    fn model_name(&self) -> &str;
    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>>;
}

/// Résultat structuré d'une qualification d'article.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QualifyOutput {
    pub summary_fr: String,
    pub content_nature: String,
    #[serde(default)]
    pub suggested_topics: Vec<String>,
    #[serde(default)]
    pub key_claims: Vec<String>,
    #[serde(default)]
    pub observation_suggestions: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QualifyReport {
    pub analyzed: usize,
    pub skipped_cached: usize,
    pub stopped_by_budget: bool,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

/// Construit le fournisseur configuré, ou `Ok(None)` si `provider = "none"` ou si la clé API
/// requise est absente (étape sautée proprement sans échec).
pub fn from_settings(settings: &LlmSettings) -> Result<Option<Box<dyn LlmProvider>>, LlmError> {
    match settings.provider.as_str() {
        "none" => Ok(None),
        "openai_compatible" => {
            let api_key = match settings.api_key_env.as_deref() {
                Some(var) if !var.trim().is_empty() => match std::env::var(var) {
                    Ok(k) if !k.trim().is_empty() => Some(k.trim().to_owned()),
                    _ => {
                        warn!(env = %var, "clé API LLM absente : qualification sautée");
                        return Ok(None);
                    }
                },
                _ => None, // Ollama local sans clé
            };
            let base_url = settings
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".to_owned());
            Ok(Some(Box::new(OpenAiCompatibleProvider::new(
                base_url,
                settings.model.clone(),
                api_key,
            )?)))
        }
        "anthropic" => {
            let var = settings
                .api_key_env
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or("ANTHROPIC_API_KEY");
            let api_key = match std::env::var(var) {
                Ok(k) if !k.trim().is_empty() => k,
                _ => {
                    warn!(env = %var, "clé API Anthropic absente : qualification sautée");
                    return Ok(None);
                }
            };
            let base_url = settings
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com/v1".to_owned());
            Ok(Some(Box::new(AnthropicProvider::new(
                base_url,
                settings.model.clone(),
                api_key,
            )?)))
        }
        other => Err(LlmError::Config(format!("fournisseur inconnu « {other} »"))),
    }
}

/// Fournisseur compatible OpenAI (`/chat/completions`) : couvre OpenAI et Ollama.
pub struct OpenAiCompatibleProvider {
    client: reqwest::Client,
    base_url: String,
    model: String,
    api_key: Option<String>,
}

impl OpenAiCompatibleProvider {
    pub fn new(base_url: String, model: String, api_key: Option<String>) -> Result<Self, LlmError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            model,
            api_key,
        })
    }
}

impl LlmProvider for OpenAiCompatibleProvider {
    fn provider_name(&self) -> &'static str {
        "openai_compatible"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(async move {
            let url = format!("{}/chat/completions", self.base_url);
            let body = serde_json::json!({
                "model": self.model,
                "max_tokens": 600,
                "temperature": 0.1,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": user }
                ]
            });
            let mut req = self
                .client
                .post(&url)
                .header("content-type", "application/json");
            if let Some(key) = &self.api_key {
                req = req.bearer_auth(key);
            }
            let resp = req.body(body.to_string()).send().await?;
            let status = resp.status();
            let text = resp.text().await?;
            if !status.is_success() {
                return Err(LlmError::Api {
                    status: status.as_u16(),
                    body: text.chars().take(400).collect(),
                });
            }
            let parsed: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| LlmError::Parse(e.to_string()))?;
            let content = parsed["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| LlmError::Parse("champ choices[0].message.content absent".into()))?
                .to_owned();
            let model = parsed["model"].as_str().unwrap_or(&self.model).to_owned();
            let tokens_in = parsed["usage"]["prompt_tokens"].as_u64();
            let tokens_out = parsed["usage"]["completion_tokens"].as_u64();
            Ok(LlmCompletion {
                content,
                model,
                tokens_in,
                tokens_out,
            })
        })
    }
}

/// Fournisseur Anthropic Messages API (`/messages`).
pub struct AnthropicProvider {
    client: reqwest::Client,
    base_url: String,
    model: String,
    api_key: String,
}

impl AnthropicProvider {
    pub fn new(base_url: String, model: String, api_key: String) -> Result<Self, LlmError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            model,
            api_key,
        })
    }
}

impl LlmProvider for AnthropicProvider {
    fn provider_name(&self) -> &'static str {
        "anthropic"
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        Box::pin(async move {
            let url = format!("{}/messages", self.base_url);
            let body = serde_json::json!({
                "model": self.model,
                "max_tokens": 600,
                "system": system,
                "messages": [
                    { "role": "user", "content": user }
                ]
            });
            let resp = self
                .client
                .post(&url)
                .header("content-type", "application/json")
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", "2023-06-01")
                .body(body.to_string())
                .send()
                .await?;
            let status = resp.status();
            let text = resp.text().await?;
            if !status.is_success() {
                return Err(LlmError::Api {
                    status: status.as_u16(),
                    body: text.chars().take(400).collect(),
                });
            }
            let parsed: serde_json::Value =
                serde_json::from_str(&text).map_err(|e| LlmError::Parse(e.to_string()))?;
            let content = parsed["content"][0]["text"]
                .as_str()
                .ok_or_else(|| LlmError::Parse("champ content[0].text absent".into()))?
                .to_owned();
            let model = parsed["model"].as_str().unwrap_or(&self.model).to_owned();
            let tokens_in = parsed["usage"]["input_tokens"].as_u64();
            let tokens_out = parsed["usage"]["output_tokens"].as_u64();
            Ok(LlmCompletion {
                content,
                model,
                tokens_in,
                tokens_out,
            })
        })
    }
}

struct CandidateArticle {
    id: String,
    title: String,
    canonical_url: String,
    excerpt: String,
}

/// Qualifie les articles non encore analysés (pour ce modèle, prompt et empreinte d'entrée),
/// dans la limite des plafonds `max_articles` et `max_tokens`.
pub async fn qualify_articles(
    conn: &Connection,
    provider: &dyn LlmProvider,
    max_articles: usize,
    max_tokens: u64,
    now: &str,
) -> Result<QualifyReport, LlmError> {
    let candidates = load_candidates(conn)?;
    let mut report = QualifyReport::default();

    for art in candidates {
        let input = format!(
            "Titre : {}\nURL : {}\nExtrait : {}",
            art.title, art.canonical_url, art.excerpt
        );
        let input_hash = sha256_hex(input.as_bytes());

        // Cache strict : 0 appel API si l'entrée, le modèle (ou son alias résolu) et le prompt n'ont pas changé.
        let model_prefix = format!("{}-%", provider.model_name());
        let cached: bool = conn
            .query_row(
                "SELECT 1 FROM llm_analyses
                 WHERE target_type = 'article' AND target_id = ?1 AND task = ?2
                   AND prompt_version = ?3 AND provider = ?4
                   AND (model = ?5 OR model LIKE ?6) AND input_hash = ?7
                 LIMIT 1",
                params![
                    art.id,
                    TASK_QUALIFY,
                    PROMPT_VERSION,
                    provider.provider_name(),
                    provider.model_name(),
                    model_prefix,
                    input_hash
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some();

        if cached {
            report.skipped_cached += 1;
            continue;
        }

        if report.analyzed >= max_articles
            || (max_tokens > 0 && report.tokens_in + report.tokens_out >= max_tokens)
        {
            report.stopped_by_budget = true;
            break;
        }

        let completion = provider.complete(SYSTEM_PROMPT, &input).await?;
        let cleaned = strip_json_fence(&completion.content);
        let parsed: QualifyOutput =
            serde_json::from_str(cleaned).map_err(|e| LlmError::Parse(e.to_string()))?;
        let output_json =
            serde_json::to_string(&parsed).map_err(|e| LlmError::Parse(e.to_string()))?;

        let analysis_id = format!(
            "l_{}",
            &sha256_hex(
                format!(
                    "article|{}|{}|{}|{}|{}",
                    art.id, TASK_QUALIFY, PROMPT_VERSION, completion.model, input_hash
                )
                .as_bytes()
            )[..16]
        );

        conn.execute(
            "INSERT OR IGNORE INTO llm_analyses
             (id, target_type, target_id, task, prompt_version, provider, model,
              input_hash, output, tokens_in, tokens_out, created_at)
             VALUES (?1, 'article', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                analysis_id,
                art.id,
                TASK_QUALIFY,
                PROMPT_VERSION,
                provider.provider_name(),
                completion.model,
                input_hash,
                output_json,
                completion.tokens_in.map(|v| v as i64),
                completion.tokens_out.map(|v| v as i64),
                now
            ],
        )?;

        report.analyzed += 1;
        report.tokens_in += completion.tokens_in.unwrap_or(0);
        report.tokens_out += completion.tokens_out.unwrap_or(0);
    }

    Ok(report)
}

fn load_candidates(conn: &Connection) -> Result<Vec<CandidateArticle>, LlmError> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.title, a.canonical_url,
                COALESCE((SELECT v.excerpt FROM article_versions v
                          WHERE v.article_id = a.id ORDER BY v.version_no DESC LIMIT 1), '')
         FROM articles a
         ORDER BY a.score DESC, COALESCE(a.published_at, a.first_seen_at) DESC, a.id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(CandidateArticle {
            id: r.get(0)?,
            title: r.get(1)?,
            canonical_url: r.get(2)?,
            excerpt: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn strip_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```json")
        && let Some(inner) = rest.strip_suffix("```")
    {
        return inner.trim();
    }
    if let Some(rest) = trimmed.strip_prefix("```")
        && let Some(inner) = rest.strip_suffix("```")
    {
        return inner.trim();
    }
    trimmed
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
