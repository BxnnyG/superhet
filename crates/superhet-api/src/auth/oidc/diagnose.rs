//! The admin "test connection": run discovery against the saved settings and, when it fails,
//! explain why and look for the issuer the admin probably meant. The look-up asks only a small
//! fixed set of candidates on the same origin ([`hints::candidates`]) through the same HTTP
//! client as every other provider request (no redirects, short timeouts, https unless the
//! issuer itself is plain http), and a candidate is offered only when the document it serves
//! names exactly that candidate as its `issuer`.

use std::time::Duration;

use serde_json::{Value, json};

use super::client::{Endpoints, Http, OidcError, Provider};
use super::config::{OidcSettings, Secret};
use super::hints;

/// The whole candidate search gives up after this long.
const PROBE_BUDGET: Duration = Duration::from_secs(20);

/// What discovery against the configured issuer came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnosis {
    /// Discovery worked.
    pub ok: bool,
    /// The issuer the provider announced.
    pub issuer: Option<String>,
    /// The provider advertises an end session endpoint.
    pub end_session: bool,
    /// Why it did not work.
    pub error: Option<String>,
    /// The provider's HTTP status, if it answered.
    pub status: Option<u16>,
    /// The discovery URL that was requested.
    pub url: Option<String>,
    /// Explanation when the issuer looks like an endpoint URL.
    pub hint: Option<String>,
    /// An issuer that works: the provider's own document confirmed it.
    pub suggested_issuer: Option<String>,
    /// The endpoints the provider advertised (when discovery worked).
    pub endpoints: Option<Endpoints>,
    /// The audiences an ID token may carry: the client ID and the configured extra ones. A test
    /// has no token, so whether a real one fits can only be seen at sign-in.
    pub audiences: Vec<String>,
}

impl Diagnosis {
    fn failed(error: String) -> Self {
        Self {
            ok: false,
            issuer: None,
            end_session: false,
            error: Some(error),
            status: None,
            url: None,
            hint: None,
            suggested_issuer: None,
            endpoints: None,
            audiences: Vec::new(),
        }
    }

    /// The admin API shape (absent fields are left out).
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut out = json!({"ok": self.ok});
        let fields = [
            ("issuer", self.issuer.as_ref()),
            ("error", self.error.as_ref()),
            ("url", self.url.as_ref()),
            ("hint", self.hint.as_ref()),
            ("suggested_issuer", self.suggested_issuer.as_ref()),
        ];
        for (name, value) in fields {
            if let Some(v) = value {
                out[name] = json!(v);
            }
        }
        if self.ok {
            out["end_session"] = json!(self.end_session);
        }
        if self.ok {
            out["audiences"] = json!(self.audiences);
        }
        if let Some(e) = &self.endpoints {
            out["endpoints"] = json!({
                "authorization": e.authorization,
                "token": e.token,
                "jwks": e.jwks,
                "userinfo": e.userinfo,
                "end_session": e.end_session,
            });
        }
        if let Some(status) = self.status {
            out["status"] = json!(status);
        }
        out
    }
}

/// Discovery does not depend on the public URL, but a client is built around a redirect URI;
/// a draft that has none yet is checked with a stand-in.
fn with_redirect(settings: &OidcSettings) -> OidcSettings {
    let mut out = settings.clone();
    if out.public_url.trim().is_empty() {
        out.public_url = "https://superhet.invalid".to_owned();
    }
    out
}

/// Discover the provider for `settings` and, on failure, collect the explanation.
pub async fn diagnose(
    http: &Http,
    settings: &OidcSettings,
    secret: Option<&Secret>,
    allow_http: bool,
) -> Diagnosis {
    let audiences = accepted_audiences(settings);
    let settings = &with_redirect(settings);
    let failure = match Provider::discover(http, settings, secret, allow_http).await {
        Ok(provider) => {
            return Diagnosis {
                ok: true,
                issuer: Some(provider.issuer().to_owned()),
                end_session: provider.has_end_session(),
                error: None,
                status: None,
                url: None,
                hint: None,
                suggested_issuer: None,
                endpoints: Some(provider.endpoints().clone()),
                audiences,
            };
        }
        Err(OidcError::Discovery(failure)) => failure,
        Err(other) => return Diagnosis::failed(other.to_string()),
    };
    let hint = hints::issuer_hint(&settings.issuer);
    // A provider that cannot be reached at all will not answer for another path either.
    let suggested_issuer = if failure.unreachable {
        None
    } else {
        probe(http, settings, secret, allow_http).await
    };
    Diagnosis {
        ok: false,
        issuer: None,
        end_session: false,
        error: Some(OidcError::Discovery(failure.clone()).to_string()),
        status: failure.status,
        url: failure.url,
        hint: hint.map(|h| h.message),
        suggested_issuer,
        endpoints: None,
        audiences: Vec::new(),
    }
}

