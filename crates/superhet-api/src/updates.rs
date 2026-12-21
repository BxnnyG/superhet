//! Version information and the update check (ADR-0037, `docs/updates.md`).
//!
//! The api knows what it is (`superhet-buildinfo`), asks the GitHub Releases API every six hours
//! whether a newer release exists for the configured channel, and hands an update over to the
//! optional `superhet-updater` service. Everything the check learns is stored in two `settings`
//! documents ([`CONFIG_KEY`]: the admin's choice, [`STATE_KEY`]: `ETag`, schedule, the last
//! releases seen), so a restart neither forgets the schedule nor repeats a request. Every check
//! is a conditional request (`If-None-Match`): an unchanged list costs a `304`.
//!
//! The only host contacted is the one in [`DEFAULT_API_URL`] (`api.github.com`); nothing about
//! the installation is sent except the standard request headers and a `User-Agent` naming the
//! version.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::StatusCode as HttpStatus;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use superhet_buildinfo::{BuildInfo, Kind, Version};
use superhet_db::{PgPool, settings};

/// `settings` key of the admin's choice.
pub const CONFIG_KEY: &str = "update_check";
/// `settings` key of the schedule and the releases seen last.
pub const STATE_KEY: &str = "update_check_state";

/// The repository whose releases are checked.
pub const DEFAULT_API_URL: &str = "https://api.github.com/repos/BxnnyG/superhet";
/// Where release notes live (the link in the UI).
const RELEASE_PAGE: &str = "https://github.com/BxnnyG/superhet/releases/tag/";
/// Where the install script of a release is downloaded from (manual update commands).
const RELEASE_DOWNLOAD: &str = "https://github.com/BxnnyG/superhet/releases/download/";

const HOUR_MS: i64 = 3_600_000;
/// Time between two checks.
const INTERVAL_MS: i64 = 6 * HOUR_MS;
/// Spread added to every schedule so that many installations do not line up.
const JITTER_MS: i64 = HOUR_MS / 2;
/// First delay after a failed check; doubled per failure, capped by [`INTERVAL_MS`].
const BACKOFF_BASE_MS: i64 = 15 * 60_000;
/// How often the scheduler looks at the clock (a cheap settings read).
const TICK: Duration = Duration::from_secs(300);
/// Releases asked for, and kept.
const PER_PAGE: u32 = 15;
const KEEP_RELEASES: usize = 10;
/// Release notes are cut at this many characters.
const MAX_BODY_CHARS: usize = 8000;
/// A reply larger than this is refused.
const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
/// Manual checks are throttled to one per this long.
const MANUAL_GAP: Duration = Duration::from_secs(10);

/// Which releases an installation is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Follow the kind of the running build.
    Auto,
    /// Stable releases only.
    Stable,
    /// Newest release including pre-releases.
    Prerelease,
}

impl Channel {
    /// API name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
        }
    }

    /// Parse an API name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Auto, Self::Stable, Self::Prerelease]
            .into_iter()
            .find(|c| c.name() == name)
    }

    /// Resolve `auto`: a stable build follows stable releases, everything else (pre-releases,
    /// edge and dev builds) also sees pre-releases.
    #[must_use]
    pub fn resolve(self, build: &BuildInfo) -> Self {
        match self {
            Self::Auto => {
                let stable = build.kind == Kind::Release
                    && Version::parse(build.version).is_some_and(|v| !v.is_prerelease());
                if stable {
                    Self::Stable
                } else {
                    Self::Prerelease
                }
            }
            other => other,
        }
    }
}

/// What the admin chose.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    /// `None` = never set (on).
    pub enabled: Option<bool>,
    /// `auto`, `stable` or `prerelease`; empty = `auto`.
    pub channel: String,
}

impl Config {
    fn channel(&self) -> Channel {
        Channel::parse(&self.channel).unwrap_or(Channel::Auto)
    }
}

/// One GitHub release as far as the UI needs it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Release {
    /// Git tag, e.g. `v0.1.0-alpha.5`.
    pub tag: String,
    /// Version without the `v`.
    pub version: String,
    pub name: String,
    pub prerelease: bool,
    /// Publication time, RFC 3339 as GitHub sends it.
    pub published_at: String,
    /// Release notes (Markdown), cut at [`MAX_BODY_CHARS`].
    pub body: String,
}

