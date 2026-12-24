//! OIDC login against a mock provider (`common::idp`): the real `superhet-api` binary on a real
//! PostgreSQL (needs `DATABASE_URL`; skipped otherwise). The test plays the browser; no real
//! identity provider is involved.

mod common;

use common::idp::{CLIENT_SECRET, Flaw, MockIdp};
use common::*;
use openidconnect::url::Url;
use serde_json::{Value, json};

const ISS_SUB: &str = "sub-1";

struct Rig {
    _db: TestDb,
    _api: Proc,
    port: u16,
    idp: MockIdp,
    admin: String,
}

/// Where the provider sends the browser back to, as the API sees itself.
fn public_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn base_settings(rig_idp: &MockIdp, port: u16) -> Value {
    json!({
        "enabled": true,
        "name": "Mock ID",
        "issuer": rig_idp.base,
        "client_id": common::idp::CLIENT_ID,
        "public_url": public_url(port),
        "admin_groups": ["sh-admins"],
        "operator_groups": ["sh-ops"],
        "default_role": "listener",
        "auto_provision": true,
    })
}

async fn rig(tag: &str, extra_env: &[(&'static str, String)]) -> Option<Rig> {
    let db = TestDb::create(tag).await?;
    let idp = MockIdp::start().await;
    let extra: Vec<(&'static str, String)> = extra_env.to_vec();
    let (api, port) = spawn_api(&db.url, move |cmd| {
        cmd.env("SUPERHET_OIDC_CLIENT_SECRET", CLIENT_SECRET);
        for (k, v) in &extra {
            cmd.env(k, v);
        }
    });
    wait_ready(port, "api").await;
    let admin = setup_admin(port);
    Some(Rig {
        _db: db,
        _api: api,
        port,
        idp,
        admin,
    })
}

macro_rules! rig {
    ($tag:expr) => {
        match rig($tag, &[]).await {
            Some(r) => r,
            None => {
                eprintln!("DATABASE_URL not set; skipping");
                return;
            }
        }
    };
}

impl Rig {
    fn admin(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        req(self.port, method, path, Some(&self.admin), body)
    }

    fn configure(&self, settings: Value) {
        let reply = self.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
        assert_eq!(reply.status, 200, "{reply:?}");
    }

    /// Save settings whose provider is deliberately unreachable (the discovery check is skipped).
    fn configure_unchecked(&self, settings: Value) {
        let reply = self.admin("PUT", "/api/v1/admin/oidc?force=true", Some(&settings));
        assert_eq!(reply.status, 200, "{reply:?}");
    }

    /// Start a login; returns the provider URL and the binding cookie.
    fn start(&self) -> (String, String) {
        let reply = http(self.port, "GET", "/api/v1/auth/oidc/login", &[], "");
        assert_eq!(reply.status, 302, "{reply:?}");
        let location = reply.header("location").expect("location").to_owned();
        let cookie = reply.set_cookie().expect("binding cookie");
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"),
            "{cookie}"
        );
        (location, cookie.split(';').next().expect("pair").to_owned())
    }

    fn callback(&self, query: &str, cookie: Option<&str>) -> Reply {
        let headers: Vec<(&str, &str)> = cookie.map(|c| ("Cookie", c)).into_iter().collect();
        http(
            self.port,
            "GET",
            &format!("/api/v1/auth/oidc/callback?{query}"),
            &headers,
            "",
        )
    }

    /// A complete login with the given token claims; returns the callback answer.
    fn login(&self, claims: Value, flaw: Flaw) -> Reply {
        let (location, cookie) = self.start();
        let state = state_of(&location);
        let code = self.idp.authorize(&location, claims, flaw);
        self.callback(&format!("code={code}&state={state}"), Some(&cookie))
    }

    fn status(&self, session: &str) -> Value {
        req(self.port, "GET", "/api/v1/auth/status", Some(session), None).json()
    }

    fn actions(&self) -> Vec<(String, String)> {
        let reply = self.admin("GET", "/api/v1/admin/audit?limit=200", None);
        assert_eq!(reply.status, 200, "{reply:?}");
        reply.json()["events"]
            .as_array()
            .expect("events")
            .iter()
            .map(|e| {
                (
                    e["action"].as_str().unwrap_or_default().to_owned(),
                    e["details"]["reason"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                )
            })
            .collect()
    }
}

fn state_of(location: &str) -> String {
    Url::parse(location)
        .expect("url")
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("state")
}

/// The session cookie (`name=value`) a callback answer sets, if it signed the user in.
fn session_of(reply: &Reply) -> Option<String> {
    reply
        .headers
        .iter()
        .filter(|(n, _)| n == "set-cookie")
        .map(|(_, v)| v.split(';').next().unwrap_or_default().to_owned())
        .find(|c| c.starts_with("superhet_session=") && c.len() > "superhet_session=".len())
}

fn failed_with(reply: &Reply, code: &str) {
    assert_eq!(reply.status, 302, "{reply:?}");
    assert_eq!(
        reply.header("location"),
        Some(format!("/?oidc_error={code}").as_str()),
        "{reply:?}"
    );
    assert!(
        session_of(reply).is_none(),
        "no session on failure: {reply:?}"
    );
}

fn claims(sub: &str, email: &str, verified: bool, groups: &[&str]) -> Value {
    json!({
        "sub": sub,
        "email": email,
        "email_verified": verified,
        "preferred_username": email.split('@').next().unwrap_or("user"),
        "groups": groups,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_user_is_provisioned_with_the_role_of_their_group() {
    let rig = rig!("provision");
    // Before configuration the button does not exist and the login redirects back.
    assert_eq!(rig.status(&rig.admin)["oidc"]["enabled"], false);
    rig.configure(base_settings(&rig.idp, rig.port));
    let status = http(rig.port, "GET", "/api/v1/auth/status", &[], "").json();
    assert_eq!(status["oidc"]["enabled"], true);
    assert_eq!(status["oidc"]["name"], "Mock ID");
    assert_eq!(status["oidc"]["login_url"], "/api/v1/auth/oidc/login");
    assert_eq!(status["local_login"], true);

    let reply = rig.login(
        claims(ISS_SUB, "Anna@example.org", true, &["sh-ops"]),
        Flaw::None,
    );
    assert_eq!(reply.status, 302, "{reply:?}");
    assert_eq!(reply.header("location"), Some("/"));
    let session = session_of(&reply).expect("session cookie");
    assert!(
        reply
            .headers
            .iter()
            .any(|(n, v)| n == "set-cookie" && v.starts_with("superhet_oidc=;")),
        "the binding cookie is cleared"
    );
    let me = rig.status(&session);
    assert_eq!(me["authenticated"], true);
    assert_eq!(me["username"], "Anna");
    assert_eq!(me["role"], "operator");

    // The same identity signs in again as the same account.
    let again = rig.login(
        claims(ISS_SUB, "Anna@example.org", true, &["sh-admins"]),
        Flaw::None,
    );
    let me = rig.status(&session_of(&again).expect("session"));
    assert_eq!(
        (me["username"].as_str(), me["role"].as_str()),
        (Some("Anna"), Some("admin")),
        "roles follow the provider's groups at every login"
    );

    let users = rig.admin("GET", "/api/v1/admin/users", None).json();
    let anna = users["users"]
        .as_array()
        .expect("users")
        .iter()
        .find(|u| u["username"] == "Anna")
        .expect("Anna");
    assert_eq!(anna["oidc"], true);
    assert_eq!(anna["email"], "Anna@example.org");
    // No local password: the account cannot sign in with one.
    let local = login(rig.port, "Anna", "anything at all, really");
    assert_eq!(local.status, 401);

    let actions = rig.actions();
    for expected in [
        "auth.oidc_provision",
        "auth.oidc_login",
        "user.role_change",
        "settings.change",
    ] {
        assert!(
            actions.iter().any(|(a, _)| a == expected),
            "{expected} in {actions:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn state_binding_and_single_use_are_enforced() {
    let rig = rig!("state");
    rig.configure(base_settings(&rig.idp, rig.port));
    let c = claims(ISS_SUB, "a@example.org", true, &[]);

    // A guessed state.
    let (location, cookie) = rig.start();
    let code = rig.idp.authorize(&location, c, Flaw::None);
    failed_with(
        &rig.callback(&format!("code={code}&state=guessed-state"), Some(&cookie)),
        "invalid_state",
    );
    // No state at all.
    failed_with(
        &rig.callback(&format!("code={code}"), Some(&cookie)),
        "invalid_state",
    );

    // A callback from another browser: the right state without the binding cookie.
    let state = state_of(&location);
    failed_with(
        &rig.callback(&format!("code={code}&state={state}"), None),
        "invalid_state",
    );
    failed_with(
        &rig.callback(
            &format!("code={code}&state={state}"),
            Some("superhet_oidc=someone-elses-cookie"),
        ),
        "invalid_state",
    );
    // That attempt is burnt even for the real browser: the state works once.
    failed_with(
        &rig.callback(&format!("code={code}&state={state}"), Some(&cookie)),
        "invalid_state",
    );
    assert_eq!(
        rig.idp.token_requests(),
        0,
        "refused callbacks never reach the token endpoint"
    );

    // Five refused callbacks from one address use up the shared sign-in allowance: no new
    // attempt can be started for a while.
    let blocked = http(rig.port, "GET", "/api/v1/auth/oidc/login", &[], "");
    assert_eq!(
        blocked.header("location"),
        Some("/?oidc_error=rate_limited"),
        "{blocked:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_valid_callback_completes_once_and_a_provider_refusal_is_reported() {
    let rig = rig!("complete");
    rig.configure(base_settings(&rig.idp, rig.port));
    let (location, cookie) = rig.start();
    let state = state_of(&location);
    let code = rig.idp.authorize(
        &location,
        claims(ISS_SUB, "a@example.org", true, &[]),
        Flaw::None,
    );
    let query = format!("code={code}&state={state}");
    assert!(session_of(&rig.callback(&query, Some(&cookie))).is_some());
    failed_with(&rig.callback(&query, Some(&cookie)), "invalid_state");

    // The provider says no.
    let (location, cookie) = rig.start();
    let state = state_of(&location);
    failed_with(
        &rig.callback(&format!("error=access_denied&state={state}"), Some(&cookie)),
        "provider_denied",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_id_tokens_and_pkce_mismatches_are_rejected() {
    let rig = rig!("tokens");
    rig.configure(base_settings(&rig.idp, rig.port));
    let c = claims(ISS_SUB, "a@example.org", true, &["sh-admins"]);
    for flaw in [
        Flaw::WrongNonce,
        Flaw::WrongAudience,
        Flaw::Expired,
        Flaw::WrongSignature,
        Flaw::WrongIssuer,
    ] {
        failed_with(&rig.login(c.clone(), flaw), "token_invalid");
    }
    // The provider refuses the exchange, or the verifier does not match the challenge.
    failed_with(&rig.login(c.clone(), Flaw::TokenError), "unavailable");
    failed_with(&rig.login(c.clone(), Flaw::WrongChallenge), "unavailable");
    assert!(
        rig.admin("GET", "/api/v1/admin/users", None).json()["users"]
            .as_array()
            .expect("users")
            .len()
            == 1,
        "no account was created by a rejected login"
    );
    // And a good token still works afterwards.
    assert!(session_of(&rig.login(c, Flaw::None)).is_some());
    let failures = rig
        .actions()
        .iter()
        .filter(|(a, _)| a == "auth.oidc_login_failed")
        .count();
    assert_eq!(failures, 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_matching_group_the_default_role_applies_or_the_login_is_refused() {
    let rig = rig!("roles");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["default_role"] = json!("");
    rig.configure(settings.clone());
    failed_with(
        &rig.login(
            claims("s1", "a@example.org", true, &["unrelated"]),
            Flaw::None,
        ),
        "no_role",
    );
    let ok = rig.login(claims("s1", "a@example.org", true, &["sh-ops"]), Flaw::None);
    assert_eq!(
        rig.status(&session_of(&ok).expect("session"))["role"],
        "operator"
    );
    // Removed from all groups at the provider: locked out at the next login.
    failed_with(
        &rig.login(claims("s1", "a@example.org", true, &[]), Flaw::None),
        "no_role",
    );

    settings["default_role"] = json!("listener");
    rig.configure(settings);
    let ok = rig.login(claims("s2", "b@example.org", true, &[]), Flaw::None);
    assert_eq!(
        rig.status(&session_of(&ok).expect("session"))["role"],
        "listener"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_users_are_refused_unless_provisioning_is_on() {
    let rig = rig!("noprov");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["auto_provision"] = json!(false);
    rig.configure(settings);
    failed_with(
        &rig.login(
            claims("s1", "a@example.org", true, &["sh-admins"]),
            Flaw::None,
        ),
        "no_account",
    );
    assert_eq!(
        rig.admin("GET", "/api/v1/admin/users", None).json()["users"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

fn set_email(rig: &Rig, user: &str, email: &str) -> i64 {
    let id = make_user_id(rig, user);
    let reply = rig.admin(
        "PATCH",
        &format!("/api/v1/admin/users/{id}"),
        Some(&json!({"email": email})),
    );
    assert_eq!(reply.status, 200, "{reply:?}");
    id
}

fn make_user_id(rig: &Rig, name: &str) -> i64 {
    let reply = rig.admin(
        "POST",
        "/api/v1/admin/users",
        Some(&json!({"username": name, "role": "operator"})),
    );
    assert_eq!(reply.status, 201, "{reply:?}");
    reply.json()["user"]["id"].as_i64().expect("id")
}

#[tokio::test(flavor = "multi_thread")]
async fn linking_by_email_needs_the_switch_and_a_verified_address() {
    let rig = rig!("link");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["auto_provision"] = json!(false);
    settings["sync_roles"] = json!(false);
    rig.configure(settings.clone());
    let id = set_email(&rig, "carol", "carol@example.org");

    // Switch off: nothing links.
    failed_with(
        &rig.login(claims("c1", "carol@example.org", true, &[]), Flaw::None),
        "no_account",
    );

    settings["link_by_email"] = json!(true);
    rig.configure(settings);
    // The provider does not vouch for the address: nothing links.
    failed_with(
        &rig.login(claims("c1", "carol@example.org", false, &[]), Flaw::None),
        "no_account",
    );
    // Verified: linked to the existing account, which keeps its role (sync off).
    let reply = rig.login(claims("c1", "Carol@Example.org", true, &[]), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(
        (me["username"].as_str(), me["role"].as_str()),
        (Some("carol"), Some("operator"))
    );
    assert!(rig.actions().iter().any(|(a, _)| a == "auth.oidc_link"));
    let user = rig
        .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
        .json();
    assert_eq!(user["user"]["oidc"], true);

    // The link is by subject from now on: the same subject with another address still works,
    // and a different subject claiming Carol's address does not take the account over.
    let reply = rig.login(claims("c1", "other@example.org", true, &[]), Flaw::None);
    assert!(session_of(&reply).is_some());
    failed_with(
        &rig.login(
            claims("someone-else", "carol@example.org", true, &[]),
            Flaw::None,
        ),
        "already_linked",
    );

    // A disabled account is never linked.
    let id2 = set_email(&rig, "dave", "dave@example.org");
    let off = rig.admin(
        "PATCH",
        &format!("/api/v1/admin/users/{id2}"),
        Some(&json!({"disabled": true})),
    );
    assert_eq!(off.status, 200, "{off:?}");
    failed_with(
        &rig.login(claims("d1", "dave@example.org", true, &[]), Flaw::None),
        "disabled",
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_admins_are_synced_but_the_last_admin_is_never_demoted() {
    let rig = rig!("sync");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["link_by_email"] = json!(true);
    rig.configure(settings);
    // The setup admin gets an address and links by it; the provider only grants "listener".
    let admin_id = rig.admin("GET", "/api/v1/admin/users", None).json()["users"][0]["id"]
        .as_i64()
        .expect("id");
    let reply = rig.admin(
        "PATCH",
        &format!("/api/v1/admin/users/{admin_id}"),
        Some(&json!({"email": "root@example.org"})),
    );
    assert_eq!(reply.status, 200, "{reply:?}");
    let reply = rig.login(claims("r1", "root@example.org", true, &[]), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["role"], "admin", "the only admin stays admin");
    let denied = rig
        .actions()
        .into_iter()
        .any(|(a, reason)| a == "user.role_change" && reason == "last_admin");
    assert!(denied, "the refused demotion is audited");
}

#[tokio::test(flavor = "multi_thread")]
async fn password_logins_can_be_switched_off_only_with_an_oidc_admin() {
    let rig = rig!("locallogin");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["local_login"] = json!(false);
    // No OIDC admin yet: refused.
    let refused = rig.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
    assert_eq!(refused.status, 409, "{refused:?}");
    assert_eq!(refused.json()["error"], "no_oidc_admin");

    // An admin signs in through OIDC (provisioned from the admin group) ...
    settings["local_login"] = json!(true);
    rig.configure(settings.clone());
    let reply = rig.login(
        claims("a1", "boss@example.org", true, &["sh-admins"]),
        Flaw::None,
    );
    let boss = session_of(&reply).expect("session");
    assert_eq!(rig.status(&boss)["role"], "admin");

    // ... now the switch is allowed.
    settings["local_login"] = json!(false);
    rig.configure(settings.clone());
    let status = http(rig.port, "GET", "/api/v1/auth/status", &[], "").json();
    assert_eq!(status["local_login"], false);
    let local = login(rig.port, ADMIN_USER, ADMIN_PASSWORD);
    assert_eq!(local.status, 403, "{local:?}");
    assert_eq!(local.json()["error"], "local_login_disabled");
    // OIDC keeps working.
    let again = rig.login(
        claims("a1", "boss@example.org", true, &["sh-admins"]),
        Flaw::None,
    );
    assert!(session_of(&again).is_some());

    // If the OIDC admin goes away the password form comes back instead of locking everybody out.
    let users = rig.admin("GET", "/api/v1/admin/users", None).json();
    let boss_id = users["users"]
        .as_array()
        .expect("users")
        .iter()
        .find(|u| u["oidc"] == true)
        .and_then(|u| u["id"].as_i64())
        .expect("oidc admin");
    let off = rig.admin(
        "PATCH",
        &format!("/api/v1/admin/users/{boss_id}"),
        Some(&json!({"disabled": true})),
    );
    assert_eq!(off.status, 200, "{off:?}");
    assert_eq!(login(rig.port, ADMIN_USER, ADMIN_PASSWORD).status, 204);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_admin_api_validates_tests_and_hides_the_secret() {
    let rig = rig!("adminapi");
    let view = rig.admin("GET", "/api/v1/admin/oidc", None).json();
    assert_eq!(view["oidc"]["enabled"], false);
    assert_eq!(view["source"], "database");
    assert_eq!(view["client_secret_set"], true);
    assert!(!view.to_string().contains(CLIENT_SECRET));

    let mut bad = base_settings(&rig.idp, rig.port);
    bad["issuer"] = json!("http://idp.example.org");
    assert_eq!(
        rig.admin("PUT", "/api/v1/admin/oidc", Some(&bad)).status,
        400
    );
    bad["issuer"] = json!(rig.idp.base);
    bad["default_role"] = json!("root");
    assert_eq!(
        rig.admin("PUT", "/api/v1/admin/oidc", Some(&bad)).status,
        400
    );
    bad["default_role"] = json!("listener");
    bad["surprise"] = json!(true);
    assert_eq!(
        rig.admin("PUT", "/api/v1/admin/oidc", Some(&bad)).status,
        400
    );

    rig.configure(base_settings(&rig.idp, rig.port));
    let view = rig.admin("GET", "/api/v1/admin/oidc", None).json();
    assert_eq!(
        view["redirect_url"],
        format!("{}/api/v1/auth/oidc/callback", public_url(rig.port))
    );
    let test = rig.admin("POST", "/api/v1/admin/oidc/test", None).json();
    assert_eq!(test["ok"], true, "{test}");
    assert_eq!(test["issuer"], rig.idp.base);

    // A provider that is not there is an answer, not a server error.
    let mut dead = base_settings(&rig.idp, rig.port);
    dead["issuer"] = json!("http://127.0.0.1:9");
    rig.configure_unchecked(dead);
    let test = rig.admin("POST", "/api/v1/admin/oidc/test", None).json();
    assert_eq!(test["ok"], false);
    // A login with an unreachable provider returns to the login page with a code.
    let reply = http(rig.port, "GET", "/api/v1/auth/oidc/login", &[], "");
    assert_eq!(reply.header("location"), Some("/?oidc_error=unavailable"));

    // Admin only.
    let listener = make_user(rig.port, &rig.admin, "lisa", "listener");
    assert_eq!(
        req(rig.port, "GET", "/api/v1/admin/oidc", Some(&listener), None).status,
        403
    );
    assert_eq!(
        req(rig.port, "GET", "/api/v1/admin/oidc", None, None).status,
        401
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_configuration_wins_and_is_read_only() {
    let Some(db) = TestDb::create("envcfg").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let idp = MockIdp::start().await;
    let port = free_port();
    let (proc, port) = spawn_api_on(&db.url, port, &idp.base);
    wait_ready(port, "api").await;
    let admin = setup_admin(port);
    let view = req(port, "GET", "/api/v1/admin/oidc", Some(&admin), None).json();
    assert_eq!(view["source"], "env");
    assert_eq!(view["oidc"]["enabled"], true);
    assert_eq!(view["oidc"]["name"], "Env IdP");
    let put = req(
        port,
        "PUT",
        "/api/v1/admin/oidc",
        Some(&admin),
        Some(&json!({"enabled": false})),
    );
    assert_eq!(put.status, 409, "{put:?}");
    assert_eq!(put.json()["error"], "managed_by_env");
    let status = http(port, "GET", "/api/v1/auth/status", &[], "").json();
    assert_eq!(status["oidc"]["name"], "Env IdP");

    // A full login through the environment configuration.
    let reply = http(port, "GET", "/api/v1/auth/oidc/login", &[], "");
    let location = reply.header("location").expect("location").to_owned();
    let cookie = reply
        .set_cookie()
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_owned();
    let state = state_of(&location);
    let code = idp.authorize(
        &location,
        claims("e1", "env@example.org", true, &["env-admins"]),
        Flaw::None,
    );
    let done = http(
        port,
        "GET",
        &format!("/api/v1/auth/oidc/callback?code={code}&state={state}"),
        &[("Cookie", &cookie)],
        "",
    );
    let session = session_of(&done).expect("session");
    assert_eq!(
        req(port, "GET", "/api/v1/auth/status", Some(&session), None).json()["role"],
        "admin"
    );
    drop(proc);
}

const BACKCHANNEL: &str = "/api/v1/auth/oidc/backchannel-logout";

const ZITADEL_ROLES: &str = "urn:zitadel:iam:org:project:roles";

/// The ID token claims of a ZITADEL application with its default settings: nothing about the
/// user, and every application of the project plus the project itself as audience.
fn zitadel_token(sub: &str) -> Value {
    json!({
        "sub": sub,
        "aud": ["other-app", common::idp::CLIENT_ID, "third-app", "project-1"],
        "azp": common::idp::CLIENT_ID,
        "client_id": common::idp::CLIENT_ID,
        "amr": ["pwd"],
    })
}

/// What ZITADEL's UserInfo endpoint adds, with the roles granted in the project.
fn zitadel_userinfo(sub: &str, email: &str, roles: &[&str]) -> Value {
    let mut info = json!({
        "sub": sub,
        "name": "Carol",
        "locale": null,
        "updated_at": 1_700_000_000,
        "preferred_username": "carol@home.auth.example",
        "email": email,
        "email_verified": true,
    });
    if !roles.is_empty() {
        let granted: serde_json::Map<String, Value> = roles
            .iter()
            .map(|r| ((*r).to_owned(), json!({"3901": "home.auth.example"})))
            .collect();
        info[ZITADEL_ROLES] = Value::Object(granted);
    }
    info
}

/// Settings for accounts that exist already: matched by email, roles from ZITADEL.
fn zitadel_settings(rig: &Rig) -> Value {
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["auto_provision"] = json!(false);
    settings["link_by_email"] = json!(true);
    settings["default_role"] = json!("");
    settings["accept_audiences_with_azp"] = json!(true);
    settings["admin_groups"] = json!(["admin"]);
    settings["groups_claim"] = json!(ZITADEL_ROLES);
    settings
}

fn last_refusal(rig: &Rig) -> Value {
    rig.admin("GET", "/api/v1/admin/oidc", None).json()["last_refusal"].clone()
}

fn users(rig: &Rig) -> Vec<Value> {
    let reply = rig.admin("GET", "/api/v1/admin/users", None);
    reply.json()["users"].as_array().cloned().expect("users")
}

fn role_of(rig: &Rig, id: i64) -> Value {
    let user = users(rig)
        .into_iter()
        .find(|u| u["id"].as_i64() == Some(id));
    user.expect("user")["role"].clone()
}

/// The details of the latest refused login in the audit log.
fn audited_refusal(rig: &Rig) -> Value {
    let reply = rig.admin("GET", "/api/v1/admin/audit?limit=200", None);
    let events = reply.json()["events"].as_array().cloned().expect("events");
    let event = events
        .into_iter()
        .filter(|e| e["action"] == "auth.oidc_login_failed")
        .max_by_key(|e| e["id"].as_i64());
    event.expect("a refused login")["details"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn claims_missing_from_the_id_token_come_from_userinfo() {
    let rig = rig!("userinfo");
    let id = set_email(&rig, "carol", "carol@example.org");
    rig.idp.set_userinfo(
        200,
        zitadel_userinfo("z1", "Carol@example.org", &["admin", "viewer"]),
    );
    rig.configure(zitadel_settings(&rig));

    let reply = rig.login(zitadel_token("z1"), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["username"], "carol", "{me}");
    assert_eq!(me["role"], "admin", "the role object was read: {me}");
    assert_eq!(rig.idp.userinfo_requests(), 1);
    assert_eq!(last_refusal(&rig), Value::Null);

    // Linked now: the role still follows the provider at the next login.
    rig.idp
        .set_userinfo(200, zitadel_userinfo("z1", "carol@example.org", &[]));
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "no_role");
    assert_eq!(
        role_of(&rig, id),
        "admin",
        "a refused login changes nothing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_login_tells_the_admin_what_is_missing() {
    let rig = rig!("refusal");
    set_email(&rig, "carol", "carol@example.org");
    let mut settings = zitadel_settings(&rig);
    settings["groups_claim"] = json!("groups");

    // No UserInfo endpoint and a bare ID token: nothing to match an account with.
    rig.configure(settings.clone());
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "no_account");
    let refusal = last_refusal(&rig);
    assert_eq!(refusal["code"], "no_account");
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|m| m.contains("no email address")),
        "{refusal}"
    );

    // The account matches, but the roles are in another claim than the configured one.
    rig.idp
        .set_userinfo(200, zitadel_userinfo("z1", "carol@example.org", &["admin"]));
    rig.configure(settings.clone());
    assert_eq!(last_refusal(&rig), Value::Null, "saving clears the note");
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "no_role");
    let refusal = last_refusal(&rig);
    assert_eq!(refusal["code"], "no_role");
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|m| m.contains(ZITADEL_ROLES)),
        "{refusal}"
    );
    assert!(
        refusal["claims"]
            .as_array()
            .is_some_and(|c| c.contains(&json!("email")) && !c.contains(&json!("aud"))),
        "{refusal}"
    );
    assert!(
        !refusal.to_string().contains("home.auth.example"),
        "names of claims, not their values: {refusal}"
    );
    let audited = audited_refusal(&rig);
    assert_eq!(audited["reason"], "no_role");
    assert_eq!(audited["detail"], refusal["message"], "{audited}");

    // The public status says nothing about it.
    let public = req(rig.port, "GET", "/api/v1/auth/status", None, None);
    assert!(!public.body.contains("refus"), "{public:?}");

    // Roles kept here instead of at the provider: the account signs in with the role it has.
    settings["sync_roles"] = json!(false);
    rig.configure(settings);
    let reply = rig.login(zitadel_token("z1"), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["username"], "carol");
    assert_eq!(me["role"], "operator");
    assert_eq!(last_refusal(&rig), Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_token_is_explained_to_the_admin() {
    let rig = rig!("rejected");
    let mut settings = zitadel_settings(&rig);
    settings["accept_audiences_with_azp"] = json!(false);
    let info = zitadel_userinfo("z1", "carol@example.org", &["admin"]);
    rig.idp.set_userinfo(200, info);
    rig.configure(settings);
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "token_invalid");
    let refusal = last_refusal(&rig);
    assert_eq!(refusal["code"], "token_invalid");
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|m| m.contains("not a trusted audience")),
        "{refusal}"
    );
    assert_eq!(rig.idp.userinfo_requests(), 0, "nothing is asked for it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_userinfo_answer_about_somebody_else_is_never_used() {
    let rig = rig!("othersub");
    set_email(&rig, "carol", "carol@example.org");
    rig.idp.set_userinfo(
        200,
        zitadel_userinfo("somebody-else", "carol@example.org", &["admin"]),
    );
    rig.configure(zitadel_settings(&rig));
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "token_invalid");
    assert_eq!(rig.idp.userinfo_requests(), 1);
}

/// Answers that leave the claims unknown: "not now", refused for good, and nothing to read.
fn failing_answers() -> [(u16, Value); 5] {
    [
        (503, json!({})),
        (403, json!({"error": "nope"})),
        (404, json!({})),
        (200, json!("not an object")),
        (200, json!({"email": "carol@example.org"})),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_userinfo_failure_never_changes_a_linked_account() {
    let rig = rig!("uilinked");
    let id = set_email(&rig, "carol", "carol@example.org");
    let mut settings = zitadel_settings(&rig);
    // What somebody without any group gets.
    settings["default_role"] = json!("listener");
    let info = zitadel_userinfo("z1", "carol@example.org", &["admin"]);
    rig.idp.set_userinfo(200, info);
    rig.configure(settings.clone());
    let running = session_of(&rig.login(zitadel_token("z1"), Flaw::None)).expect("session");
    assert_eq!(rig.status(&running)["role"], "admin");

    for (status, body) in failing_answers() {
        rig.idp.set_userinfo(status, body.clone());
        failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "unavailable");
        assert_eq!(role_of(&rig, id), "admin", "HTTP {status} {body}");
        let refusal = last_refusal(&rig);
        assert_eq!(refusal["code"], "unavailable");
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|m| m.contains("UserInfo")),
            "{refusal}"
        );
        assert_eq!(audited_refusal(&rig)["detail"], refusal["message"]);
        assert_eq!(audited_refusal(&rig)["subject"], "z1");
    }
    assert_eq!(rig.status(&running)["role"], "admin", "a running session");

    // With roles kept here nothing depends on the endpoint: it is not even asked.
    settings["sync_roles"] = json!(false);
    rig.configure(settings);
    let asked = rig.idp.userinfo_requests();
    let reply = rig.login(zitadel_token("z1"), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["role"], "admin", "{me}");
    assert_eq!(rig.idp.userinfo_requests(), asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_login_waits_for_the_claims_that_decide_the_account() {
    let rig = rig!("uifirst");
    set_email(&rig, "carol", "carol@example.org");
    let mut settings = zitadel_settings(&rig);
    settings["auto_provision"] = json!(true);
    settings["default_role"] = json!("listener");
    rig.idp.set_userinfo(503, json!({}));
    rig.configure(settings);
    let before = users(&rig).len();
    for (status, body) in failing_answers() {
        rig.idp.set_userinfo(status, body);
        failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "unavailable");
        assert_eq!(users(&rig).len(), before, "no second account for carol");
    }

    let info = zitadel_userinfo("z1", "carol@example.org", &["admin"]);
    rig.idp.set_userinfo(200, info);
    let reply = rig.login(zitadel_token("z1"), Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["username"], "carol", "{me}");
    assert_eq!(me["role"], "admin", "{me}");
    assert_eq!(users(&rig).len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_complete_id_token_makes_userinfo_irrelevant() {
    let rig = rig!("uiskip");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["link_by_email"] = json!(true);
    rig.idp.set_userinfo(503, json!({}));
    rig.configure(settings);
    let token = claims("u1", "dora@example.org", true, &["sh-ops"]);
    let reply = rig.login(token, Flaw::None);
    let me = rig.status(&session_of(&reply).expect("session"));
    assert_eq!(me["role"], "operator", "{me}");
    assert_eq!(rig.idp.userinfo_requests(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn visitors_and_other_users_cannot_hide_why_a_login_was_refused() {
    let rig = rig!("note");
    set_email(&rig, "carol", "carol@example.org");
    set_email(&rig, "dora", "dora@example.org");
    let mut settings = zitadel_settings(&rig);
    settings["groups_claim"] = json!("groups");
    let info = zitadel_userinfo("z1", "carol@example.org", &["admin"]);
    rig.idp.set_userinfo(200, info);
    rig.configure(settings);
    failed_with(&rig.login(zitadel_token("z1"), Flaw::None), "no_role");

    // Anybody can start a login and come back with an error or a made-up code.
    for (query, code) in [
        ("error=access_denied", "provider_denied"),
        ("code=made-up", "unavailable"),
    ] {
        let (location, cookie) = rig.start();
        let state = state_of(&location);
        let reply = rig.callback(&format!("{query}&state={state}"), Some(&cookie));
        failed_with(&reply, code);
        assert_eq!(last_refusal(&rig)["code"], "no_role", "after {query}");
    }

    // Somebody else getting in says nothing about the one who was refused.
    let dora = claims("d1", "dora@example.org", true, &["admin"]);
    assert!(session_of(&rig.login(dora, Flaw::None)).is_some());
    assert_eq!(last_refusal(&rig)["code"], "no_role");

    let mut token = zitadel_token("z1");
    token["groups"] = json!(["admin"]);
    assert!(session_of(&rig.login(token, Flaw::None)).is_some());
    assert_eq!(last_refusal(&rig), Value::Null, "settled");
}

fn with_sid(mut claims: Value, sid: &str) -> Value {
    claims["sid"] = json!(sid);
    claims
}

impl Rig {
    /// Sign in through the provider and return the session cookie.
    fn session(&self, sub: &str, name: &str, sid: &str) -> String {
        let claims = with_sid(claims(sub, &format!("{name}@example.org"), true, &[]), sid);
        session_of(&self.login(claims, Flaw::None)).expect("session")
    }

    fn signed_in(&self, session: &str) -> bool {
        self.status(session)["authenticated"] == true
    }

    fn logout(&self, session: &str) -> Reply {
        req(
            self.port,
            "POST",
            "/api/v1/auth/logout",
            Some(session),
            None,
        )
    }

    fn backchannel(&self, token: &str) -> Reply {
        http(
            self.port,
            "POST",
            BACKCHANNEL,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &format!("logout_token={token}"),
        )
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_of_an_oidc_session_sends_the_browser_to_the_provider() {
    let rig = rig!("rplogout");
    rig.configure(base_settings(&rig.idp, rig.port));
    let view = rig.admin("GET", "/api/v1/admin/oidc", None).json();
    assert_eq!(view["oidc"]["rp_logout"], true);
    assert_eq!(view["oidc"]["backchannel_logout"], true);
    assert_eq!(
        view["post_logout_url"],
        format!("{}/", public_url(rig.port))
    );
    assert_eq!(
        view["backchannel_url"],
        format!("{}{BACKCHANNEL}", public_url(rig.port))
    );
    let test = rig.admin("POST", "/api/v1/admin/oidc/test", None).json();
    assert_eq!(test["end_session"], true, "{test}");

    let session = rig.session(ISS_SUB, "anna", "sid-1");
    assert!(rig.signed_in(&session));
    let out = rig.logout(&session);
    assert_eq!(out.status, 200, "{out:?}");
    let url = out.json()["end_session_url"]
        .as_str()
        .expect("end_session_url")
        .to_owned();
    assert!(url.starts_with(&rig.idp.end_session_endpoint()), "{url}");
    let q: std::collections::HashMap<String, String> = Url::parse(&url)
        .expect("url")
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(
        Some(&q["id_token_hint"]),
        rig.idp.last_id_token().as_ref(),
        "the ID token of the login comes back as hint"
    );
    assert_eq!(q["client_id"], common::idp::CLIENT_ID);
    assert_eq!(
        q["post_logout_redirect_uri"],
        format!("{}/", public_url(rig.port))
    );
    assert!(q["state"].len() >= 16, "{q:?}");
    assert!(
        out.headers
            .iter()
            .any(|(n, v)| n == "set-cookie" && v.starts_with("superhet_session=;")),
        "the session cookie is cleared: {out:?}"
    );
    assert!(!rig.signed_in(&session), "the local session is gone");
    let event = audit(rig.port, &rig.admin, "action=auth.logout");
    assert_eq!(event[0]["details"]["provider_logout"], true, "{event:?}");

    // A password session has no provider to tell.
    let local = login(rig.port, ADMIN_USER, ADMIN_PASSWORD);
    let admin = local.session_cookie().expect("admin session");
    assert_eq!(rig.logout(&admin).status, 204);
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_logout_follows_the_switch_and_the_providers_abilities() {
    let rig = rig!("rpswitch");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["rp_logout"] = json!(false);
    rig.configure(settings);
    let session = rig.session(ISS_SUB, "anna", "sid-1");
    let out = rig.logout(&session);
    assert_eq!(
        out.status, 204,
        "switched off: local sign-out only: {out:?}"
    );
    assert!(!rig.signed_in(&session));

    // On again, but the provider advertises no end session endpoint.
    rig.idp.set_end_session(false);
    rig.configure(base_settings(&rig.idp, rig.port));
    let test = rig.admin("POST", "/api/v1/admin/oidc/test", None).json();
    assert_eq!(test["end_session"], false);
    let session = rig.session(ISS_SUB, "anna", "sid-2");
    assert_eq!(rig.logout(&session).status, 204);

    // And once it does, the next sign-out redirects.
    rig.idp.set_end_session(true);
    rig.configure(base_settings(&rig.idp, rig.port));
    let session = rig.session(ISS_SUB, "anna", "sid-3");
    assert_eq!(rig.logout(&session).status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backchannel_logout_ends_the_matching_sessions_once() {
    let rig = rig!("bclogout");
    rig.configure(base_settings(&rig.idp, rig.port));
    let anna1 = rig.session("sub-anna", "anna", "sid-a1");
    let anna2 = rig.session("sub-anna", "anna", "sid-a2");
    let bob = rig.session("sub-bob", "bob", "sid-b1");
    assert!(rig.signed_in(&anna1) && rig.signed_in(&anna2) && rig.signed_in(&bob));

    // One provider session (sid) ends one Superhet session.
    let token = rig.idp.logout_token(&json!({"sid": "sid-a1"}), false);
    let reply = rig.backchannel(&token);
    assert_eq!(reply.status, 200, "{reply:?}");
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    assert!(!rig.signed_in(&anna1));
    assert!(rig.signed_in(&anna2) && rig.signed_in(&bob));
    assert!(
        rig.signed_in(&rig.admin),
        "password sessions are not touched"
    );

    // The same token again is a replay, and changes nothing.
    let again = rig.backchannel(&token);
    assert_eq!(again.status, 400, "{again:?}");
    assert_eq!(again.json()["error"], "replay");

    // A subject without a session id ends all of that user's sessions, not other users'.
    let token = rig.idp.logout_token(&json!({"sub": "sub-anna"}), false);
    assert_eq!(rig.backchannel(&token).status, 200);
    assert!(!rig.signed_in(&anna2));
    assert!(rig.signed_in(&bob) && rig.signed_in(&rig.admin));

    // A token for a session nobody knows is accepted and ends nothing.
    let token = rig.idp.logout_token(&json!({"sid": "sid-unknown"}), false);
    assert_eq!(rig.backchannel(&token).status, 200);
    assert!(rig.signed_in(&bob));

    let events = audit(rig.port, &rig.admin, "action=auth.oidc_backchannel_logout");
    let ended: Vec<u64> = events
        .iter()
        .filter(|e| e["outcome"] == "ok")
        .map(|e| e["details"]["sessions"].as_u64().unwrap_or(99))
        .collect();
    assert_eq!(ended.len(), 3, "{events:?}");
    assert_eq!(ended.iter().sum::<u64>(), 2, "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_logout_tokens_are_refused_and_end_nothing() {
    let rig = rig!("bcbad");
    rig.configure(base_settings(&rig.idp, rig.port));
    let victim = rig.session("sub-anna", "anna", "sid-a1");

    let idp = &rig.idp;
    let sid = json!({"sid": "sid-a1"});
    let with = |extra: Value| {
        let mut claims = sid.clone();
        claims
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        claims
    };
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "signed with a key the provider does not publish",
            idp.logout_token(&sid, true),
            "signature",
        ),
        (
            "wrong audience",
            idp.logout_token(&with(json!({"aud": "someone-else"})), false),
            "audience",
        ),
        (
            "wrong issuer",
            idp.logout_token(&with(json!({"iss": "https://evil.example"})), false),
            "issuer",
        ),
        (
            "not a logout event",
            idp.logout_token(&with(json!({"events": {"other": {}}})), false),
            "event",
        ),
        (
            "an ID token style nonce",
            idp.logout_token(&with(json!({"nonce": "abc"})), false),
            "nonce",
        ),
        (
            "issued long ago",
            idp.logout_token(&with(json!({"iat": 1_000_000})), false),
            "issued_at",
        ),
        (
            "no iat",
            idp.logout_token(&with(json!({"iat": null})), false),
            "issued_at",
        ),
        (
            "no jti",
            idp.logout_token(&with(json!({"jti": null})), false),
            "no_jti",
        ),
        (
            "neither sub nor sid",
            idp.logout_token(&json!({}), false),
            "no_subject",
        ),
        ("not a JWT", "garbage".to_owned(), "malformed"),
    ];
    // The limiter for failed requests is generous but finite: stay below it.
    for (what, token, code) in cases {
        let reply = rig.backchannel(&token);
        assert_eq!(reply.status, 400, "{what}: {reply:?}");
        assert_eq!(reply.json()["error"], code, "{what}");
        assert!(rig.signed_in(&victim), "{what}: the session survived");
    }

    // Not a form post, or no token in it.
    let token = idp.logout_token(&sid, false);
    let json_post = req(
        rig.port,
        "POST",
        BACKCHANNEL,
        None,
        Some(&json!({"logout_token": token})),
    );
    assert_eq!(json_post.status, 400, "{json_post:?}");
    let empty = http(
        rig.port,
        "POST",
        BACKCHANNEL,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        "other=1",
    );
    assert_eq!(empty.status, 400, "{empty:?}");
    assert!(rig.signed_in(&victim));

    // The valid token still works afterwards (failures did not poison anything).
    assert_eq!(rig.backchannel(&token).status, 200);
    assert!(!rig.signed_in(&victim));

    // Refusals are audited (coalesced, so wait for the row).
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let denied = audit(rig.port, &rig.admin, "action=auth.oidc_backchannel_logout");
    assert!(
        denied.iter().any(|e| e["outcome"] == "denied"),
        "a denied event: {denied:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn backchannel_logout_can_be_switched_off() {
    let rig = rig!("bcoff");
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["backchannel_logout"] = json!(false);
    rig.configure(settings);
    let session = rig.session("sub-anna", "anna", "sid-a1");
    let token = rig.idp.logout_token(&json!({"sid": "sid-a1"}), false);
    let reply = rig.backchannel(&token);
    assert_eq!(reply.status, 400, "{reply:?}");
    assert_eq!(reply.json()["error"], "not_enabled");
    assert!(rig.signed_in(&session));

    // Switched on, the very same token (never consumed) works.
    rig.configure(base_settings(&rig.idp, rig.port));
    assert_eq!(rig.backchannel(&token).status, 200);
    assert!(!rig.signed_in(&session));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_provider_makes_the_backchannel_unavailable() {
    let rig = rig!("bcdead");
    let mut dead = base_settings(&rig.idp, rig.port);
    dead["issuer"] = json!("http://127.0.0.1:9");
    rig.configure_unchecked(dead);
    let token = rig.idp.logout_token(&json!({"sid": "sid-a1"}), false);
    let reply = rig.backchannel(&token);
    assert_eq!(reply.status, 503, "{reply:?}");
}

fn spawn_api_on(db_url: &str, port: u16, issuer: &str) -> (Proc, u16) {
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_superhet-api"));
    command
        .env("SUPERHET_LISTEN", format!("127.0.0.1:{port}"))
        .env("SUPERHET_DATABASE_URL", db_url)
        .env("SUPERHET_SETUP_TOKEN", SETUP_TOKEN)
        .env("SUPERHET_OIDC_ISSUER", issuer)
        .env("SUPERHET_OIDC_CLIENT_ID", common::idp::CLIENT_ID)
        .env("SUPERHET_OIDC_CLIENT_SECRET", CLIENT_SECRET)
        .env("SUPERHET_PUBLIC_URL", public_url(port))
        .env("SUPERHET_OIDC_NAME", "Env IdP")
        .env("SUPERHET_OIDC_ADMIN_GROUPS", "env-admins")
        .env("SUPERHET_OIDC_DEFAULT_ROLE", "listener")
        .env("SUPERHET_OIDC_AUTO_PROVISION", "true")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    (Proc(command.spawn().expect("spawn api")), port)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_environment_configuration_stops_the_api() {
    let Some(db) = TestDb::create("envbad").await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let port = free_port();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_superhet-api"))
        .env("SUPERHET_LISTEN", format!("127.0.0.1:{port}"))
        .env("SUPERHET_DATABASE_URL", &db.url)
        .env("SUPERHET_OIDC_ISSUER", "https://idp.example.org")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn");
    // client id and public URL are missing: refuse to start instead of running half-configured.
    let status = tokio::task::spawn_blocking(move || child.wait().expect("wait"))
        .await
        .expect("join");
    assert!(!status.success());
    let _ = &db;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_issuer_is_corrected_or_refused_and_never_saved_silently() {
    let rig = rig!("issuerhelp");
    let endpoint = format!("{}/oauth/v2/authorize", rig.idp.base);
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["issuer"] = json!(endpoint);

    // Enabled, an endpoint URL where the issuer belongs is corrected because the provider's own
    // document confirms the base; the answer says what was changed.
    let fixed = rig.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
    assert_eq!(fixed.status, 200, "{fixed:?}");
    let fixed = fixed.json();
    assert_eq!(fixed["oidc"]["issuer"], rig.idp.base);
    assert_eq!(fixed["normalized_from"], endpoint);
    assert_eq!(fixed["discovery"]["ok"], true);
    assert!(fixed["discovery"]["endpoints"]["jwks"].is_string());

    // Disabled, the same slip is still caught (and corrected) because it is endpoint-shaped.
    let mut off = settings.clone();
    off["enabled"] = json!(false);
    off["issuer"] = json!(format!("{}/", rig.idp.base));
    let off = rig.admin("PUT", "/api/v1/admin/oidc", Some(&off));
    assert_eq!(off.status, 200, "{off:?}");

    // An issuer nothing answers for is refused with the URL, the status and the reason.
    let wrong = format!("{}/realms/nowhere", rig.idp.base);
    settings["issuer"] = json!(wrong);
    let refused = rig.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
    assert_eq!(refused.status, 400, "{refused:?}");
    let body = refused.json();
    assert_eq!(body["error"], "discovery_failed");
    assert_eq!(body["status"], 404);
    assert!(
        body["url"]
            .as_str()
            .is_some_and(|u| u.ends_with("/realms/nowhere/.well-known/openid-configuration"))
    );
    assert!(body["message"].is_string());
    assert_ne!(
        rig.admin("GET", "/api/v1/admin/oidc", None).json()["oidc"]["issuer"],
        wrong,
        "nothing was stored"
    );

    // Forced, it is saved as typed, with the problem reported next to it.
    let kept = rig.admin("PUT", "/api/v1/admin/oidc?force=true", Some(&settings));
    assert_eq!(kept.status, 200, "{kept:?}");
    let kept = kept.json();
    assert_eq!(kept["oidc"]["issuer"], wrong);
    assert_eq!(kept["discovery"]["ok"], false);
    assert_eq!(kept["discovery"]["status"], 404);
    let endpoint = wrong;

    // The test endpoint says the same; the saved issuer is still the typed one.
    let test = rig.admin("POST", "/api/v1/admin/oidc/test", None).json();
    assert_eq!(test["ok"], false);
    assert_eq!(test["status"], 404);
    // A draft in the body is tested without being saved.
    settings["issuer"] = json!(rig.idp.base);
    let draft = rig
        .admin("POST", "/api/v1/admin/oidc/test", Some(&settings))
        .json();
    assert_eq!(draft["ok"], true, "{draft}");
    assert_eq!(draft["issuer"], rig.idp.base);
    assert!(draft["endpoints"]["authorization"].is_string());
    assert_eq!(
        rig.admin("GET", "/api/v1/admin/oidc", None).json()["oidc"]["issuer"],
        endpoint
    );

    // A person who tries to sign in gets the generic page; the admin sees what happened.
    let reply = http(rig.port, "GET", "/api/v1/auth/oidc/login", &[], "");
    assert_eq!(reply.header("location"), Some("/?oidc_error=unavailable"));
    let view = rig.admin("GET", "/api/v1/admin/oidc", None).json();
    assert_eq!(view["last_error"]["status"], 404);
    assert!(view["last_error"]["at"].as_i64().is_some_and(|t| t > 0));
    assert_eq!(view["last_error"]["issuer"], endpoint);
    let public = http(rig.port, "GET", "/api/v1/auth/status", &[], "").body;
    assert!(
        !public.contains("404") && !public.contains("last_error"),
        "{public}"
    );

    // Once the admin saves a working issuer, the error is gone.
    let fixed = rig.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
    assert_eq!(fixed.status, 200, "{fixed:?}");
    let fixed = fixed.json();
    assert_eq!(fixed["discovery"]["ok"], true);
    assert!(fixed["last_error"].is_null());
}

// ---- connecting and disconnecting identities (docs/adr/0040-oidc-account-linking.md) --------

const LINK: &str = "/api/v1/auth/oidc/link";
const ADMIN_LINK: &str = "/api/v1/admin/oidc/link";

/// The password `make_user` leaves an account with.
fn password_of(name: &str) -> String {
    format!("{name}-{ADMIN_PW2}")
}

fn cookie_of(reply: &Reply) -> String {
    let cookie = reply.set_cookie().expect("binding cookie");
    cookie.split(';').next().expect("pair").to_owned()
}

impl Rig {
    /// A request as a browser on this instance sends it: with `Origin`.
    fn browser(&self, method: &str, path: &str, session: &str, body: Option<Value>) -> Reply {
        let origin = public_url(self.port);
        let mut headers = vec![("Origin", origin.as_str()), ("Cookie", session)];
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        let text = body.map(|b| b.to_string()).unwrap_or_default();
        http(self.port, method, path, &headers, &text)
    }

    /// Start connecting; returns the provider URL and the binding cookie.
    fn start_link(&self, session: &str, password: &str) -> (String, String) {
        let body = json!({"current_password": password});
        let reply = self.browser("POST", LINK, session, Some(body));
        assert_eq!(reply.status, 200, "{reply:?}");
        let url = reply.json()["url"].as_str().expect("url").to_owned();
        (url, cookie_of(&reply))
    }

    /// The whole connect flow in one browser.
    fn connect(&self, session: &str, password: &str, claims: Value) -> Reply {
        let (location, binding) = self.start_link(session, password);
        let state = state_of(&location);
        let code = self.idp.authorize(&location, claims, Flaw::None);
        let cookies = format!("{binding}; {session}");
        self.callback(&format!("code={code}&state={state}"), Some(&cookies))
    }

    fn mine(&self, session: &str) -> Value {
        let reply = req(self.port, "GET", LINK, Some(session), None);
        assert_eq!(reply.status, 200, "{reply:?}");
        reply.json()
    }
}

fn linked(reply: &Reply) {
    assert_eq!(reply.status, 302, "{reply:?}");
    assert_eq!(
        reply.header("location"),
        Some("/?oidc_linked=1"),
        "{reply:?}"
    );
    assert!(
        session_of(reply).is_none() && !format!("{:?}", reply.headers).contains("superhet_session"),
        "connecting never touches the session cookie: {reply:?}"
    );
}

/// Neither provisioning nor linking by address: only an explicit link lets somebody in.
fn manual_only(rig: &Rig) -> Value {
    let mut settings = base_settings(&rig.idp, rig.port);
    settings["auto_provision"] = json!(false);
    settings
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_account_connects_its_identity_and_can_then_use_it() {
    let rig = rig!("connect");
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let password = password_of("anna");
    let identity = claims("sub-anna", "anna@example.org", true, &["sh-admins"]);
    failed_with(&rig.login(identity.clone(), Flaw::None), "no_account");
    assert_eq!(rig.mine(&anna)["identities"], json!([]));

    // No Origin, no session, wrong password: nothing starts.
    let body = json!({"current_password": password});
    let reply = req(rig.port, "POST", LINK, Some(&anna), Some(&body));
    assert_eq!(reply.status, 403, "{reply:?}");
    let reply = rig.browser("POST", LINK, "x=1", Some(body.clone()));
    assert_eq!(reply.status, 401, "{reply:?}");
    let wrong = json!({"current_password": "not the password at all"});
    let reply = rig.browser("POST", LINK, &anna, Some(wrong));
    assert_eq!(reply.status, 401, "{reply:?}");
    assert_eq!(reply.json()["error"], "invalid_credentials");
    assert!(reply.set_cookie().is_none(), "{reply:?}");

    // The provider sends the browser back without the SameSite=Strict session cookie: a page of
    // this origin asks again, and nothing is used up on the way.
    let (location, binding) = rig.start_link(&anna, &password);
    let state = state_of(&location);
    let code = rig.idp.authorize(&location, identity.clone(), Flaw::None);
    let reply = rig.callback(&format!("code={code}&state={state}"), Some(&binding));
    assert_eq!(reply.status, 200, "{reply:?}");
    assert!(reply.body.contains("http-equiv=\"refresh\""), "{reply:?}");
    assert!(reply.body.contains("bounced=1"), "{reply:?}");
    assert!(reply.set_cookie().is_none(), "{reply:?}");
    let reply = rig.callback(
        &format!("state={state}&bounced=1&code={code}"),
        Some(&format!("{binding}; {anna}")),
    );
    linked(&reply);

    let mine = rig.mine(&anna);
    assert_eq!(mine["identities"][0]["subject"], "sub-anna", "{mine}");
    assert_eq!(mine["has_password"], true);
    // Connecting changed no role, although the token carries the admin group.
    assert_eq!(rig.status(&anna)["role"], "operator");
    let reply = rig.login(
        claims("sub-anna", "anna@example.org", true, &["sh-ops"]),
        Flaw::None,
    );
    let sso = session_of(&reply).expect("signed in");
    assert_eq!(rig.status(&sso)["username"], "anna");

    // A second identity for the same account is refused before going to the provider.
    let reply = rig.browser("POST", LINK, &anna, Some(body));
    assert_eq!(reply.json()["error"], "already_linked", "{reply:?}");

    let entries = audit(rig.port, &rig.admin, "action=auth.oidc_link");
    assert!(
        entries
            .iter()
            .any(|e| e["outcome"] == "ok" && e["details"]["by"] == "self"),
        "{entries:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_only_finishes_where_it_started_and_never_takes_over_an_identity() {
    let rig = rig!("connect_guard");
    rig.idp.set_userinfo(
        200,
        json!({"sub": "sub-x", "email": "shown@example.org", "email_verified": true}),
    );
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let bert = make_user(rig.port, &rig.admin, "bert", "listener");
    let identity = claims("sub-x", "x@example.org", true, &[]);

    // Another browser (no binding cookie, or somebody else's), with or without a session.
    for cookies in [anna.clone(), format!("superhet_oidc=nonsense; {anna}")] {
        let (location, _) = rig.start_link(&anna, &password_of("anna"));
        let state = state_of(&location);
        let code = rig.idp.authorize(&location, identity.clone(), Flaw::None);
        let reply = rig.callback(&format!("code={code}&state={state}"), Some(&cookies));
        failed_with(&reply, "invalid_state");
    }
    // Another session of the same account, another account, and none at all.
    let second = login(rig.port, "anna", &password_of("anna"))
        .session_cookie()
        .expect("cookie");
    for session in [Some(second), Some(bert.clone()), None] {
        let (location, binding) = rig.start_link(&anna, &password_of("anna"));
        let state = state_of(&location);
        let code = rig.idp.authorize(&location, identity.clone(), Flaw::None);
        let cookies = match &session {
            Some(session) => format!("{binding}; {session}"),
            None => binding,
        };
        let asked = rig.idp.token_requests();
        let reply = rig.callback(
            &format!("code={code}&state={state}&bounced=1"),
            Some(&cookies),
        );
        failed_with(&reply, "session_changed");
        assert_eq!(rig.idp.token_requests(), asked, "the code was not redeemed");
    }
    // A broken token connects nothing either.
    let (location, binding) = rig.start_link(&anna, &password_of("anna"));
    let state = state_of(&location);
    let code = rig
        .idp
        .authorize(&location, identity.clone(), Flaw::WrongSignature);
    let reply = rig.callback(
        &format!("code={code}&state={state}"),
        Some(&format!("{binding}; {anna}")),
    );
    failed_with(&reply, "token_invalid");
    assert_eq!(rig.mine(&anna)["identities"], json!([]));

    let bare = json!({"sub": "sub-x"});
    linked(&rig.connect(&anna, &password_of("anna"), bare));
    assert_eq!(
        rig.mine(&anna)["identities"][0]["email"],
        "shown@example.org"
    );
    let reply = rig.connect(&bert, &password_of("bert"), identity);
    failed_with(&reply, "identity_in_use");
    assert_eq!(rig.mine(&bert)["identities"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnecting_needs_the_password_and_never_locks_the_person_out() {
    let rig = rig!("disconnect");
    let mut settings = base_settings(&rig.idp, rig.port);
    rig.configure(settings.clone());

    // An account made by single sign-on has no password to fall back on.
    let only_sso = rig.session("sub-o", "otto", "s1");
    let confirm = json!({"current_password": "anything at all, really"});
    let reply = rig.browser("DELETE", LINK, &only_sso, Some(confirm));
    assert_eq!(reply.status, 409, "{reply:?}");
    assert_eq!(reply.json()["error"], "no_password");
    assert_eq!(rig.mine(&only_sso)["has_password"], false);

    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let confirm = json!({"current_password": password_of("anna")});
    let identity = claims("sub-anna", "anna@example.org", true, &[]);
    linked(&rig.connect(&anna, &password_of("anna"), identity.clone()));
    let sso = session_of(&rig.login(identity, Flaw::None)).expect("signed in");

    let reply = req(rig.port, "DELETE", LINK, Some(&anna), Some(&confirm));
    assert_eq!(reply.status, 403, "without Origin: {reply:?}");
    let wrong = json!({"current_password": "not the password at all"});
    let reply = rig.browser("DELETE", LINK, &anna, Some(wrong));
    assert_eq!(reply.status, 401, "{reply:?}");

    // With password sign-in off, disconnecting would lock the person out.
    linked(&rig.connect(
        &rig.admin,
        ADMIN_PASSWORD,
        claims("sub-root", "root@example.org", true, &[]),
    ));
    settings["local_login"] = json!(false);
    rig.configure(settings.clone());
    let reply = rig.browser("DELETE", LINK, &anna, Some(confirm.clone()));
    assert_eq!(reply.json()["error"], "local_login_disabled", "{reply:?}");
    assert_eq!(rig.mine(&anna)["identities"][0]["subject"], "sub-anna");

    settings["local_login"] = json!(true);
    rig.configure(settings);
    let reply = rig.browser("DELETE", LINK, &anna, Some(confirm));
    assert_eq!(reply.status, 204, "{reply:?}");
    assert_eq!(rig.mine(&anna)["identities"], json!([]));
    assert!(!rig.signed_in(&sso), "the single sign-on session ended");
    assert!(rig.signed_in(&anna), "the password session stays");
    let entries = audit(rig.port, &rig.admin, "action=auth.oidc_unlink");
    assert!(
        entries
            .iter()
            .any(|e| e["outcome"] == "ok" && e["details"]["by"] == "self"),
        "{entries:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_links_the_identity_of_a_refused_sign_in() {
    let rig = rig!("admin_link");
    // The token will carry no address: UserInfo is asked for it, for the admin's sake.
    rig.idp.set_userinfo(
        200,
        json!({"sub": "sub-anna", "email": "anna@example.org", "email_verified": true}),
    );
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let id = rig.status(&anna)["user_id"].as_i64().expect("id");
    // The provider sends no address at all.
    let token = |sub: &str| json!({"sub": sub, "name": "Anna Example"});

    failed_with(&rig.login(token("sub-old"), Flaw::None), "no_account");
    let old = last_refusal(&rig);
    failed_with(&rig.login(token("sub-anna"), Flaw::None), "no_account");
    let refusal = last_refusal(&rig);
    assert_eq!(refusal["identity"]["subject"], "sub-anna", "{refusal}");
    assert_eq!(refusal["identity"]["name"], "Anna Example", "{refusal}");
    assert_eq!(
        refusal["identity"]["email"], "anna@example.org",
        "{refusal}"
    );
    // A visitor who never signed in at the provider cannot replace the note.
    let (location, cookie) = rig.start();
    let query = format!("error=access_denied&state={}", state_of(&location));
    failed_with(&rig.callback(&query, Some(&cookie)), "provider_denied");
    assert_eq!(last_refusal(&rig)["id"], refusal["id"]);

    let body = |refusal: &Value| json!({"refusal_id": refusal["id"], "user_id": id});
    for refused in [body(&old), body(&json!({"id": "made-up"}))] {
        let reply = rig.browser("POST", ADMIN_LINK, &rig.admin, Some(refused));
        assert_eq!(reply.json()["error"], "refusal_gone", "{reply:?}");
    }
    // The request cannot name a subject itself.
    let mut typed = body(&refusal);
    typed["subject"] = json!("sub-typed");
    let reply = rig.browser("POST", ADMIN_LINK, &rig.admin, Some(typed));
    assert_eq!(reply.status, 400, "{reply:?}");
    let reply = rig.browser("POST", ADMIN_LINK, &anna, Some(body(&refusal)));
    assert_eq!(reply.status, 403, "not an admin: {reply:?}");
    let text = body(&refusal).to_string();
    let headers = [
        ("Origin", "https://elsewhere.example"),
        ("Cookie", rig.admin.as_str()),
        ("Content-Type", "application/json"),
    ];
    let reply = http(rig.port, "POST", ADMIN_LINK, &headers, &text);
    assert_eq!(reply.status, 403, "foreign Origin: {reply:?}");

    let reply = rig.browser("POST", ADMIN_LINK, &rig.admin, Some(body(&refusal)));
    assert_eq!(reply.status, 204, "{reply:?}");
    assert_eq!(last_refusal(&rig), Value::Null);
    let reply = rig.browser("POST", ADMIN_LINK, &rig.admin, Some(body(&refusal)));
    assert_eq!(
        reply.json()["error"],
        "refusal_gone",
        "used once: {reply:?}"
    );
    let entry = one(rig.port, &rig.admin, "auth.oidc_link");
    assert_eq!(entry["details"]["by"], "admin");

    let sso = session_of(&rig.login(token("sub-anna"), Flaw::None)).expect("signed in");
    assert_eq!(rig.status(&sso)["username"], "anna");

    // The admin sees the link and removes it; the sessions that came from it end.
    let user = rig
        .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
        .json();
    let identity = &user["user"]["identities"][0];
    assert_eq!(identity["subject"], "sub-anna", "{user}");
    assert!(identity["last_login_ms"].is_i64(), "{user}");
    let path = format!("/api/v1/admin/users/{id}/identities/{}", identity["id"]);
    let reply = rig.browser("DELETE", &path, &anna, None);
    assert_eq!(reply.status, 403, "not an admin: {reply:?}");
    let reply = rig.browser("DELETE", &path, &rig.admin, None);
    assert_eq!(reply.status, 204, "{reply:?}");
    assert!(!rig.signed_in(&sso));
    assert!(rig.signed_in(&anna), "the password session is not affected");
    let reply = rig.browser("DELETE", &path, &rig.admin, None);
    assert_eq!(reply.status, 404, "{reply:?}");
    let entry = one(rig.port, &rig.admin, "auth.oidc_unlink");
    assert_eq!(entry["details"]["by"], "admin");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_admin_who_can_sign_in_keeps_the_identity() {
    let rig = rig!("admin_unlink_guard");
    rig.configure(base_settings(&rig.idp, rig.port));
    // An admin who only exists at the provider takes the password admin's role away.
    let claims = claims("sub-root", "root@example.org", true, &["sh-admins"]);
    let root = session_of(&rig.login(claims, Flaw::None)).expect("signed in");
    let password_admin = rig.status(&rig.admin)["user_id"].as_i64().expect("id");
    let id = rig.status(&root)["user_id"].as_i64().expect("id");
    let reply = rig.browser(
        "PATCH",
        &format!("/api/v1/admin/users/{password_admin}"),
        &root,
        Some(json!({"role": "listener"})),
    );
    assert_eq!(reply.status, 200, "{reply:?}");

    let user = rig.browser("GET", &format!("/api/v1/admin/users/{id}"), &root, None);
    let identity = user.json()["user"]["identities"][0]["id"].clone();
    let path = format!("/api/v1/admin/users/{id}/identities/{identity}");
    let reply = rig.browser("DELETE", &path, &root, None);
    assert_eq!(reply.status, 409, "{reply:?}");
    assert_eq!(reply.json()["error"], "last_admin");
    assert!(rig.signed_in(&root));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_on_its_way_gets_no_session_through_a_removed_link() {
    let rig = rig!("unlink_race");
    rig.idp
        .set_userinfo(200, json!({"sub": "sub-anna", "groups": ["sh-ops"]}));
    rig.configure(base_settings(&rig.idp, rig.port));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let id = rig.status(&anna)["user_id"].as_i64().expect("id");
    let identity = claims("sub-anna", "anna@example.org", true, &[]);
    linked(&rig.connect(&anna, &password_of("anna"), identity));

    // Without groups in the token the linked account needs UserInfo, which takes a while.
    rig.idp.delay_userinfo(std::time::Duration::from_secs(3));
    let asked = rig.idp.userinfo_requests();
    let token = json!({"sub": "sub-anna", "email": "anna@example.org", "email_verified": true});
    let reply = std::thread::scope(|scope| {
        let login = scope.spawn(|| rig.login(token, Flaw::None));
        while rig.idp.userinfo_requests() == asked {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let user = rig
            .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
            .json();
        let link = user["user"]["identities"][0]["id"].clone();
        let path = format!("/api/v1/admin/users/{id}/identities/{link}");
        let reply = rig.browser("DELETE", &path, &rig.admin, None);
        assert_eq!(reply.status, 204, "{reply:?}");
        login.join().expect("login")
    });
    failed_with(&reply, "unavailable");
    let user = rig
        .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
        .json();
    assert_eq!(user["user"]["identities"], json!([]), "{user}");
    // Only the password session is left.
    assert_eq!(user["user"]["sessions"], 1, "{user}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_or_a_disable_during_the_exchange_links_nothing() {
    let rig = rig!("link_gone");
    rig.idp.set_userinfo(200, json!({"sub": "sub-x"}));
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let id = rig.status(&anna)["user_id"].as_i64().expect("id");
    let password = password_of("anna");
    // The token has no address, so UserInfo is asked, and takes a while.
    rig.idp.delay_userinfo(std::time::Duration::from_secs(3));

    // Runs `meanwhile` while the callback waits for the provider.
    let connect = |session: &str, meanwhile: &dyn Fn()| {
        let asked = rig.idp.userinfo_requests();
        std::thread::scope(|scope| {
            let flow = scope.spawn(|| rig.connect(session, &password, json!({"sub": "sub-x"})));
            while rig.idp.userinfo_requests() == asked {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            meanwhile();
            flow.join().expect("flow")
        })
    };
    let linked_identities = || {
        let user = rig
            .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
            .json();
        user["user"]["identities"].clone()
    };

    let reply = connect(&anna, &|| {
        assert_eq!(rig.logout(&anna).status, 204);
    });
    failed_with(&reply, "session_changed");
    assert_eq!(linked_identities(), json!([]));

    let again = login(rig.port, "anna", &password)
        .session_cookie()
        .expect("cookie");
    let reply = connect(&again, &|| {
        let path = format!("/api/v1/admin/users/{id}");
        let reply = rig.admin("PATCH", &path, Some(&json!({"disabled": true})));
        assert_eq!(reply.status, 200, "{reply:?}");
    });
    failed_with(&reply, "session_changed");
    assert_eq!(linked_identities(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_used_link_state_cannot_be_replayed() {
    let rig = rig!("link_replay");
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let password = password_of("anna");
    let (location, binding) = rig.start_link(&anna, &password);
    let state = state_of(&location);
    let code = rig
        .idp
        .authorize(&location, json!({"sub": "sub-anna"}), Flaw::None);
    let query = format!("code={code}&state={state}");
    let cookies = format!("{binding}; {anna}");
    linked(&rig.callback(&query, Some(&cookies)));

    let confirm = json!({"current_password": password});
    let reply = rig.browser("DELETE", LINK, &anna, Some(confirm));
    assert_eq!(reply.status, 204, "{reply:?}");
    // The same callback again, with every cookie: used up, so nothing is linked back.
    let asked = rig.idp.token_requests();
    for cookies in [Some(cookies.as_str()), Some(binding.as_str())] {
        failed_with(&rig.callback(&query, cookies), "invalid_state");
    }
    assert_eq!(rig.idp.token_requests(), asked);
    assert_eq!(rig.mine(&anna)["identities"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_linked_at_an_old_issuer_does_not_keep_password_sign_in_off() {
    let rig = rig!("old_issuer");
    let old = MockIdp::start().await;
    let mut settings = base_settings(&old, rig.port);
    settings["auto_provision"] = json!(false);
    rig.configure(settings);
    let anna = make_user(rig.port, &rig.admin, "anna", "admin");
    let (location, binding) = rig.start_link(&anna, &password_of("anna"));
    let code = old.authorize(&location, json!({"sub": "sub-old"}), Flaw::None);
    let query = format!("code={code}&state={}", state_of(&location));
    linked(&rig.callback(&query, Some(&format!("{binding}; {anna}"))));

    // The provider changes. Only an admin linked at the new one may switch passwords off.
    let mut settings = manual_only(&rig);
    settings["local_login"] = json!(false);
    let reply = rig.admin("PUT", "/api/v1/admin/oidc", Some(&settings));
    assert_eq!(reply.json()["error"], "no_oidc_admin", "{reply:?}");
    settings["local_login"] = json!(true);
    rig.configure(settings.clone());
    linked(&rig.connect(&rig.admin, ADMIN_PASSWORD, json!({"sub": "sub-root"})));
    settings["local_login"] = json!(false);
    rig.configure(settings);
    assert_eq!(rig.status(&rig.admin)["local_login"], false);

    let id = rig.status(&rig.admin)["user_id"].as_i64().expect("id");
    let user = rig
        .admin("GET", &format!("/api/v1/admin/users/{id}"), None)
        .json();
    let identity = user["user"]["identities"][0]["id"].clone();
    let path = format!("/api/v1/admin/users/{id}/identities/{identity}");
    let reply = rig.browser("DELETE", &path, &rig.admin, None);
    assert_eq!(reply.status, 204, "{reply:?}");
    assert_eq!(rig.status(&anna)["local_login"], true);
    assert_eq!(login(rig.port, "anna", &password_of("anna")).status, 204);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_reset_disconnects_single_sign_on_when_asked_to() {
    let rig = rig!("reset_sso");
    rig.configure(manual_only(&rig));
    let anna = make_user(rig.port, &rig.admin, "anna", "operator");
    let id = rig.status(&anna)["user_id"].as_i64().expect("id");
    linked(&rig.connect(&anna, &password_of("anna"), json!({"sub": "sub-anna"})));
    let sso = session_of(&rig.login(json!({"sub": "sub-anna"}), Flaw::None)).expect("session");
    let path = format!("/api/v1/admin/users/{id}/password");
    let reply = rig.admin("POST", &path, Some(&json!({"disconnect_sso": true})));
    assert_eq!(reply.status, 200, "{reply:?}");
    assert!(!rig.signed_in(&sso));
    failed_with(
        &rig.login(json!({"sub": "sub-anna"}), Flaw::None),
        "no_account",
    );
    let entry = one(rig.port, &rig.admin, "user.password_reset");
    assert_eq!(entry["details"]["disconnect_sso"], true, "{entry}");
    assert_eq!(entry["details"]["disconnected"], 1, "{entry}");
}