/// The client ID followed by the configured extra audiences (no duplicates, no blanks).
fn accepted_audiences(settings: &OidcSettings) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in std::iter::once(&settings.client_id).chain(&settings.trusted_audiences) {
        let a = a.trim();
        if !a.is_empty() && !out.iter().any(|o| o == a) {
            out.push(a.to_owned());
        }
    }
    out
}

/// What checking an issuer before it is saved came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The issuer works as entered.
    Accepted(Box<Diagnosis>),
    /// The issuer did not work, but an obvious slip of it (endpoint path, trailing slash) did:
    /// the provider's own document names that issuer.
    Normalised {
        /// What was entered.
        from: String,
        /// What works.
        issuer: String,
    },
    /// Discovery failed and nothing obvious fixes it.
    Rejected(Box<Diagnosis>),
}

/// Run discovery for `settings` the way a save does: as entered first, then (only when that
/// failed) the obvious corrections from [`hints::normalisations`], each applied only if its
/// discovery document names exactly that issuer. Wider guesses stay suggestions.
pub async fn check_issuer(
    http: &Http,
    settings: &OidcSettings,
    secret: Option<&Secret>,
    allow_http: bool,
) -> Verdict {
    let found = diagnose(http, settings, secret, allow_http).await;
    if found.ok {
        return Verdict::Accepted(Box::new(found));
    }
    // `diagnose` already confirmed its suggestion with the provider; it is the first confirmed
    // candidate, so it only counts here when it is one of the obvious corrections.
    if let Some(suggested) = &found.suggested_issuer
        && hints::normalisations(&settings.issuer).contains(suggested)
    {
        return Verdict::Normalised {
            from: settings.issuer.trim().to_owned(),
            issuer: suggested.clone(),
        };
    }
    Verdict::Rejected(Box::new(found))
}

