//! Client HTTP de collecte.
//!
//! - User-Agent explicite, timeout par requête, taille de réponse bornée ;
//! - requêtes conditionnelles (`If-None-Match`, `If-Modified-Since`) ;
//! - nouvelles tentatives avec backoff exponentiel et jitter sur erreur réseau, 429 et
//!   5xx, en respectant `Retry-After` (au-delà d'un plafond, la source est abandonnée) ;
//! - délai minimal entre deux requêtes vers un même hôte ;
//! - robots.txt lu une fois par hôte et par exécution (RFC 9309 : 4xx = tout autorisé,
//!   5xx ou injoignable = rien n'est collecté).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use reqwest::header::{
    ETAG, HeaderMap, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, LOCATION, RETRY_AFTER,
};
use tokio::sync::OnceCell;
use tracing::{debug, warn};
use url::Url;

use super::robots::Robots;
use crate::config::HttpSettings;

#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub user_agent: String,
    pub timeout: Duration,
    pub max_retries: u32,
    pub retry_base: Duration,
    pub max_retry_after: Duration,
    pub per_host_delay: Duration,
    pub max_body_bytes: usize,
    /// Jeton envoyé uniquement à `api.github.com` (limite de 5 000 requêtes/h au lieu de 60).
    pub github_token: Option<String>,
    /// Jeton de l'API X (facturée à l'usage), envoyé uniquement à `api.x.com`.
    pub x_bearer_token: Option<String>,
}

impl From<&HttpSettings> for HttpConfig {
    fn from(s: &HttpSettings) -> Self {
        Self {
            user_agent: s.user_agent.clone(),
            timeout: Duration::from_secs(s.timeout_secs),
            max_retries: s.max_retries,
            retry_base: Duration::from_millis(s.retry_base_ms),
            max_retry_after: Duration::from_secs(s.max_retry_after_secs),
            per_host_delay: Duration::from_millis(s.per_host_delay_ms),
            max_body_bytes: s.max_body_bytes,
            github_token: env_token("GITHUB_TOKEN"),
            x_bearer_token: env_token("X_BEARER_TOKEN"),
        }
    }
}

fn env_token(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
}

/// Validateurs de cache HTTP mémorisés entre deux collectes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FetchedPage {
    pub status: u16,
    pub final_url: Url,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    pub validators: Validators,
}

#[derive(Debug, Clone)]
pub enum FetchOutcome {
    NotModified,
    Fetched(FetchedPage),
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum FetchError {
    #[error("URL invalide « {0} »")]
    InvalidUrl(String),
    #[error("HTTP {0}")]
    Status(u16),
    #[error("HTTP {status} : Retry-After de {wait_secs} s au-delà du plafond")]
    RetryAfterTooLong { status: u16, wait_secs: u64 },
    #[error("erreur réseau : {0}")]
    Network(String),
    #[error("plus de {MAX_REDIRECTS} redirections")]
    TooManyRedirects,
    #[error("réponse de plus de {0} octets")]
    TooLarge(usize),
    #[error("X_BEARER_TOKEN absent : compte X non collecté")]
    MissingXToken,
    #[error("interdit par robots.txt")]
    RobotsDisallowed,
    #[error("robots.txt indisponible ({0}) : collecte suspendue pour cet hôte")]
    RobotsUnavailable(String),
}

impl FetchError {
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Self::Status(s) | Self::RetryAfterTooLong { status: s, .. } => Some(*s),
            _ => None,
        }
    }

    pub fn is_blocked(&self) -> bool {
        matches!(self, Self::RobotsDisallowed)
    }
}

#[derive(Debug, Clone)]
enum RobotsState {
    Rules(Robots),
    AllowAll,
    Unavailable(String),
}

pub struct HttpClient {
    client: reqwest::Client,
    config: HttpConfig,
    product_token: String,
    next_slot: Mutex<HashMap<String, Instant>>,
    robots: Mutex<HashMap<String, Arc<OnceCell<RobotsState>>>>,
}

/// Redirections suivies au plus (RFC 9309 : au moins 5 pour robots.txt).
const MAX_REDIRECTS: usize = 5;

/// Résultat d'une requête, avant suivi des redirections.
enum Step {
    Outcome(FetchOutcome),
    Redirect(Url),
}

enum Attempt {
    Done(Step),
    Retry {
        error: FetchError,
        wait: Option<Duration>,
    },
    Fail(FetchError),
}