/// Schedule, validators and the releases seen last.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    pub etag: Option<String>,
    pub last_attempt_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    /// Message of the last failed check, empty after a success.
    pub last_error: String,
    pub failures: u32,
    pub next_run_ms: Option<i64>,
    /// Newest first.
    pub releases: Vec<Release>,
}

/// Settings of the optional `superhet-updater` service.
#[derive(Debug, Clone)]
struct UpdaterConf {
    url: String,
    token: String,
}

/// Where the pre-update backup goes (same variables as the scheduled backup of the worker).
#[derive(Debug, Clone)]
pub struct BackupConf {
    /// Target directory.
    pub dir: std::path::PathBuf,
    /// Seal the archive.
    pub passphrase: Option<String>,
    /// Include password hashes and secrets (only sensible together with a passphrase).
    pub credentials: bool,
}

struct Inner {
    pool: Option<PgPool>,
    http: reqwest::Client,
    api_url: String,
    /// `SUPERHET_UPDATE_CHECK`: `Some(false)` = off, `Some(true)` = on, `None` = the admin decides.
    lock: Option<bool>,
    updater: Option<UpdaterConf>,
    backup: BackupConf,
    build: BuildInfo,
    last_manual: std::sync::Mutex<Option<Instant>>,
    /// Held while an update is being handed over (a double click must not start two).
    apply: tokio::sync::Mutex<()>,
}