/// The first candidate whose discovery document names itself as the issuer.
async fn probe(
    http: &Http,
    settings: &OidcSettings,
    secret: Option<&Secret>,
    allow_http: bool,
) -> Option<String> {
    let candidates = hints::candidates(&settings.issuer);
    let search = async {
        for candidate in candidates {
            let mut attempt = settings.clone();
            attempt.issuer.clone_from(&candidate);
            if let Ok(provider) = Provider::discover(http, &attempt, secret, allow_http).await
                && provider.issuer() == candidate
            {
                return Some(candidate);
            }
        }
        None
    };
    tokio::time::timeout(PROBE_BUDGET, search)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::extract::State;
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;

    use super::*;

    /// A provider stub on a loopback port: a discovery document under `prefix` (naming
    /// `claimed` as its issuer, by default its own URL), 404 everywhere else.
    struct Stub {
        base: String,
        hits: Arc<AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Stub {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    #[derive(Clone)]
    struct Doc {
        issuer: String,
        base: String,
        hits: Arc<AtomicUsize>,
    }

    async fn document(State(doc): State<Doc>) -> Response {
        doc.hits.fetch_add(1, Ordering::SeqCst);
        axum::Json(json!({
            "issuer": doc.issuer,
            "authorization_endpoint": format!("{}/authorize", doc.base),
            "token_endpoint": format!("{}/token", doc.base),
            "jwks_uri": format!("{}/jwks", doc.base),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["RS256"],
        }))
        .into_response()
    }

    async fn keys() -> Response {
        axum::Json(json!({"keys": []})).into_response()
    }

    async fn not_found(State(doc): State<Doc>) -> Response {
        doc.hits.fetch_add(1, Ordering::SeqCst);
        StatusCode::NOT_FOUND.into_response()
    }

    impl Stub {
        async fn start(prefix: &str, claimed: Option<&str>) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let base = format!("http://{}", listener.local_addr().expect("addr"));
            let hits = Arc::new(AtomicUsize::new(0));
            let doc = Doc {
                issuer: claimed.map_or_else(|| format!("{base}{prefix}"), str::to_owned),
                base: base.clone(),
                hits: Arc::clone(&hits),
            };
            let app = Router::new()
                .route(
                    &format!("{prefix}/.well-known/openid-configuration"),
                    get(document),
                )
                .route("/jwks", get(keys))
                .fallback(not_found)
                .with_state(doc);
            let task = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            Self { base, hits, task }
        }

        fn requests(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    /// A stub that answers every request with a redirect to `target`.
    async fn redirector(target: String) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let app = Router::new().fallback(move || {
            let target = target.clone();
            async move { (StatusCode::FOUND, [(header::LOCATION, target)]).into_response() }
        });
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (base, task)
    }

    fn settings(issuer: &str) -> OidcSettings {
        OidcSettings {
            issuer: issuer.to_owned(),
            client_id: "superhet".to_owned(),
            public_url: "https://sdr.example.org".to_owned(),
            ..OidcSettings::default()
        }
    }

    async fn run(issuer: &str) -> Diagnosis {
        diagnose(&Http::new(), &settings(issuer), None, false).await
    }

    #[tokio::test]
    async fn a_working_issuer_needs_no_help() {
        let stub = Stub::start("/realms/home", None).await;
        let got = run(&format!("{}/realms/home", stub.base)).await;
        assert!(got.ok, "{got:?}");
        assert_eq!(got.issuer, Some(format!("{}/realms/home", stub.base)));
        assert_eq!(got.suggested_issuer, None);
        assert_eq!(got.to_json()["ok"], true);
    }

    #[tokio::test]
    async fn a_draft_without_a_public_url_can_still_be_tested() {
        let stub = Stub::start("", None).await;
        let mut draft = settings(&stub.base);
        draft.public_url = String::new();
        assert!(diagnose(&Http::new(), &draft, None, false).await.ok);
    }

    #[tokio::test]
    async fn the_test_names_the_audiences_a_token_may_carry() {
        let stub = Stub::start("", None).await;
        let mut draft = settings(&stub.base);
        draft.trusted_audiences = vec!["project-1".to_owned(), "superhet".to_owned()];
        let got = diagnose(&Http::new(), &draft, None, false).await;
        assert_eq!(got.to_json()["audiences"], json!(["superhet", "project-1"]));
    }

    #[tokio::test]
    async fn an_endpoint_url_leads_to_the_confirmed_issuer() {
        let stub = Stub::start("/realms/home", None).await;
        let entered = format!("{}/realms/home/protocol/openid-connect/auth", stub.base);
        let got = run(&entered).await;
        assert!(!got.ok);
        assert_eq!(got.status, Some(404));
        assert_eq!(
            got.url.as_deref(),
            Some(format!("{entered}/.well-known/openid-configuration").as_str())
        );
        assert_eq!(
            got.suggested_issuer,
            Some(format!("{}/realms/home", stub.base))
        );
        assert!(got.hint.as_deref().is_some_and(|h| h.contains("issuer")));
        let json = got.to_json();
        assert_eq!(json["ok"], false);
        assert_eq!(json["status"], 404);
    }

    #[tokio::test]
    async fn a_parent_path_and_a_trailing_slash_are_tried() {
        let stub = Stub::start("", None).await;
        let got = run(&format!("{}/oauth/v2/authorize", stub.base)).await;
        assert_eq!(got.suggested_issuer, Some(stub.base.clone()));

        // The document names the issuer without the slash the admin typed.
        let stub = Stub::start("/application/o/app", None).await;
        let got = run(&format!("{}/application/o/app/", stub.base)).await;
        assert_eq!(
            got.suggested_issuer,
            Some(format!("{}/application/o/app", stub.base))
        );
    }

    #[tokio::test]
    async fn a_document_that_names_another_issuer_is_never_suggested() {
        let stub = Stub::start("/realms/home", Some("https://elsewhere.example")).await;
        let got = run(&format!("{}/realms/home/deeper", stub.base)).await;
        assert!(!got.ok);
        assert_eq!(got.suggested_issuer, None);
        // The candidates were asked, though.
        assert!(stub.requests() >= 1);
    }

    #[tokio::test]
    async fn another_origin_is_never_asked() {
        let other = Stub::start("", None).await;
        let (base, task) =
            redirector(format!("{}/.well-known/openid-configuration", other.base)).await;
        let got = run(&format!("{base}/oauth/v2/authorize")).await;
        task.abort();
        assert!(!got.ok);
        assert_eq!(got.suggested_issuer, None);
        assert_eq!(other.requests(), 0, "a redirect must not be followed");
    }

    #[tokio::test]
    async fn an_unreachable_provider_is_reported_without_guessing() {
        let got = run("http://127.0.0.1:9/oauth/v2/authorize").await;
        assert!(!got.ok);
        assert_eq!(got.status, None);
        assert_eq!(got.suggested_issuer, None);
        assert!(got.hint.is_some());
        assert!(got.error.is_some());
    }

    async fn verdict(issuer: &str) -> Verdict {
        check_issuer(&Http::new(), &settings(issuer), None, false).await
    }

    #[tokio::test]
    async fn a_working_issuer_is_kept_as_entered() {
        let stub = Stub::start("/realms/home", None).await;
        let v = verdict(&format!("{}/realms/home", stub.base)).await;
        match v {
            Verdict::Accepted(d) => {
                let e = d.endpoints.as_ref().expect("endpoints");
                assert_eq!(e.authorization, format!("{}/authorize", stub.base));
                assert_eq!(
                    e.token.as_deref(),
                    Some(format!("{}/token", stub.base).as_str())
                );
                assert_eq!(e.jwks, format!("{}/jwks", stub.base));
                assert_eq!(
                    d.to_json()["endpoints"]["end_session"],
                    serde_json::Value::Null
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_endpoint_url_is_normalised_once_the_document_confirms_the_base() {
        let stub = Stub::start("", None).await;
        let entered = format!("{}/oauth/v2/authorize", stub.base);
        assert_eq!(
            verdict(&entered).await,
            Verdict::Normalised {
                from: entered,
                issuer: stub.base.clone()
            }
        );
        let stub = Stub::start("/realms/home", None).await;
        let entered = format!("{}/realms/home/.well-known/openid-configuration", stub.base);
        assert_eq!(
            verdict(&entered).await,
            Verdict::Normalised {
                from: entered,
                issuer: format!("{}/realms/home", stub.base)
            }
        );
    }

    #[tokio::test]
    async fn a_trailing_slash_is_dropped_only_when_the_document_names_it_without() {
        let stub = Stub::start("/application/o/app", None).await;
        let entered = format!("{}/application/o/app/", stub.base);
        assert_eq!(
            verdict(&entered).await,
            Verdict::Normalised {
                from: entered,
                issuer: format!("{}/application/o/app", stub.base)
            }
        );
    }

    #[tokio::test]
    async fn a_base_that_is_not_confirmed_or_only_a_guess_is_not_applied() {
        // The document at the stripped base names another issuer.
        let stub = Stub::start("", Some("https://elsewhere.example")).await;
        let v = verdict(&format!("{}/oauth/v2/authorize", stub.base)).await;
        assert!(matches!(v, Verdict::Rejected(_)), "{v:?}");
        // A parent path is suggested at most, never applied.
        let stub = Stub::start("/realms/home", None).await;
        match verdict(&format!("{}/realms/home/deeper", stub.base)).await {
            Verdict::Rejected(d) => assert_eq!(
                d.suggested_issuer,
                Some(format!("{}/realms/home", stub.base))
            ),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_unreachable_provider_is_rejected_with_the_url_that_was_tried() {
        match verdict("http://127.0.0.1:9/").await {
            Verdict::Rejected(d) => {
                assert_eq!(
                    d.url.as_deref(),
                    Some("http://127.0.0.1:9/.well-known/openid-configuration")
                );
                assert!(d.error.is_some());
            }
            other => panic!("{other:?}"),
        }
    }
}
