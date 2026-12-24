//! Why the last sign-in through the provider was refused, in words for the admin page. The
//! person signing in gets a general message only, so without this an admin would have to read
//! the server log to find out which setting is missing.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::config::{Identity, OidcSettings};
use super::link::Denial;
use crate::auth::token;

/// Longest text kept (parts of it come from the provider).
const MAX_TEXT: usize = 600;
/// How long a refusal is worth showing; the audit log has them all.
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// Most claim names kept, and the longest one.
const MAX_CLAIMS: usize = 40;
const MAX_CLAIM_NAME: usize = 128;
/// Most group names quoted.
const MAX_QUOTED: usize = 8;

/// Claims every ID token has for the protocol's sake; they say nothing about the user.
const PROTOCOL_CLAIMS: [&str; 17] = [
    "iss",
    "sub",
    "aud",
    "exp",
    "iat",
    "nbf",
    "jti",
    "nonce",
    "azp",
    "client_id",
    "at_hash",
    "c_hash",
    "s_hash",
    "auth_time",
    "acr",
    "amr",
    "sid",
];

/// The most recent refused sign-in. Kept in memory, for admins only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Refusal {
    /// Unix time.
    pub at: i64,
    /// The code the login page got.
    pub code: &'static str,
    /// The cause, and what can be changed about it.
    pub message: String,
    /// Names (never values) of the claims about the user the provider sent; empty when no token
    /// was accepted.
    pub claims: Vec<String>,
    /// Random id an admin's request names this refusal by.
    pub id: String,
    /// The verified identity that found no account; only for `no_account`.
    pub identity: Option<RefusedIdentity>,
}

/// Who was refused, taken from the verified token. An admin may link it to an account.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RefusedIdentity {
    /// Issuer.
    pub issuer: String,
    /// The provider's `sub`.
    pub subject: String,
    /// The name the provider sent, for the admin to recognise the person.
    pub name: Option<String>,
    /// The address the provider sent.
    pub email: Option<String>,
    /// Whether the provider marks the address as verified.
    pub email_verified: bool,
}

impl RefusedIdentity {
    /// From a verified login. `None` if issuer or subject cannot be stored and shown exactly as
    /// they are (too long, or with control characters).
    #[must_use]
    pub fn new(identity: &Identity, token: &Value, userinfo: Option<&Value>) -> Option<Self> {
        let exact = |raw: &str, max: usize| bounded(raw, max) == raw;
        if !exact(&identity.issuer, 512) || !exact(&identity.subject, 255) {
            return None;
        }
        let name = ["name", "preferred_username"].iter().find_map(|claim| {
            [Some(token), userinfo]
                .into_iter()
                .flatten()
                .find_map(|c| c.get(claim)?.as_str().filter(|v| !v.trim().is_empty()))
        });
        Some(Self {
            issuer: identity.issuer.clone(),
            subject: identity.subject.clone(),
            name: name.map(|n| bounded(n, 128)),
            email: identity.email.as_deref().map(|e| bounded(e, 254)),
            email_verified: identity.email_verified,
        })
    }
}

impl Refusal {
    /// A refusal that happened now.
    #[must_use]
    pub fn new(code: &'static str, message: &str, claims: Vec<String>) -> Self {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0);
        Self {
            at,
            code,
            message: text(message),
            claims,
            // Without randomness there is no id to name, so the identity cannot be linked.
            id: token::generate_token().unwrap_or_default(),
            identity: None,
        }
    }

    /// The same refusal, naming who was refused.
    #[must_use]
    pub fn about(mut self, identity: Option<RefusedIdentity>) -> Self {
        self.identity = identity;
        self
    }
}

#[derive(Debug)]
struct Kept {
    refusal: Refusal,
    /// The refused identity, if a token was accepted.
    subject: Option<String>,
    /// Somebody had signed in at the provider. Any visitor can cause the other failures.
    signed_in: bool,
    since: Instant,
}

/// Holds the last [`Refusal`] for a day, until the same person gets in or the settings change.
#[derive(Debug, Default)]
pub struct LastRefusal(Mutex<Option<Kept>>);

