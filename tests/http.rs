//! Client HTTP contre un serveur simulé (wiremock).

use std::time::{Duration, Instant};

use observatory::collect::http::{FetchError, FetchOutcome, HttpClient, HttpConfig, Validators};
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config() -> HttpConfig {
    HttpConfig {
        user_agent: "agentic-observatory/test (+https://example.org)".into(),
        timeout: Duration::from_millis(500),
        max_retries: 2,
        retry_base: Duration::from_millis(10),
        max_retry_after: Duration::from_secs(5),
        per_host_delay: Duration::ZERO,
        max_body_bytes: 1024,
        github_token: None,
        x_bearer_token: None,
    }
}

fn client() -> HttpClient {
    HttpClient::new(config()).unwrap()
}

async fn fetch(
    client: &HttpClient,
    server: &MockServer,
    route: &str,
) -> Result<FetchOutcome, FetchError> {
    client
        .fetch(&format!("{}{route}", server.uri()), &Validators::default())
        .await
}

#[tokio::test]
async fn success_returns_body_and_validators_with_user_agent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/feed"))
        .and(header(
            "user-agent",
            "agentic-observatory/test (+https://example.org)",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"v1\"")
                .insert_header("last-modified", "Wed, 02 Dec 2026 10:00:00 GMT")
                .set_body_string("<feed/>"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let Ok(FetchOutcome::Fetched(page)) = fetch(&client(), &server, "/feed").await else {
        panic!("page attendue");
    };
    assert_eq!(page.status, 200);
    assert_eq!(page.body, b"<feed/>");
    assert_eq!(page.validators.etag.as_deref(), Some("\"v1\""));
    assert_eq!(
        page.validators.last_modified.as_deref(),
        Some("Wed, 02 Dec 2026 10:00:00 GMT")
    );
}

#[tokio::test]
async fn conditional_request_yields_not_modified() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/feed"))
        .and(header("if-none-match", "\"v1\""))
        // `header` découpe les valeurs sur les virgules : la date est vérifiée plus bas.
        .and(header_exists("if-modified-since"))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;

    let validators = Validators {
        etag: Some("\"v1\"".into()),
        last_modified: Some("Wed, 02 Dec 2026 10:00:00 GMT".into()),
    };
    let outcome = client()
        .fetch(&format!("{}/feed", server.uri()), &validators)
        .await
        .unwrap();
    assert!(matches!(outcome, FetchOutcome::NotModified));
    let requests = server.received_requests().await.unwrap();
    let sent = requests.iter().find(|r| r.url.path() == "/feed").unwrap();
    assert_eq!(
        sent.headers.get("if-modified-since").unwrap(),
        "Wed, 02 Dec 2026 10:00:00 GMT"
    );
}

