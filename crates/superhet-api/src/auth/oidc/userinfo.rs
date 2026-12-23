//! The provider's UserInfo endpoint (OpenID Connect Core 5.3). A provider may leave the email
//! address, the user name and the groups out of the ID token and hand them out only here;
//! ZITADEL does so unless its application settings say otherwise.

use openidconnect::AsyncHttpClient;
use openidconnect::http::header::{ACCEPT, AUTHORIZATION, HeaderValue};
use openidconnect::http::{Method, Request, StatusCode};
use serde_json::Value;

use super::client::{Http, HttpError};
use super::config::Secret;

/// Why there is no UserInfo answer to use.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UserInfoError {
    /// No answer, or one that means "not now".
    #[error("no answer from the UserInfo endpoint: {0}")]
    Unavailable(String),
    /// Refused, or not a JSON object with a subject: trying again is unlikely to help.
    #[error("the UserInfo endpoint is not usable: {0}")]
    Unusable(String),
    /// The answer is about somebody else; Core 5.3.2 forbids using it.
    #[error("the UserInfo answer is about another user than the ID token")]
    OtherSubject,
}

/// Refuse to send an access token in the clear, except in lab set-ups (`plain_ok`).
///
/// # Errors
/// The endpoint is not https.
pub fn check_transport(endpoint: &str, plain_ok: bool) -> Result<(), UserInfoError> {
    if plain_ok || endpoint.starts_with("https://") {
        Ok(())
    } else {
        Err(UserInfoError::Unusable(format!("not https: {endpoint}")))
    }
}

/// Ask `endpoint` about the user that `access_token` was issued for, who must be `subject`.
///
/// # Errors
/// See [`UserInfoError`].
pub async fn fetch(
    http: &Http,
    endpoint: &str,
    access_token: &Secret,
    subject: &str,
) -> Result<Value, UserInfoError> {
    let mut bearer = HeaderValue::try_from(format!("Bearer {}", access_token.expose()))
        .map_err(|_| UserInfoError::Unusable("the access token is not a header value".into()))?;
    bearer.set_sensitive(true);
    let request = Request::builder()
        .method(Method::GET)
        .uri(endpoint)
        .header(AUTHORIZATION, bearer)
        .header(ACCEPT, "application/json")
        .body(Vec::new())
        .map_err(|e| UserInfoError::Unusable(e.to_string()))?;
    let response = http.call(request).await.map_err(|err| match err {
        HttpError::TooLarge => UserInfoError::Unusable(err.to_string()),
        HttpError::Request(_) => UserInfoError::Unavailable(err.to_string()),
    })?;
    read(response.status(), response.body(), subject)
}

/// Check an answer: 200, a JSON object, and about `subject`.
fn read(status: StatusCode, body: &[u8], subject: &str) -> Result<Value, UserInfoError> {
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Err(UserInfoError::Unavailable(format!("HTTP {status}")));
    }
    if status != StatusCode::OK {
        return Err(UserInfoError::Unusable(format!("HTTP {status}")));
    }
    let answer: Value = serde_json::from_slice(body)
        .map_err(|_| UserInfoError::Unusable("the answer is not JSON".into()))?;
    match answer.get("sub").and_then(Value::as_str) {
        Some(sub) if sub == subject => Ok(answer),
        Some(_) => Err(UserInfoError::OtherSubject),
        None => Err(UserInfoError::Unusable("the answer has no subject".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(body: &str) -> Result<Value, UserInfoError> {
        read(StatusCode::OK, body.as_bytes(), "s1")
    }

    #[test]
    fn the_access_token_is_not_sent_in_the_clear() {
        assert!(check_transport("https://idp.example/userinfo", false).is_ok());
        assert!(check_transport("http://127.0.0.1:1/userinfo", true).is_ok());
        assert!(matches!(
            check_transport("http://idp.example/userinfo", false),
            Err(UserInfoError::Unusable(_))
        ));
    }

    #[tokio::test]
    async fn a_refused_connection_is_an_outage() {
        // A port that was free a moment ago.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("port")
            .port();
        let token = Secret::new("secret-token".to_owned());
        let endpoint = format!("http://127.0.0.1:{port}/userinfo");
        let err = fetch(&Http::new(), &endpoint, &token, "s1")
            .await
            .expect_err("nobody listens");
        assert!(matches!(err, UserInfoError::Unavailable(_)), "{err}");
        assert!(!format!("{err} {err:?}").contains("secret-token"));
    }

    #[test]
    fn an_answer_about_the_same_user_is_used() {
        let answer = ok(r#"{"sub":"s1","email":"a@example.org"}"#).expect("usable");
        assert_eq!(answer["email"], "a@example.org");
    }

    #[test]
    fn an_answer_about_another_user_is_never_used() {
        assert_eq!(
            ok(r#"{"sub":"s2","email":"a@example.org"}"#),
            Err(UserInfoError::OtherSubject)
        );
        assert_eq!(ok(r#"{"sub":"S1"}"#), Err(UserInfoError::OtherSubject));
    }

    #[test]
    fn unusable_and_unavailable_answers_are_told_apart() {
        for body in ["", "<html>", "[]", "{}", r#"{"sub":7}"#, "eyJhbGciOi.J9.x"] {
            assert!(
                matches!(ok(body), Err(UserInfoError::Unusable(_))),
                "{body}"
            );
        }
        for status in [401, 403, 404, 302, 204] {
            let status = StatusCode::from_u16(status).expect("status");
            assert!(matches!(
                read(status, br#"{"sub":"s1"}"#, "s1"),
                Err(UserInfoError::Unusable(_))
            ));
        }
        for status in [500, 502, 503, 429] {
            let status = StatusCode::from_u16(status).expect("status");
            assert!(matches!(
                read(status, br#"{"sub":"s1"}"#, "s1"),
                Err(UserInfoError::Unavailable(_))
            ));
        }
    }
}