impl LastRefusal {
    /// Remember a refusal of somebody who had signed in at the provider; `subject` if the token
    /// was accepted.
    pub fn note(&self, refusal: Refusal, subject: Option<&str>) {
        self.set(Some(Kept {
            refusal,
            subject: subject.map(str::to_owned),
            signed_in: true,
            since: Instant::now(),
        }));
    }

    /// Remember a failure that a visitor can cause without signing in at the provider. It never
    /// replaces a refusal from [`Self::note`].
    pub fn note_unproven(&self, refusal: Refusal) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot
            .as_ref()
            .is_some_and(|k| k.signed_in && k.since.elapsed() < KEPT_FOR)
        {
            return;
        }
        *slot = Some(Kept {
            refusal,
            subject: None,
            signed_in: false,
            since: Instant::now(),
        });
    }

    /// `subject` got in: drop what was noted about them, or about the provider as a whole. A
    /// refusal of somebody else stays.
    pub fn succeeded(&self, subject: &str) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot
            .as_ref()
            .is_some_and(|k| k.subject.as_deref().is_none_or(|s| s == subject))
        {
            *slot = None;
        }
    }

    /// The identity of the refusal called `id`, if that is still the one shown.
    #[must_use]
    pub fn identity_of(&self, id: &str) -> Option<RefusedIdentity> {
        if id.is_empty() {
            return None;
        }
        self.get().filter(|r| r.id == id)?.identity
    }

    /// Forget the refusal called `id`, unless another one replaced it meanwhile.
    pub fn clear_id(&self, id: &str) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|k| k.refusal.id == id) {
            *slot = None;
        }
    }

    /// Forget it.
    pub fn clear(&self) {
        self.set(None);
    }

    /// The last refusal, if any.
    #[must_use]
    pub fn get(&self) -> Option<Refusal> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|k| k.since.elapsed() < KEPT_FOR)
            .map(|k| k.refusal.clone())
    }

    fn set(&self, value: Option<Kept>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = value;
    }
}