/// The update check and the link to the updater, shared by the scheduler and the admin routes.
#[derive(Clone)]
pub struct Updates(Arc<Inner>);

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn flag(value: Option<&str>) -> bool {
    matches!(
        value.map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

impl Updates {
    /// Read the settings from the environment (`SUPERHET_UPDATE_CHECK`, `SUPERHET_UPDATE_API_URL`,
    /// `SUPERHET_UPDATER_URL`, `SUPERHET_UPDATER_TOKEN`, `SUPERHET_UPDATE_BACKUP_DIR`,
    /// `SUPERHET_BACKUP_PASSPHRASE`, `SUPERHET_BACKUP_CREDENTIALS`).
    #[must_use]
    pub fn from_env(pool: Option<PgPool>) -> Self {
        let lock = match env("SUPERHET_UPDATE_CHECK")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            Some("off" | "false" | "0" | "no") => Some(false),
            Some("on" | "true" | "1" | "yes") => Some(true),
            Some(other) => {
                tracing::warn!(
                    value = other,
                    "SUPERHET_UPDATE_CHECK must be on or off; ignored"
                );
                None
            }
            None => None,
        };
        let updater = match (env("SUPERHET_UPDATER_URL"), env("SUPERHET_UPDATER_TOKEN")) {
            (Some(url), Some(token)) => Some(UpdaterConf {
                url: url.trim_end_matches('/').to_owned(),
                token,
            }),
            _ => None,
        };
        let backup = BackupConf {
            dir: env("SUPERHET_UPDATE_BACKUP_DIR")
                .map_or_else(|| "/data/backups".into(), std::path::PathBuf::from),
            passphrase: env("SUPERHET_BACKUP_PASSPHRASE"),
            credentials: flag(env("SUPERHET_BACKUP_CREDENTIALS").as_deref()),
        };
        Self::new(
            pool,
            env("SUPERHET_UPDATE_API_URL").map_or_else(
                || DEFAULT_API_URL.to_owned(),
                |u| u.trim_end_matches('/').to_owned(),
            ),
            lock,
            updater,
            backup,
            superhet_buildinfo::current(),
        )
    }

    fn new(
        pool: Option<PgPool>,
        api_url: String,
        lock: Option<bool>,
        updater: Option<UpdaterConf>,
        backup: BackupConf,
        build: BuildInfo,
    ) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .user_agent(format!("superhet/{}", build.version))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self(Arc::new(Inner {
            pool,
            http,
            api_url,
            lock,
            updater,
            backup,
            build,
            last_manual: std::sync::Mutex::new(None),
            apply: tokio::sync::Mutex::new(()),
        }))
    }

    /// The identity of the running build.
    #[must_use]
    pub fn build(&self) -> &BuildInfo {
        &self.0.build
    }

    pub(crate) fn pool(&self) -> Option<&PgPool> {
        self.0.pool.as_ref()
    }

    /// Held while an update is handed over; `None` when one is already being started.
    pub(crate) fn apply_gate(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.0.apply.try_lock().ok()
    }

    pub(crate) fn backup_conf(&self) -> &BackupConf {
        &self.0.backup
    }

    /// `Some` when `SUPERHET_UPDATE_CHECK` fixes the switch.
    #[must_use]
    pub fn lock(&self) -> Option<bool> {
        self.0.lock
    }

    /// The admin's choice (defaults when never set).
    ///
    /// # Errors
    /// Database failures.
    pub async fn config(&self) -> Result<Config, superhet_db::Error> {
        let Some(pool) = self.pool() else {
            return Ok(Config::default());
        };
        Ok(settings::get(pool, CONFIG_KEY)
            .await?
            .and_then(|doc| serde_json::from_value(doc).ok())
            .unwrap_or_default())
    }

    /// Store the admin's choice.
    ///
    /// # Errors
    /// Database failures.
    pub async fn put_config(&self, config: &Config, by: &str) -> Result<(), superhet_db::Error> {
        let Some(pool) = self.pool() else {
            return Ok(());
        };
        let doc = serde_json::to_value(config).unwrap_or(Value::Null);
        settings::put(pool, CONFIG_KEY, &doc, by).await
    }

    /// Whether checks run: the environment lock, else the admin's switch (default on).
    #[must_use]
    pub fn enabled(&self, config: &Config) -> bool {
        self.0.lock.or(config.enabled).unwrap_or(true)
    }

    /// The schedule document (defaults when absent or unreadable).
    ///
    /// # Errors
    /// Database failures.
    pub async fn state(&self) -> Result<State, superhet_db::Error> {
        let Some(pool) = self.pool() else {
            return Ok(State::default());
        };
        Ok(settings::get(pool, STATE_KEY)
            .await?
            .and_then(|doc| serde_json::from_value(doc).ok())
            .unwrap_or_default())
    }

    async fn save_state(&self, state: &State) {
        let Some(pool) = self.pool() else { return };
        let doc = serde_json::to_value(state).unwrap_or(Value::Null);
        if let Err(err) = settings::put(pool, STATE_KEY, &doc, "system").await {
            tracing::warn!(%err, "update check: cannot store the state");
        }
    }

    /// Ask GitHub now. Stores the outcome and schedules the next check.
    ///
    /// # Errors
    /// The message of a failed check (also stored in the state).
    pub async fn check(&self) -> Result<State, String> {
        let mut state = self.state().await.map_err(|e| e.to_string())?;
        let now = crate::adsb::now_ms();
        state.last_attempt_ms = Some(now);
        match self.fetch(state.etag.as_deref()).await {
            Ok(Fetched::NotModified) => {}
            Ok(Fetched::Releases { etag, releases }) => {
                state.etag = etag;
                state.releases = releases;
            }
            Err(message) => {
                state.failures = state.failures.saturating_add(1);
                state.last_error.clone_from(&message);
                state.next_run_ms = Some(now + backoff_ms(state.failures) + jitter(JITTER_MS) / 10);
                self.save_state(&state).await;
                return Err(message);
            }
        }
        state.failures = 0;
        state.last_error.clear();
        state.last_success_ms = Some(now);
        state.next_run_ms = Some(now + INTERVAL_MS + jitter(JITTER_MS));
        self.save_state(&state).await;
        Ok(state)
    }

    /// A manual check, throttled. `Ok(None)` when the last one was seconds ago.
    ///
    /// # Errors
    /// See [`Updates::check`].
    pub async fn check_manual(&self) -> Result<Option<State>, String> {
        {
            let mut last = self
                .0
                .last_manual
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if last.is_some_and(|t| t.elapsed() < MANUAL_GAP) {
                return Ok(None);
            }
            *last = Some(Instant::now());
        }
        self.check().await.map(Some)
    }

    async fn fetch(&self, etag: Option<&str>) -> Result<Fetched, String> {
        let url = format!("{}/releases?per_page={PER_PAGE}", self.0.api_url);
        let mut request = self
            .0
            .http
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("cannot reach the release server: {}", short(&e.to_string())))?;
        let status = response.status();
        if status == HttpStatus::NOT_MODIFIED {
            return Ok(Fetched::NotModified);
        }
        if !status.is_success() {
            let hint = if status == HttpStatus::FORBIDDEN || status == HttpStatus::TOO_MANY_REQUESTS
            {
                " (rate limited, will retry later)"
            } else {
                ""
            };
            return Err(format!(
                "the release server answered HTTP {}{hint}",
                status.as_u16()
            ));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_REPLY_BYTES as u64)
        {
            return Err("the release list is too large".into());
        }
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = response
            .bytes()
            .await
            .map_err(|e| format!("cannot read the release list: {}", short(&e.to_string())))?;
        if bytes.len() > MAX_REPLY_BYTES {
            return Err("the release list is too large".into());
        }
        let releases = parse_releases(&bytes)?;
        Ok(Fetched::Releases { etag, releases })
    }

    /// Everything the About card shows about the check.
    ///
    /// # Errors
    /// Database failures.
    pub async fn describe(&self) -> Result<Value, superhet_db::Error> {
        let config = self.config().await?;
        let state = self.state().await?;
        let enabled = self.enabled(&config);
        let channel = config.channel().resolve(&self.0.build);
        let newer = self.newer(&state, channel);
        let latest = newer.first().map(|r| r.version.clone());
        let next = if enabled { state.next_run_ms } else { None };
        let build = &self.0.build;
        Ok(json!({
            "v": 1,
            "build": {
                "version": build.version,
                "git_sha": build.git_sha,
                "build_date": build.build_date,
                "kind": build.kind.name(),
                "release_url": format!("{RELEASE_PAGE}v{}", build.version.split('+').next().unwrap_or(build.version)),
            },
            "check": {
                "enabled": enabled,
                "locked": self.0.lock.is_some(),
                "channel": channel.name(),
                "configured_channel": config.channel().name(),
                "last_attempt_ms": state.last_attempt_ms,
                "last_success_ms": state.last_success_ms,
                "last_error": state.last_error,
                "next_run_ms": next,
                "source": "api.github.com",
            },
            "update_available": !newer.is_empty(),
            "latest": latest,
            "newer": newer,
            "release_url_prefix": RELEASE_PAGE,
            "commands": latest.as_deref().map(manual_commands).unwrap_or_default(),
        }))
    }

    /// Releases of the channel that are newer than this build, newest first (empty for an edge
    /// build: it is built from `main` and always ahead of the releases).
    #[must_use]
    pub fn newer(&self, state: &State, channel: Channel) -> Vec<Release> {
        let build = &self.0.build;
        if build.kind == Kind::Edge {
            return Vec::new();
        }
        let Some(current) = Version::parse(build.version) else {
            return Vec::new();
        };
        let mut found: Vec<(Version, &Release)> = state
            .releases
            .iter()
            .filter(|r| channel != Channel::Stable || !r.prerelease)
            .filter_map(|r| Some((Version::parse(&r.version)?, r)))
            .filter(|(v, _)| *v > current)
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0));
        found.into_iter().map(|(_, r)| r.clone()).collect()
    }

    /// The release an update would install (the newest of the channel), if any.
    ///
    /// # Errors
    /// Database failures.
    pub async fn offered(&self) -> Result<Option<Release>, superhet_db::Error> {
        let config = self.config().await?;
        let state = self.state().await?;
        let channel = config.channel().resolve(&self.0.build);
        Ok(self.newer(&state, channel).into_iter().next())
    }

    // ----------------------------------------------------------------------------- updater

    /// Whether the updater service is configured at all (URL and token).
    #[must_use]
    pub fn updater_configured(&self) -> bool {
        self.0.updater.is_some()
    }

    /// Ask the updater for its status; `Err` is a short reason (unreachable, wrong token, ...).
    ///
    /// # Errors
    /// The updater is not configured or does not answer sensibly.
    pub async fn updater_status(&self) -> Result<Value, String> {
        self.updater_call("GET", "/v1/status", None)
            .await
            .map(|(_, v)| v)
    }

    /// Ask the updater to start an update to `version`. Returns the HTTP status and body of the
    /// updater's answer.
    ///
    /// # Errors
    /// The updater is not configured or unreachable.
    pub async fn updater_start(&self, version: &str) -> Result<(u16, Value), String> {
        self.updater_call("POST", "/v1/update", Some(json!({"version": version})))
            .await
    }

    /// The updater's current job (or `null`).
    ///
    /// # Errors
    /// The updater is not configured or unreachable.
    pub async fn updater_job(&self) -> Result<Value, String> {
        self.updater_call("GET", "/v1/job", None)
            .await
            .map(|(_, v)| v)
    }

    async fn updater_call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, Value), String> {
        let conf = self
            .0
            .updater
            .as_ref()
            .ok_or("the updater is not configured")?;
        let url = format!("{}{path}", conf.url);
        let mut request = if method == "POST" {
            self.0.http.post(&url)
        } else {
            self.0.http.get(&url)
        };
        request = request
            .bearer_auth(&conf.token)
            .timeout(Duration::from_secs(5));
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        let response = request.send().await.map_err(|e| {
            tracing::warn!(err = %e, "updater unreachable");
            "the updater service does not answer".to_owned()
        })?;
        let status = response.status().as_u16();
        let bytes = response
            .bytes()
            .await
            .map_err(|_| "the updater answer was cut off".to_owned())?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status == 401 || status == 403 {
            return Err("the updater refused the token (SUPERHET_UPDATER_TOKEN differs)".into());
        }
        Ok((status, value))
    }
}

