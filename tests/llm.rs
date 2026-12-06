//! Tests de qualification LLM optionnelle et score v2 (M5-2).

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use observatory::config::{Config, LlmSettings};
use observatory::domain::{ContentKind, RawItem};
use observatory::llm::{
    self, AnthropicProvider, BoxFuture, LlmCompletion, LlmError, LlmProvider,
    OpenAiCompatibleProvider,
};
use observatory::pipeline::{normalize, score};
use observatory::site;
use observatory::store;
use observatory::store::articles;
use rusqlite::Connection;
use url::Url;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NOW: &str = "2026-12-04T05:17:00Z";

struct FakeProvider {
    calls: AtomicUsize,
}

impl LlmProvider for FakeProvider {
    fn provider_name(&self) -> &'static str {
        "fake"
    }

    fn model_name(&self) -> &str {
        "fake-model-1"
    }

    fn complete<'a>(
        &'a self,
        _system: &'a str,
        _user: &'a str,
    ) -> BoxFuture<'a, Result<LlmCompletion, LlmError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(LlmCompletion {
                content: r#"{"summary_fr":"Résumé français concis.","content_nature":"experimentation","suggested_topics":["mcp"],"key_claims":["Point clé 1"],"observation_suggestions":[]}"#.into(),
                model: "fake-model-1-2026".into(),
                tokens_in: Some(120),
                tokens_out: Some(80),
            })
        })
    }
}

fn seeded_db() -> (Connection, String, String) {
    let config = Config::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("config")).unwrap();
    let mut conn = store::open_in_memory().unwrap();
    store::sync_config(&mut conn, &config, NOW).unwrap();
    let base = Url::parse("https://www.anthropic.com/").unwrap();

    let mut ids = Vec::new();
    for (slug, title) in [
        ("post-a", "Experimenting with agent harnesses"),
        ("post-b", "MCP sandboxing patterns"),
    ] {
        let raw = RawItem {
            url: format!("https://www.anthropic.com/engineering/{slug}"),
            external_id: None,
            title: title.into(),
            kind: ContentKind::Post,
            published_at: Some("2026-12-02T10:00:00Z".into()),
            updated_at: None,
            text: format!("Technical notes for {slug}."),
            author: None,
        };
        let item = normalize::normalize_item(&raw, &base).unwrap();
        let w = articles::upsert_item(&conn, "anthropic-engineering", &item, NOW).unwrap();
        score::rescore_article(&conn, &w.article_id).unwrap();
        ids.push(w.article_id);
    }
    (conn, ids[0].clone(), ids[1].clone())
}

#[test]
fn provider_none_leaves_pipeline_identical() {
    let settings = LlmSettings::default();
    assert_eq!(settings.provider, "none");
    assert!(llm::from_settings(&settings).unwrap().is_none());
}

#[tokio::test]
async fn replay_without_changes_makes_zero_api_calls_and_respects_budget() {
    let (conn, id1, _id2) = seeded_db();
    let provider = FakeProvider {
        calls: AtomicUsize::new(0),
    };

    // Plafond à 1 article sur 2 : s'arrête par budget.
    let r1 = llm::qualify_articles(&conn, &provider, 1, 10_000, NOW)
        .await
        .unwrap();
    assert_eq!(r1.analyzed, 1);
    assert!(r1.stopped_by_budget);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);

    // Run 2 avec plafond 10 : le 1er est en cache (0 appel), le 2e est analysé (1 appel).
    let r2 = llm::qualify_articles(&conn, &provider, 10, 10_000, NOW)
        .await
        .unwrap();
    assert_eq!(r2.skipped_cached, 1);
    assert_eq!(r2.analyzed, 1);
    assert!(!r2.stopped_by_budget);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);

    // Run 3 sans aucun changement : 0 appel API !
    let r3 = llm::qualify_articles(&conn, &provider, 10, 10_000, NOW)
        .await
        .unwrap();
    assert_eq!(r3.analyzed, 0);
    assert_eq!(r3.skipped_cached, 2);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);

    // Score v2 active un bonus étiqueté llm_nature, désactivable (v1 intact).
    let v1 = score::rescore_article_with_options(&conn, &id1, false).unwrap();
    assert_eq!(v1.llm_nature, None);
    let v2 = score::rescore_article_with_options(&conn, &id1, true).unwrap();
    assert_eq!(v2.llm_nature, Some(8));
    assert_eq!(v2.total(), (v1.total() + 8).min(100));

    // Génération du site : affiche modèle, date et mention « Interprétation automatique ».
    let tmp = tempfile::tempdir().unwrap();
    site::build(&conn, tmp.path()).unwrap();
    let md =
        std::fs::read_to_string(tmp.path().join(format!("articles/2026/12/{id1}.md"))).unwrap();
    assert!(md.contains("model = \"fake-model-1-2026\""), "{md}");
    assert!(md.contains("created_at = \"2026-12-04T05:17:00Z\""), "{md}");
    assert!(md.contains("Résumé français concis."), "{md}");
}

#[tokio::test]
async fn openai_compatible_and_anthropic_providers_parse_responses() {
    let server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer sk-test"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "model": "gpt-4o-mini-2026",
            "choices": [{"message": {"content": "{\"summary_fr\":\"OK\",\"content_nature\":\"announcement\"}"}}],
            "usage": {"prompt_tokens": 50, "completion_tokens": 20}
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "ant-test"))
        .and(header("anthropic-version", "2023-06-01"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "model": "claude-haiku-4-5",
            "content": [{"type": "text", "text": "{\"summary_fr\":\"OK\",\"content_nature\":\"opinion\"}"}],
            "usage": {"input_tokens": 60, "output_tokens": 25}
        })))
        .mount(&server)
        .await;

    let oai = OpenAiCompatibleProvider::new(
        format!("{}/v1", server.uri()),
        "gpt-4o-mini".into(),
        Some("sk-test".into()),
    )
    .unwrap();
    let c1 = oai.complete("sys", "usr").await.unwrap();
    assert_eq!(c1.model, "gpt-4o-mini-2026");
    assert_eq!(c1.tokens_in, Some(50));

    let ant = AnthropicProvider::new(
        format!("{}/v1", server.uri()),
        "claude-haiku".into(),
        "ant-test".into(),
    )
    .unwrap();
    let c2 = ant.complete("sys", "usr").await.unwrap();
    assert_eq!(c2.model, "claude-haiku-4-5");
    assert_eq!(c2.tokens_out, Some(25));
}