/// At most `max` characters of `raw`, without control characters (a NUL cannot be stored in the
/// audit log), without the marks that reorder text on screen and without characters that take no
/// space (two names would look alike).
fn bounded(raw: &str, max: usize) -> String {
    let mut out: String = raw
        .chars()
        .take(max)
        .filter(|c| {
            !matches!(
                c,
                '\u{00AD}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}'
            )
        })
        .map(|c| match c {
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    if raw.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}

/// A cause fit for the note and the audit log.
#[must_use]
pub fn text(raw: &str) -> String {
    bounded(raw, MAX_TEXT)
}

/// Names of the claims about the user in the ID token and the UserInfo answer.
#[must_use]
pub fn user_claims(token: &Value, userinfo: Option<&Value>) -> Vec<String> {
    let names: BTreeSet<&String> = [Some(token), userinfo]
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .flat_map(serde_json::Map::keys)
        .filter(|name| !PROTOCOL_CLAIMS.contains(&name.as_str()))
        .collect();
    names
        .into_iter()
        .take(MAX_CLAIMS)
        .map(|name| bounded(name, MAX_CLAIM_NAME))
        .collect()
}

/// The cause of `denial` and what an admin can do about it.
#[must_use]
pub fn explain(
    denial: Denial,
    settings: &OidcSettings,
    identity: &Identity,
    claims: &[String],
) -> String {
    let cause = match denial {
        Denial::NoRole => no_role(settings, identity, claims),
        Denial::NoAccount => no_account(settings, identity),
        Denial::Disabled => "The account is disabled here.".to_owned(),
        Denial::AlreadyLinked => "The account with this email address already belongs to another \
                                  identity at this provider."
            .to_owned(),
    };
    text(&cause)
}

fn no_role(settings: &OidcSettings, identity: &Identity, claims: &[String]) -> String {
    let mut text = if identity.groups.is_empty() {
        format!(
            "No role: the provider sent no groups in the claim \"{}\".",
            settings.groups_claim
        )
    } else {
        format!(
            "No role: none of the groups the provider sent ({}) is assigned to a role here.",
            quoted(&identity.groups)
        )
    };
    if identity.groups.is_empty() {
        let similar: Vec<String> = claims
            .iter()
            .filter(|c| **c != settings.groups_claim)
            .filter(|c| {
                let c = c.to_ascii_lowercase();
                c.contains("role") || c.contains("group")
            })
            .cloned()
            .collect();
        if similar.is_empty() {
            text.push_str(
                " Let the provider send the user's groups or roles, or choose a default role.",
            );
        } else {
            text.push_str(&format!(
                " It did send {}: if that has the roles, enter it as the groups claim.",
                quoted(&similar)
            ));
        }
    }
    if settings.sync_roles {
        text.push_str(
            " Existing accounts keep the role they have here if \"Roles follow the provider's \
             groups at every sign-in\" is off.",
        );
    }
    text
}

fn no_account(settings: &OidcSettings, identity: &Identity) -> String {
    if !settings.link_by_email {
        return "This identity is not linked to an account here, and neither linking by email \
                address nor creating accounts is switched on."
            .to_owned();
    }
    match &identity.email {
        None => "The provider sent no email address, so no account could be matched. Check that \
                 the scope \"email\" is requested and granted."
            .to_owned(),
        Some(_) if !identity.email_verified => {
            "The provider does not mark the email address as verified, so it was not used to \
             match an account."
                .to_owned()
        }
        Some(email) => format!("No account here has the email address {email}."),
    }
}

/// `"a", "b"`, shortened.
fn quoted(names: &[String]) -> String {
    let mut text = names
        .iter()
        .take(MAX_QUOTED)
        .map(|n| format!("\"{}\"", bounded(n, 64)))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_QUOTED {
        text.push_str(", …");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ZITADEL_ROLES: &str = "urn:zitadel:iam:org:project:roles";

    fn settings() -> OidcSettings {
        OidcSettings {
            link_by_email: true,
            ..OidcSettings::default()
        }
    }

    fn identity(email: Option<&str>, verified: bool, groups: &[&str]) -> Identity {
        Identity {
            issuer: "https://idp".into(),
            subject: "s1".into(),
            email: email.map(str::to_owned),
            email_verified: verified,
            groups: groups.iter().map(|g| (*g).to_owned()).collect(),
            username: "anna".into(),
        }
    }

    #[test]
    fn characters_without_width_are_removed_and_keep_a_subject_from_being_offered() {
        assert_eq!(text("An\u{200B}na\u{FEFF} \u{2060}B\u{00AD}."), "Anna B.");
        let mut id = identity(None, false, &[]);
        id.subject = "s\u{200D}1".into();
        assert_eq!(RefusedIdentity::new(&id, &json!({}), None), None);
    }

    #[test]
    fn a_missing_groups_claim_is_named_with_the_one_that_was_sent() {
        let id = identity(Some("a@x.org"), true, &[]);
        let claims = vec!["email".to_owned(), ZITADEL_ROLES.to_owned()];
        let text = explain(Denial::NoRole, &settings(), &id, &claims);
        assert!(text.contains("claim \"groups\""), "{text}");
        assert!(text.contains(ZITADEL_ROLES), "{text}");
        assert!(
            text.contains("Roles follow the provider's groups"),
            "{text}"
        );

        let text = explain(Denial::NoRole, &settings(), &id, &claims[..1]);
        assert!(text.contains("choose a default role"), "{text}");
        assert!(!text.contains("It did send"), "{text}");
    }

    #[test]
    fn groups_without_a_role_are_quoted_and_bounded() {
        let many: Vec<String> = (0..50)
            .map(|i| format!("g{i}-{}", "x".repeat(200)))
            .collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let text = explain(
            Denial::NoRole,
            &OidcSettings {
                sync_roles: false,
                ..settings()
            },
            &identity(None, false, &refs),
            &[],
        );
        assert!(text.contains("\"g0-xxx"), "{text}");
        assert!(!text.contains("g20-"), "{text}");
        assert!(!text.contains("Existing accounts keep"), "{text}");
    }

    #[test]
    fn a_missing_account_is_explained_by_what_the_match_lacked() {
        let explain = |s: &OidcSettings, id: &Identity| explain(Denial::NoAccount, s, id, &[]);
        let s = settings();
        assert!(explain(&s, &identity(None, false, &[])).contains("no email address"));
        assert!(explain(&s, &identity(Some("a@x.org"), false, &[])).contains("verified"));
        assert!(explain(&s, &identity(Some("a@x.org"), true, &[])).contains("a@x.org"));
        let off = OidcSettings::default();
        assert!(explain(&off, &identity(Some("a@x.org"), true, &[])).contains("not linked"));
    }

    #[test]
    fn only_names_of_user_claims_are_kept() {
        let token = json!({"iss": "i", "sub": "s", "aud": ["c"], "azp": "c", "email": "a@x.org"});
        let userinfo = json!({"sub": "s", "email": "a@x.org", "name": "Anna"});
        assert_eq!(user_claims(&token, Some(&userinfo)), ["email", "name"]);
        assert_eq!(user_claims(&token, None), ["email"]);
        let wide: serde_json::Map<String, Value> = (0..500)
            .map(|i| (format!("c{i:03}{}", "x".repeat(300)), json!(1)))
            .collect();
        let names = user_claims(&Value::Object(wide), None);
        assert_eq!(names.len(), MAX_CLAIMS);
        assert!(
            names
                .iter()
                .all(|n| n.chars().count() <= MAX_CLAIM_NAME + 1)
        );
    }

    fn refusal(code: &'static str) -> Refusal {
        Refusal::new(code, "why", Vec::new())
    }

    fn kept(last: &LastRefusal) -> Option<&'static str> {
        last.get().map(|r| r.code)
    }

    #[test]
    fn what_a_visitor_can_cause_never_hides_a_real_refusal() {
        let last = LastRefusal::default();
        last.note_unproven(refusal("provider_denied"));
        assert_eq!(kept(&last), Some("provider_denied"), "better than nothing");
        last.note_unproven(refusal("unavailable"));
        assert_eq!(kept(&last), Some("unavailable"));
        last.note(refusal("no_role"), Some("s1"));
        last.note_unproven(refusal("provider_denied"));
        assert_eq!(kept(&last), Some("no_role"));
        last.note(refusal("token_invalid"), None);
        assert_eq!(kept(&last), Some("token_invalid"), "the latest real one");
    }

    #[test]
    fn only_the_refused_person_getting_in_settles_their_refusal() {
        let last = LastRefusal::default();
        last.note(refusal("no_role"), Some("s1"));
        last.succeeded("the-admin-who-came-to-read-it");
        assert_eq!(kept(&last), Some("no_role"));
        last.succeeded("s1");
        assert_eq!(kept(&last), None);
        // About the provider as a whole: anybody getting in shows that it works.
        last.note(refusal("token_invalid"), None);
        last.succeeded("s2");
        assert_eq!(kept(&last), None);
    }

    #[test]
    fn control_and_reordering_characters_are_taken_out() {
        let odd = "a\u{0}b\nc\u{202E}d";
        assert_eq!(text(odd), "a b c d");
        let id = identity(None, false, &[odd]);
        let cause = explain(Denial::NoRole, &settings(), &id, &[]);
        assert!(!cause.chars().any(char::is_control), "{cause}");
    }

    #[test]
    fn the_last_refusal_is_kept_until_cleared_and_bounded() {
        let last = LastRefusal::default();
        assert_eq!(last.get(), None);
        let long = Refusal::new("no_role", &"ü".repeat(5000), vec!["email".into()]);
        last.note(long, Some("s1"));
        let kept = last.get().expect("kept");
        assert_eq!(kept.code, "no_role");
        assert_eq!(kept.message.chars().count(), MAX_TEXT + 1);
        assert!(kept.at > 1_700_000_000);
        last.clear();
        assert_eq!(last.get(), None);
    }
}