enum Fetched {
    NotModified,
    Releases {
        etag: Option<String>,
        releases: Vec<Release>,
    },
}

/// Cut an error text so it stays one readable line.
fn short(text: &str) -> String {
    text.chars().take(160).collect()
}

/// Delay after `failures` failed checks in a row: 15 min, 30 min, 1 h ... capped at the interval.
#[must_use]
pub fn backoff_ms(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1).min(10);
    (BACKOFF_BASE_MS << doublings).min(INTERVAL_MS)
}

/// A random number in `0..max`.
fn jitter(max: i64) -> i64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_err() || max <= 0 {
        return 0;
    }
    i64::try_from(u64::from_le_bytes(bytes) % u64::try_from(max).unwrap_or(1)).unwrap_or(0)
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    published_at: Option<String>,
}

/// Turn the GitHub answer into the releases we keep: no drafts, only tags that are versions,
/// newest first, notes cut.
fn parse_releases(bytes: &[u8]) -> Result<Vec<Release>, String> {
    let raw: Vec<RawRelease> = serde_json::from_slice(bytes)
        .map_err(|_| "the release list is not valid JSON".to_owned())?;
    let mut parsed: Vec<(Version, Release)> = raw
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = Version::parse(&r.tag_name)?;
            let text = r
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&r.tag_name)
                .to_owned();
            // The tag becomes part of a path and a command line, and of an image tag: the same plain
            // version characters the updater accepts (no `+` build metadata, not a Docker tag).
            if text.len() > 64
                || !text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            {
                return None;
            }
            Some((
                version,
                Release {
                    tag: format!("v{text}"),
                    version: text,
                    name: r.name.unwrap_or_default().chars().take(200).collect(),
                    prerelease: r.prerelease,
                    published_at: r
                        .published_at
                        .unwrap_or_default()
                        .chars()
                        .take(40)
                        .collect(),
                    body: r
                        .body
                        .unwrap_or_default()
                        .chars()
                        .take(MAX_BODY_CHARS)
                        .collect(),
                },
            ))
        })
        .collect();
    parsed.sort_by(|a, b| b.0.cmp(&a.0));
    parsed.truncate(KEEP_RELEASES);
    Ok(parsed.into_iter().map(|(_, r)| r).collect())
}