#[tokio::test]
async fn client_errors_are_not_retried() {
    let server = MockServer::start().await;
    Mock::given(path("/gone"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/gone").await.unwrap_err();
    assert!(matches!(err, FetchError::Status(404)), "{err:?}");
}

#[tokio::test]
async fn server_error_is_retried_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(path("/flaky"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/flaky"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .expect(1)
        .mount(&server)
        .await;
    assert!(matches!(
        fetch(&client(), &server, "/flaky").await,
        Ok(FetchOutcome::Fetched(_))
    ));
}

#[tokio::test]
async fn persistent_server_error_gives_up_after_max_retries() {
    let server = MockServer::start().await;
    Mock::given(path("/down"))
        .respond_with(ResponseTemplate::new(500))
        .expect(3)
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/down").await.unwrap_err();
    assert!(matches!(err, FetchError::Status(500)), "{err:?}");
}

#[tokio::test]
async fn rate_limit_honours_short_retry_after() {
    let server = MockServer::start().await;
    Mock::given(path("/limited"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(path("/limited"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let started = Instant::now();
    assert!(fetch(&client(), &server, "/limited").await.is_ok());
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After doit être respecté"
    );
}

#[tokio::test]
async fn rate_limit_with_excessive_retry_after_gives_up_immediately() {
    let server = MockServer::start().await;
    Mock::given(path("/limited"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "3600"))
        .expect(1)
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/limited").await.unwrap_err();
    assert!(
        matches!(
            err,
            FetchError::RetryAfterTooLong {
                status: 429,
                wait_secs: 3600
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.http_status(), Some(429));
}

#[tokio::test]
async fn timeout_is_reported_as_network_error() {
    let server = MockServer::start().await;
    Mock::given(path("/slow"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/slow").await.unwrap_err();
    assert!(matches!(err, FetchError::Network(_)), "{err:?}");
}

#[tokio::test]
async fn oversized_body_is_rejected() {
    let server = MockServer::start().await;
    Mock::given(path("/big"))
        .respond_with(ResponseTemplate::new(200).set_body_string("x".repeat(2048)))
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/big").await.unwrap_err();
    assert!(matches!(err, FetchError::TooLarge(1024)), "{err:?}");
}

#[tokio::test]
async fn robots_disallow_prevents_the_request() {
    let server = MockServer::start().await;
    Mock::given(path("/robots.txt"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("User-agent: *\nDisallow: /private\n"),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/private/feed"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(path("/public"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client();
    let err = fetch(&client, &server, "/private/feed").await.unwrap_err();
    assert!(err.is_blocked(), "{err:?}");
    assert!(
        fetch(&client, &server, "/public").await.is_ok(),
        "robots.txt lu une seule fois"
    );
}

#[tokio::test]
async fn unavailable_robots_suspends_the_host() {
    let server = MockServer::start().await;
    Mock::given(path("/robots.txt"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(path("/feed"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/feed").await.unwrap_err();
    assert!(matches!(err, FetchError::RobotsUnavailable(_)), "{err:?}");
}

#[tokio::test]
async fn requests_to_the_same_host_are_spaced() {
    let server = MockServer::start().await;
    Mock::given(path("/a"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let client = HttpClient::new(HttpConfig {
        per_host_delay: Duration::from_millis(150),
        ..config()
    })
    .unwrap();
    let started = Instant::now();
    // robots.txt (404) puis deux pages : trois créneaux, soit au moins deux délais.
    fetch(&client, &server, "/a").await.unwrap();
    fetch(&client, &server, "/a").await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn redirects_are_followed() {
    let server = MockServer::start().await;
    Mock::given(path("/old"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/new"))
        .mount(&server)
        .await;
    Mock::given(path("/new"))
        .respond_with(ResponseTemplate::new(200).set_body_string("moved"))
        .mount(&server)
        .await;
    let Ok(FetchOutcome::Fetched(page)) = fetch(&client(), &server, "/old").await else {
        panic!("page attendue");
    };
    assert_eq!(page.body, b"moved");
    assert_eq!(page.final_url.path(), "/new");
}

#[tokio::test]
async fn redirect_to_a_disallowed_path_is_blocked() {
    let server = MockServer::start().await;
    Mock::given(path("/robots.txt"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("User-agent: *\nDisallow: /private\n"),
        )
        .mount(&server)
        .await;
    Mock::given(path("/public"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/private/page"))
        .mount(&server)
        .await;
    Mock::given(path("/private/page"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/public").await.unwrap_err();
    assert!(err.is_blocked(), "{err:?}");
}

#[tokio::test]
async fn redirect_loops_are_bounded() {
    let server = MockServer::start().await;
    Mock::given(path("/loop"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/loop"))
        .mount(&server)
        .await;
    let err = fetch(&client(), &server, "/loop").await.unwrap_err();
    assert!(matches!(err, FetchError::TooManyRedirects), "{err:?}");
}

#[tokio::test]
async fn github_token_is_never_sent_to_other_hosts() {
    let server = MockServer::start().await;
    Mock::given(path("/feed"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let client = HttpClient::new(HttpConfig {
        github_token: Some("secret".into()),
        ..config()
    })
    .unwrap();
    fetch(&client, &server, "/feed").await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| !r.headers.contains_key("authorization"))
    );
}

#[tokio::test]
async fn x_api_is_not_called_without_a_token() {
    let error = client()
        .fetch(
            "https://api.x.com/2/tweets/search/recent?query=from%3Aa",
            &Validators::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, FetchError::MissingXToken), "{error:?}");
}