impl HttpClient {
    pub fn new(config: HttpConfig) -> Result<Self, FetchError> {
        let client = reqwest::Client::builder()
            .user_agent(&config.user_agent)
            .timeout(config.timeout)
            // Un hôte injoignable échoue vite, sans consommer tout le délai de lecture.
            .connect_timeout(config.timeout.min(Duration::from_secs(10)))
            // Redirections suivies à la main : robots.txt et délai par hôte à chaque saut.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| FetchError::Network(e.to_string()))?;
        let product_token = config
            .user_agent
            .split(['/', ' '])
            .next()
            .unwrap_or_default()
            .to_owned();
        Ok(Self {
            client,
            config,
            product_token,
            next_slot: Mutex::new(HashMap::new()),
            robots: Mutex::new(HashMap::new()),
        })
    }

    /// Télécharge `url` ; robots.txt est vérifié pour l'URL et chaque redirection.
    pub async fn fetch(
        &self,
        url: &str,
        validators: &Validators,
    ) -> Result<FetchOutcome, FetchError> {
        let mut url = Url::parse(url).map_err(|_| FetchError::InvalidUrl(url.to_owned()))?;
        for _ in 0..=MAX_REDIRECTS {
            if is_x_api(&url) {
                // API sous contrat, authentifiée : robots.txt vise les robots d'indexation (ADR-0008).
                if self.config.x_bearer_token.is_none() {
                    return Err(FetchError::MissingXToken);
                }
            } else {
                self.check_robots(&url).await?;
            }
            match self.get_with_retries(&url, validators).await? {
                Step::Outcome(outcome) => return Ok(outcome),
                Step::Redirect(next) => {
                    debug!(from = %url, to = %next, "redirection");
                    url = next;
                }
            }
        }
        Err(FetchError::TooManyRedirects)
    }

    async fn check_robots(&self, url: &Url) -> Result<(), FetchError> {
        match self.robots_for(url).await {
            RobotsState::Unavailable(reason) => Err(FetchError::RobotsUnavailable(reason)),
            RobotsState::Rules(robots) => {
                let path = match url.query() {
                    Some(q) => format!("{}?{q}", url.path()),
                    None => url.path().to_owned(),
                };
                if robots.is_allowed(&self.product_token, &path) {
                    Ok(())
                } else {
                    Err(FetchError::RobotsDisallowed)
                }
            }
            RobotsState::AllowAll => Ok(()),
        }
    }

    async fn robots_for(&self, url: &Url) -> RobotsState {
        let origin = url.origin().ascii_serialization();
        let cell = {
            let mut map = self.robots.lock().unwrap_or_else(|e| e.into_inner());
            map.entry(origin.clone()).or_default().clone()
        };
        cell.get_or_init(|| async {
            let Ok(mut robots_url) = url.join("/robots.txt") else {
                return RobotsState::AllowAll;
            };
            for _ in 0..=MAX_REDIRECTS {
                match self
                    .get_with_retries(&robots_url, &Validators::default())
                    .await
                {
                    Ok(Step::Redirect(next)) => robots_url = next,
                    Ok(Step::Outcome(FetchOutcome::Fetched(page))) => {
                        return RobotsState::Rules(Robots::parse(&String::from_utf8_lossy(
                            &page.body,
                        )));
                    }
                    Ok(Step::Outcome(FetchOutcome::NotModified)) => return RobotsState::AllowAll,
                    Err(FetchError::Status(status)) if (400..500).contains(&status) => {
                        return RobotsState::AllowAll;
                    }
                    Err(error) => {
                        warn!(%origin, %error, "robots.txt indisponible");
                        return RobotsState::Unavailable(error.to_string());
                    }
                }
            }
            // RFC 9309 : au-delà de 5 redirections, robots.txt est considéré absent.
            RobotsState::AllowAll
        })
        .await
        .clone()
    }