/// The shell commands that update an installation by hand to `version`.
fn manual_commands(version: &str) -> Vec<String> {
    vec![
        "cd <your Superhet install directory>   # the one with compose.yaml and .env".to_owned(),
        format!(
            "curl -fsSL {RELEASE_DOWNLOAD}v{version}/install.sh | SUPERHET_VERSION=v{version} sh -s -- --update"
        ),
    ]
}

/// Start the scheduler: it looks at the schedule every few minutes for as long as the api runs.
pub fn spawn(updates: Updates) {
    if updates.pool().is_none() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn(async move {
        // Let the api finish starting before the first look.
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            tick(&updates).await;
            tokio::time::sleep(TICK).await;
        }
    });
}

async fn tick(updates: &Updates) {
    let (Ok(config), Ok(state)) = (updates.config().await, updates.state().await) else {
        return;
    };
    if !updates.enabled(&config) {
        return;
    }
    let now = crate::adsb::now_ms();
    if state.next_run_ms.is_some_and(|due| due > now) {
        return;
    }
    match updates.check().await {
        Ok(_) => tracing::info!("update check finished"),
        Err(message) => tracing::warn!(%message, "update check failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(version: &'static str, kind: Kind) -> BuildInfo {
        BuildInfo {
            version,
            git_sha: "0123456789abcdef",
            build_date: "2026-01-01",
            kind,
        }
    }

    fn updates(version: &'static str, kind: Kind) -> Updates {
        Updates::new(
            None,
            DEFAULT_API_URL.into(),
            None,
            None,
            BackupConf {
                dir: "/tmp".into(),
                passphrase: None,
                credentials: false,
            },
            build(version, kind),
        )
    }

    fn release(version: &str, prerelease: bool) -> Release {
        Release {
            tag: format!("v{version}"),
            version: version.into(),
            prerelease,
            ..Release::default()
        }
    }

    fn state(releases: Vec<Release>) -> State {
        State {
            releases,
            ..State::default()
        }
    }

    #[test]
    fn channels_parse_and_auto_follows_the_build() {
        for c in [Channel::Auto, Channel::Stable, Channel::Prerelease] {
            assert_eq!(Channel::parse(c.name()), Some(c));
        }
        assert_eq!(Channel::parse("nightly"), None);
        assert_eq!(
            Channel::Auto.resolve(&build("1.0.0", Kind::Release)),
            Channel::Stable
        );
        assert_eq!(
            Channel::Auto.resolve(&build("1.0.0-rc.1", Kind::Release)),
            Channel::Prerelease
        );
        assert_eq!(
            Channel::Auto.resolve(&build("1.0.0+dev", Kind::Dev)),
            Channel::Prerelease
        );
        assert_eq!(
            Channel::Stable.resolve(&build("1.0.0-rc.1", Kind::Release)),
            Channel::Stable
        );
    }

    #[test]
    fn newer_respects_channel_and_version_order() {
        let u = updates("0.1.0-alpha.3", Kind::Release);
        let s = state(vec![
            release("0.1.0-alpha.5", true),
            release("0.1.0-alpha.4", true),
            release("0.1.0-alpha.3", true),
            release("0.1.0-alpha.2", true),
        ]);
        let versions = |c| {
            u.newer(&s, c)
                .into_iter()
                .map(|r| r.version)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            versions(Channel::Prerelease),
            ["0.1.0-alpha.5", "0.1.0-alpha.4"]
        );
        assert!(versions(Channel::Stable).is_empty());
        let s = state(vec![
            release("0.1.0", false),
            release("0.1.0-alpha.9", true),
        ]);
        assert_eq!(
            u.newer(&s, Channel::Stable)
                .first()
                .map(|r| r.version.clone()),
            Some("0.1.0".to_owned())
        );
    }

    #[test]
    fn an_edge_build_is_never_offered_a_release() {
        let u = updates("0.1.0-edge", Kind::Edge);
        let s = state(vec![release("9.0.0", false)]);
        assert!(u.newer(&s, Channel::Stable).is_empty());
    }

    #[test]
    fn dev_builds_compare_without_build_metadata() {
        let u = updates("0.1.0+dev", Kind::Dev);
        let s = state(vec![release("0.1.0", false), release("0.1.1", false)]);
        let found = u.newer(&s, Channel::Stable);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, "0.1.1");
    }

    #[test]
    fn github_answer_is_filtered_sorted_and_cut() {
        let long = "x".repeat(MAX_BODY_CHARS + 100);
        let doc = json!([
            {"tag_name": "v0.1.0-alpha.1", "name": "one", "body": "a", "prerelease": true, "draft": false, "published_at": "2026-01-01T00:00:00Z"},
            {"tag_name": "v0.1.0-alpha.2", "name": "two", "body": long, "prerelease": true, "draft": false},
            {"tag_name": "v0.2.0", "name": "draft", "draft": true},
            {"tag_name": "nightly", "name": "not a version"},
            {"tag_name": "v1.0.0-a b", "name": "space"},
            {"tag_name": "v0.1.0-alpha.2;rm", "name": "shell"},
            {"tag_name": "v1.0.0+build.5", "name": "build metadata"},
            {"tag_name": "v1.0.0-ünï", "name": "unicode"},
        ]);
        let releases = parse_releases(doc.to_string().as_bytes()).expect("parse");
        let versions: Vec<_> = releases.iter().map(|r| r.version.as_str()).collect();
        assert_eq!(versions, ["0.1.0-alpha.2", "0.1.0-alpha.1"]);
        assert_eq!(releases[0].body.chars().count(), MAX_BODY_CHARS);
        assert_eq!(releases[1].tag, "v0.1.0-alpha.1");
        assert!(parse_releases(b"{}").is_err());
    }

    #[test]
    fn backoff_doubles_up_to_the_interval() {
        assert_eq!(backoff_ms(1), 15 * 60_000);
        assert_eq!(backoff_ms(2), 30 * 60_000);
        assert_eq!(backoff_ms(20), INTERVAL_MS);
    }

    #[test]
    fn lock_and_switch_decide_whether_checks_run() {
        let mut u = updates("0.1.0", Kind::Release);
        let off = Config {
            enabled: Some(false),
            channel: String::new(),
        };
        assert!(u.enabled(&Config::default()));
        assert!(!u.enabled(&off));
        Arc::get_mut(&mut u.0).expect("unique").lock = Some(true);
        assert!(u.enabled(&off));
        Arc::get_mut(&mut u.0).expect("unique").lock = Some(false);
        assert!(!u.enabled(&Config::default()));
    }

    /// A stand-in for the GitHub API: one release list with an `ETag`, `304` on a match.
    async fn mock_github(hits: Arc<std::sync::atomic::AtomicU32>) -> String {
        use axum::{Router, http::HeaderMap, response::IntoResponse, routing::get};
        let app = Router::new().route(
            "/releases",
            get(move |headers: HeaderMap| {
                let hits = hits.clone();
                async move {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if headers.get("if-none-match").and_then(|v| v.to_str().ok()) == Some("\"abc\"") {
                        return axum::http::StatusCode::NOT_MODIFIED.into_response();
                    }
                    (
                        [("etag", "\"abc\""), ("content-type", "application/json")],
                        json!([{"tag_name": "v9.9.9", "name": "Nine", "body": "## Changes\n- x", "prerelease": false, "draft": false}]).to_string(),
                    )
                        .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_check_sends_the_etag_and_understands_not_modified() {
        let hits = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let mut u = updates("0.1.0", Kind::Release);
        Arc::get_mut(&mut u.0).expect("unique").api_url = mock_github(hits.clone()).await;
        let Fetched::Releases { etag, releases } = u.fetch(None).await.expect("first") else {
            panic!("expected a list");
        };
        assert_eq!(etag.as_deref(), Some("\"abc\""));
        assert_eq!(releases[0].version, "9.9.9");
        assert!(matches!(
            u.fetch(etag.as_deref()).await.expect("second"),
            Fetched::NotModified
        ));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        let state = u.check().await.expect("check without a store");
        assert_eq!(state.releases.len(), 1);
        assert_eq!(u.newer(&state, Channel::Stable).len(), 1);
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_readable_error() {
        let mut u = updates("0.1.0", Kind::Release);
        Arc::get_mut(&mut u.0).expect("unique").api_url = "http://127.0.0.1:9".into();
        let err = u.check().await.expect_err("must fail");
        assert!(err.contains("cannot reach"), "{err}");
    }

    #[test]
    fn manual_commands_name_the_release() {
        let cmds = manual_commands("0.1.0-alpha.5");
        assert!(cmds[1].contains("v0.1.0-alpha.5/install.sh"));
        assert!(cmds[1].contains("SUPERHET_VERSION=v0.1.0-alpha.5"));
    }
}