    async fn get_with_retries(
        &self,
        url: &Url,
        validators: &Validators,
    ) -> Result<Step, FetchError> {
        let mut attempt = 0;
        loop {
            self.throttle(url).await;
            match self.attempt(url, validators).await {
                Attempt::Done(outcome) => return Ok(outcome),
                Attempt::Fail(error) => return Err(error),
                Attempt::Retry { error, wait } => {
                    if attempt >= self.config.max_retries {
                        return Err(error);
                    }
                    let wait = match wait {
                        Some(w) if w > self.config.max_retry_after => {
                            return Err(FetchError::RetryAfterTooLong {
                                status: error.http_status().unwrap_or(0),
                                wait_secs: w.as_secs(),
                            });
                        }
                        Some(w) => w,
                        None => backoff(self.config.retry_base, attempt),
                    };
                    attempt += 1;
                    debug!(%url, %error, attempt, wait_ms = wait.as_millis() as u64, "nouvelle tentative");
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    async fn attempt(&self, url: &Url, validators: &Validators) -> Attempt {
        let mut request = self.client.get(url.clone());
        if let Some(etag) = &validators.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if let Some(date) = &validators.last_modified {
            request = request.header(IF_MODIFIED_SINCE, date);
        }
        if let Some(token) = &self.config.github_token
            && url.host_str() == Some("api.github.com")
        {
            request = request.bearer_auth(token);
        }
        if let Some(token) = &self.config.x_bearer_token
            && is_x_api(url)
        {
            request = request.bearer_auth(token);
        }
        let mut response = match request.send().await {
            Ok(r) => r,
            Err(e) => {
                return Attempt::Retry {
                    error: FetchError::Network(describe(&e)),
                    wait: None,
                };
            }
        };
        let status = response.status();
        if status == StatusCode::NOT_MODIFIED {
            return Attempt::Done(Step::Outcome(FetchOutcome::NotModified));
        }
        if status.is_redirection() {
            let next = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|location| url.join(location).ok());
            return match next {
                Some(next) if matches!(next.scheme(), "http" | "https") => {
                    Attempt::Done(Step::Redirect(next))
                }
                _ => Attempt::Fail(FetchError::Status(status.as_u16())),
            };
        }
        if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            return Attempt::Retry {
                error: FetchError::Status(status.as_u16()),
                wait: retry_after(response.headers()),
            };
        }
        if !status.is_success() {
            return Attempt::Fail(FetchError::Status(status.as_u16()));
        }

        let limit = self.config.max_body_bytes;
        if response
            .content_length()
            .is_some_and(|len| len > limit as u64)
        {
            return Attempt::Fail(FetchError::TooLarge(limit));
        }
        let headers = response.headers().clone();
        let final_url = response.url().clone();
        let mut body = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > limit {
                        return Attempt::Fail(FetchError::TooLarge(limit));
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => {
                    return Attempt::Retry {
                        error: FetchError::Network(describe(&e)),
                        wait: None,
                    };
                }
            }
        }
        Attempt::Done(Step::Outcome(FetchOutcome::Fetched(FetchedPage {
            status: status.as_u16(),
            final_url,
            content_type: header(&headers, reqwest::header::CONTENT_TYPE),
            body,
            validators: Validators {
                etag: header(&headers, ETAG),
                last_modified: header(&headers, LAST_MODIFIED),
            },
        })))
    }

    /// Réserve le prochain créneau de l'hôte ; le verrou n'est jamais tenu pendant l'attente.
    async fn throttle(&self, url: &Url) {
        if self.config.per_host_delay.is_zero() {
            return;
        }
        let host = url.host_str().unwrap_or_default().to_owned();
        let wait = {
            let mut slots = self.next_slot.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let slot = slots.get(&host).copied().unwrap_or(now).max(now);
            slots.insert(host, slot + self.config.per_host_delay);
            slot - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

fn is_x_api(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some(super::x::API_HOST)
}

fn header(headers: &HeaderMap, name: reqwest::header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// `Retry-After` en secondes ou en date HTTP.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = jiff::fmt::rfc2822::parse(value).ok()?.timestamp();
    let delta = date.as_second() - jiff::Timestamp::now().as_second();
    Some(Duration::from_secs(delta.max(0) as u64))
}

/// `base × 2^tentative`, plus un jitter dans [0, base).
fn backoff(base: Duration, attempt: u32) -> Duration {
    let exponential = base.saturating_mul(2u32.saturating_pow(attempt));
    let base_ms = base.as_millis().max(1) as u64;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    exponential + Duration::from_millis(nanos % base_ms)
}

fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "délai dépassé".to_owned()
    } else if error.is_connect() {
        "connexion impossible".to_owned()
    } else {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_https_x_api_is_recognised() {
        let is = |u: &str| is_x_api(&Url::parse(u).unwrap());
        assert!(is("https://api.x.com/2/tweets/search/recent"));
        for bad in [
            "http://api.x.com/2",
            "https://x.com/bcherny",
            "https://api.x.com.evil.test/2",
        ] {
            assert!(!is(bad), "{bad}");
        }
    }

    #[test]
    fn backoff_grows_exponentially_with_bounded_jitter() {
        let base = Duration::from_millis(100);
        for attempt in 0..4 {
            let wait = backoff(base, attempt);
            let floor = base * 2u32.pow(attempt);
            assert!(wait >= floor && wait < floor + base, "{attempt}: {wait:?}");
        }
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, "7".parse().unwrap());
        assert_eq!(retry_after(&headers), Some(Duration::from_secs(7)));
        headers.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(retry_after(&headers), Some(Duration::ZERO), "date passée");
        headers.insert(
            RETRY_AFTER,
            "bientôt"
                .parse()
                .unwrap_or(reqwest::header::HeaderValue::from_static("x")),
        );
        assert_eq!(retry_after(&headers), None);
    }
}
