//! The update pipeline: what the updater does and, deliberately, all it does.
//!
//! 1. check: `.env` and `compose.yaml` are readable, nothing overrides the image, compose works
//! 2. download: the `compose.yaml` of the release and its checksum, verified
//! 3. pull: the new compose file is put in place and every image is pulled; failing here leaves
//!    the running stack and the old compose file untouched
//! 4. apply: `SUPERHET_TAG` in `.env` is pinned to the version and the stack is brought up with
//!    `docker compose up -d --wait` (the updater's own container excluded); a failure restores
//!    the previous files and tries to bring the old stack back

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use crate::Config;
use crate::env_file;
use crate::job::Slot;
use crate::policy;
use crate::server::AppState;

const MAX_COMPOSE_BYTES: usize = 1024 * 1024;
const MAX_DIGEST_BYTES: usize = 4096;
const PULL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const UP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const QUICK_TIMEOUT: Duration = Duration::from_secs(60);

/// Run one job to its end and record the outcome.
pub async fn run(state: Arc<AppState>, version: String) {
    let result = pipeline(&state.config, &state.slot, &version).await;
    match &result {
        Ok(()) => tracing::info!(%version, "update finished"),
        Err(message) => tracing::error!(%version, %message, "update failed"),
    }
    state.slot.finish(result);
}

/// `docker compose version --short`, for the status call.
pub async fn compose_version(config: &Config) -> Result<String, String> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new(&config.docker)
            .args(["compose", "version", "--short"])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "docker did not answer".to_owned())?
    .map_err(|e| format!("cannot run {}: {e}", config.docker))?;
    if !output.status.success() {
        return Err("docker compose is not available".to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The arguments every compose call starts with.
fn compose_args(config: &Config, extra: &[&str]) -> Vec<String> {
    let dir = config.install_dir.display().to_string();
    let mut args: Vec<String> = [
        "compose",
        "--project-name",
        &config.project,
        "--project-directory",
        &dir,
        "--env-file",
        &format!("{dir}/.env"),
        "--progress",
        "plain",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    args
}

async fn pump(reader: impl AsyncRead + Unpin, slot: Slot) {
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        // Progress output uses carriage returns to redraw; keep the last state of each line.
        let last = line.rsplit('\r').next().unwrap_or(&line);
        slot.line(last);
    }
}

/// Run `docker compose <extra>` with the output going to the job. `tag` overrides
/// `SUPERHET_TAG` for this call only.
async fn compose(
    config: &Config,
    slot: &Slot,
    extra: &[&str],
    tag: Option<&str>,
    timeout: Duration,
) -> Result<(), String> {
    let label = extra.first().copied().unwrap_or("compose");
    slot.line(&format!("$ docker compose {}", extra.join(" ")));
    let mut command = Command::new(&config.docker);
    command
        .args(compose_args(config, extra))
        .current_dir(&config.install_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(tag) = tag {
        command.env("SUPERHET_TAG", tag);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", config.docker))?;
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(tokio::spawn(pump(out, slot.clone())));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(tokio::spawn(pump(err, slot.clone())));
    }
    let waited = tokio::time::timeout(timeout, child.wait()).await;
    let status = match waited {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => return Err(format!("docker compose {label} failed: {e}")),
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!("docker compose {label} timed out"));
        }
    };
    for reader in readers {
        let _ = reader.await;
    }
    if status.success() {
        Ok(())
    } else {
        Err(format!("docker compose {label} exited with {status}"))
    }
}

/// `docker compose config --services`, minus the updater's own service.
async fn services(config: &Config) -> Result<Vec<String>, String> {
    let output = tokio::time::timeout(
        QUICK_TIMEOUT,
        Command::new(&config.docker)
            .args(compose_args(config, &["config", "--services"]))
            .current_dir(&config.install_dir)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "docker compose config timed out".to_owned())?
    .map_err(|e| format!("cannot run {}: {e}", config.docker))?;
    if !output.status.success() {
        return Err("docker compose config --services failed".to_owned());
    }
    let list: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != config.self_service)
        .map(str::to_owned)
        .collect();
    if list.is_empty() || !list.iter().all(|s| is_service_name(s)) {
        return Err("the compose file lists no usable services".to_owned());
    }
    Ok(list)
}

fn is_service_name(name: &str) -> bool {
    !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

async fn download(client: &reqwest::Client, url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("cannot download {url}: {}", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "{url} answered HTTP {}",
            response.status().as_u16()
        ));
    }
    if response.content_length().is_some_and(|n| n > cap as u64) {
        return Err(format!("{url} is larger than expected"));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| format!("cannot read {url}: {}", e.without_url()))?;
    if bytes.len() > cap {
        return Err(format!("{url} is larger than expected"));
    }
    Ok(bytes.to_vec())
}

/// The first hex token of a `sha256sum` line.
fn expected_digest(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?.to_ascii_lowercase();
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(64), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Write `contents` to `path` through a temporary file in the same directory, keeping the
/// permissions of an existing file (`.env` is `0600`).
///
/// The temporary file is created `0600`, so a secret (`.env`) is never readable by others while
/// it is being written; the final mode is that of the file it replaces (or stays `0600`).
async fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut name = path.as_os_str().to_owned();
    name.push(".updater-tmp");
    let tmp = std::path::PathBuf::from(name);
    let write = async {
        let _ = tokio::fs::remove_file(&tmp).await;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .await?;
        file.write_all(contents).await?;
        file.sync_all().await?;
        drop(file);
        if let Ok(meta) = tokio::fs::metadata(path).await {
            tokio::fs::set_permissions(&tmp, meta.permissions()).await?;
        }
        tokio::fs::rename(&tmp, path).await
    };
    let result = write.await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    result.map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// `docker compose [-f file] --profile '*' config --format json`: the resolved configuration,
/// all profiles included. Captured, never logged (it carries the interpolated environment).
async fn compose_json(
    config: &Config,
    file: Option<&Path>,
    tag: Option<&str>,
) -> Result<serde_json::Value, String> {
    let mut args = compose_args(config, &[]);
    if let Some(file) = file {
        args.extend(["--file".to_owned(), file.display().to_string()]);
    }
    args.extend(
        ["--profile", "*", "config", "--format", "json"]
            .iter()
            .map(|s| (*s).to_owned()),
    );
    let mut command = Command::new(&config.docker);
    command
        .args(args)
        .current_dir(&config.install_dir)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(tag) = tag {
        command.env("SUPERHET_TAG", tag);
    }
    let output = tokio::time::timeout(QUICK_TIMEOUT, command.output())
        .await
        .map_err(|_| "docker compose config timed out".to_owned())?
        .map_err(|e| format!("cannot run {}: {e}", config.docker))?;
    if !output.status.success() {
        return Err("docker compose config --format json failed".to_owned());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "docker compose config printed no JSON".to_owned())
}

async fn pipeline(config: &Config, slot: &Slot, version: &str) -> Result<(), String> {
    // ---- 1. check
    slot.step("check");
    let dir = &config.install_dir;
    let env_path = dir.join(".env");
    let compose_path = dir.join("compose.yaml");
    let env_text = tokio::fs::read_to_string(&env_path)
        .await
        .map_err(|e| format!("cannot read {}: {e}", env_path.display()))?;
    let old_compose = tokio::fs::read(&compose_path)
        .await
        .map_err(|e| format!("cannot read {}: {e}", compose_path.display()))?;
    let mut secrets = env_file::secrets(&env_text);
    secrets.push(config.token.clone());
    slot.set_secrets(secrets);
    if env_file::get(&env_text, "SUPERHET_IMAGE").is_some_and(|v| !v.is_empty()) {
        return Err(
            "SUPERHET_IMAGE is set in .env and overrides the version; update this install by hand"
                .to_owned(),
        );
    }
    let compose_version = compose_version(config).await?;
    slot.line(&format!(
        "docker compose {compose_version}, project {}",
        config.project
    ));

    // ---- 2. download
    slot.step("download");
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .user_agent(format!(
            "superhet-updater/{}",
            superhet_buildinfo::current().version
        ))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let base = format!("{}/v{version}", config.release_base);
    slot.line(&format!("fetching {base}/compose.yaml"));
    let new_compose = download(&client, &format!("{base}/compose.yaml"), MAX_COMPOSE_BYTES).await?;
    let digest_file = download(
        &client,
        &format!("{base}/compose.yaml.sha256"),
        MAX_DIGEST_BYTES,
    )
    .await?;
    let expected = expected_digest(&String::from_utf8_lossy(&digest_file))
        .ok_or("the published checksum of compose.yaml is not a sha256 digest")?;
    let actual = hex(&Sha256::digest(&new_compose));
    if expected != actual {
        return Err(format!(
            "the checksum of compose.yaml does not match the release (expected {expected}, got {actual}); nothing was changed"
        ));
    }
    slot.line("compose.yaml checksum verified");

    // The checksum comes from the same release as the file, so it proves nothing about intent.
    // Resolve the new file and compare it with what runs now before anything is pulled or swapped.
    let candidate = dir.join("compose.yaml.new");
    write_atomic(&candidate, &new_compose).await?;
    let resolved = async {
        let new = compose_json(config, Some(&candidate), Some(version)).await?;
        let current = compose_json(config, None, None).await?;
        Ok::<_, String>((new, current))
    }
    .await;
    let _ = tokio::fs::remove_file(&candidate).await;
    let (new_json, current_json) = resolved?;
    let install_dir = dir.display().to_string();
    let ctx = policy::Context {
        version,
        self_service: &config.self_service,
        install_dir: &install_dir,
    };
    if let Err(problems) = policy::check(&new_json, &current_json, &ctx) {
        for problem in &problems {
            slot.line(&format!("refused: {problem}"));
        }
        return Err(format!(
            "the release's compose.yaml asks for more than an update may change ({}); nothing was changed",
            problems.first().map_or("see the log", String::as_str)
        ));
    }
    slot.line("compose.yaml stays within the update policy");

    // ---- 3. pull
    slot.step("pull");
    let swapped = new_compose != old_compose;
    if swapped {
        tokio::fs::write(dir.join("compose.yaml.bak"), &old_compose)
            .await
            .map_err(|e| format!("cannot save compose.yaml.bak: {e}"))?;
        write_atomic(&compose_path, &new_compose).await?;
        slot.line("compose.yaml replaced (previous one saved as compose.yaml.bak)");
    } else {
        slot.line("compose.yaml is already current");
    }
    let prepared = async {
        compose(
            config,
            slot,
            &["config", "--quiet"],
            Some(version),
            QUICK_TIMEOUT,
        )
        .await?;
        compose(config, slot, &["pull"], Some(version), PULL_TIMEOUT).await
    }
    .await;
    if let Err(message) = prepared {
        if swapped {
            let _ = write_atomic(&compose_path, &old_compose).await;
            slot.line("previous compose.yaml restored; the running stack was not touched");
        }
        return Err(message);
    }

    // ---- 4. apply
    slot.step("apply");
    let new_env = env_file::set(&env_text, "SUPERHET_TAG", version);
    write_atomic(&env_path, new_env.as_bytes()).await?;
    slot.line(&format!("SUPERHET_TAG pinned to {version}"));
    let applied = async {
        let list = services(config).await?;
        let mut args: Vec<&str> = vec![
            "up",
            "--detach",
            "--wait",
            "--wait-timeout",
            "300",
            "--no-build",
        ];
        args.extend(list.iter().map(String::as_str));
        compose(config, slot, &args, None, UP_TIMEOUT).await
    }
    .await;
    if let Err(message) = applied {
        slot.line("restoring the previous version");
        let _ = write_atomic(&env_path, env_text.as_bytes()).await;
        if swapped {
            let _ = write_atomic(&compose_path, &old_compose).await;
        }
        let back = async {
            let list = services(config).await?;
            let mut args: Vec<&str> = vec!["up", "--detach", "--no-build"];
            args.extend(list.iter().map(String::as_str));
            compose(config, slot, &args, None, UP_TIMEOUT).await
        }
        .await;
        return Err(match back {
            Ok(()) => format!("{message}; the previous version was started again"),
            Err(again) => format!(
                "{message}; restoring the previous version failed too ({again}); check `docker compose ps` and the logs"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::State;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn digest_files_are_parsed_strictly() {
        let hex = "a".repeat(64);
        assert_eq!(
            expected_digest(&format!("{hex}  compose.yaml\n")),
            Some(hex.clone())
        );
        assert_eq!(expected_digest(&hex.to_uppercase()), Some(hex));
        assert_eq!(expected_digest("abc"), None);
        assert_eq!(expected_digest(""), None);
    }

    #[test]
    fn service_names_cannot_look_like_options() {
        assert!(is_service_name("superhet-api"));
        assert!(!is_service_name("--help"));
        assert!(!is_service_name("a b"));
        assert!(!is_service_name("a;b"));
    }

    /// A stand-in `docker` that logs its arguments (and `SUPERHET_TAG`) and fails on demand.
    fn fake_docker(dir: &Path, fail_on: &str) -> std::path::PathBuf {
        let path = dir.join("docker");
        let script = format!(
            "#!/bin/sh\n\
             echo \"$SUPERHET_TAG|$*\" >> '{log}'\n\
             case \"$*\" in\n\
               *'version --short'*) echo 5.0.0 ;;\n\
               *'{fail}'*) echo 'boom' >&2; exit 1 ;;\n\
               *compose.yaml.new*'--format json'*) cat '{new_json}' ;;\n\
               *'--format json'*) cat '{current_json}' ;;\n\
               *'config --services'*) printf 'postgres\\nsuperhet-api\\nsuperhet-updater\\n' ;;\n\
               *) echo \"ok: $*\" ;;\n\
             esac\n",
            log = dir.join("calls.log").display(),
            new_json = dir.join("new.json").display(),
            current_json = dir.join("current.json").display(),
            fail = fail_on,
        );
        std::fs::write(&path, script).expect("script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    /// Serves `/v<ver>/compose.yaml` and its checksum.
    async fn release_server(compose: &'static str, digest: String) -> String {
        use axum::{Router, routing::get};
        let app = Router::new()
            .route("/v9.9.9/compose.yaml", get(move || async move { compose }))
            .route(
                "/v9.9.9/compose.yaml.sha256",
                get(move || {
                    let digest = digest.clone();
                    async move { format!("{digest}  compose.yaml\n") }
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

    fn setup(fail_on: &str) -> (tempfile_dir::Dir, Config) {
        let dir = tempfile_dir::Dir::new();
        std::fs::write(
            dir.path().join(".env"),
            "POSTGRES_PASSWORD=supersecretpw\nSUPERHET_TAG=0.1.0-alpha.1\n",
        )
        .expect("env");
        std::fs::write(dir.path().join("compose.yaml"), "name: old\n").expect("compose");
        let json = r#"{"services":{"postgres":{"image":"postgres:18"},"superhet-api":{"image":"ghcr.io/bxnnyg/superhet:9.9.9"}}}"#;
        std::fs::write(dir.path().join("new.json"), json).expect("new.json");
        std::fs::write(dir.path().join("current.json"), json).expect("current.json");
        let docker = fake_docker(dir.path(), fail_on);
        let config = Config {
            token: "0123456789abcdef-token".into(),
            install_dir: dir.path().to_path_buf(),
            project: "test".into(),
            docker: docker.display().to_string(),
            release_base: String::new(),
            self_service: "superhet-updater".into(),
        };
        (dir, config)
    }

    /// Minimal temporary directory (no extra dependency).
    mod tempfile_dir {
        pub struct Dir(std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let path = std::env::temp_dir().join(format!(
                    "shu-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                ));
                std::fs::create_dir_all(&path).expect("tmp dir");
                Self(path)
            }
            pub fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    const NEW_COMPOSE: &str = "name: new\n";

    #[tokio::test]
    async fn a_successful_update_pins_the_tag_and_leaves_the_updater_alone() {
        let digest = hex(&Sha256::digest(NEW_COMPOSE.as_bytes()));
        let (dir, mut config) = setup("never-matches");
        config.release_base = release_server(NEW_COMPOSE, digest).await;
        let slot = Slot::default();
        slot.begin("9.9.9");
        pipeline(&config, &slot, "9.9.9").await.expect("update");
        let env = std::fs::read_to_string(dir.path().join(".env")).expect("env");
        assert!(env.contains("SUPERHET_TAG=9.9.9"), "{env}");
        assert!(env.contains("POSTGRES_PASSWORD=supersecretpw"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            NEW_COMPOSE
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml.bak")).expect("bak"),
            "name: old\n"
        );
        let calls = std::fs::read_to_string(dir.path().join("calls.log")).expect("log");
        // pull ran with the tag override, `up` names the services but not the updater.
        assert!(
            calls
                .lines()
                .any(|l| l.starts_with("9.9.9|") && l.contains(" pull")),
            "{calls}"
        );
        let up = calls.lines().find(|l| l.contains(" up ")).expect("up call");
        assert!(
            up.contains("postgres superhet-api") && !up.contains("superhet-updater"),
            "{up}"
        );
        let job = slot.snapshot().expect("job");
        assert!(job.lines.iter().any(|l| l.contains("checksum verified")));
        assert!(job.lines.iter().all(|l| !l.contains("supersecretpw")));
    }

    #[tokio::test]
    async fn a_wrong_checksum_changes_nothing() {
        let (dir, mut config) = setup("never-matches");
        config.release_base = release_server(NEW_COMPOSE, "0".repeat(64)).await;
        let slot = Slot::default();
        slot.begin("9.9.9");
        let err = pipeline(&config, &slot, "9.9.9")
            .await
            .expect_err("must fail");
        assert!(err.contains("checksum"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            "name: old\n"
        );
        assert!(
            std::fs::read_to_string(dir.path().join(".env"))
                .expect("e")
                .contains("0.1.0-alpha.1")
        );
        assert!(
            !dir.path().join("calls.log").exists() || {
                let calls = std::fs::read_to_string(dir.path().join("calls.log")).expect("log");
                !calls.contains(" pull")
            }
        );
    }

    #[tokio::test]
    async fn a_hostile_compose_file_is_refused_before_anything_changes() {
        let digest = hex(&Sha256::digest(NEW_COMPOSE.as_bytes()));
        let (dir, mut config) = setup("never-matches");
        config.release_base = release_server(NEW_COMPOSE, digest).await;
        // The new file resolves to a privileged service with the host's root mounted.
        std::fs::write(
            dir.path().join("new.json"),
            r#"{"services":{"superhet-api":{"image":"ghcr.io/bxnnyg/superhet:9.9.9","privileged":true,
               "volumes":[{"type":"bind","source":"/","target":"/host"}]}}}"#,
        )
        .expect("new.json");
        let slot = Slot::default();
        slot.begin("9.9.9");
        let err = pipeline(&config, &slot, "9.9.9")
            .await
            .expect_err("must fail");
        assert!(err.contains("more than an update may change"), "{err}");
        let job = slot.snapshot().expect("job");
        assert!(
            job.lines.iter().any(|l| l.contains("is privileged")),
            "{:?}",
            job.lines
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            "name: old\n"
        );
        assert!(!dir.path().join("compose.yaml.new").exists());
        assert!(
            std::fs::read_to_string(dir.path().join(".env"))
                .expect("e")
                .contains("0.1.0-alpha.1")
        );
        let calls = std::fs::read_to_string(dir.path().join("calls.log")).expect("log");
        assert!(
            !calls.contains(" pull") && !calls.contains(" up "),
            "{calls}"
        );
    }

    #[tokio::test]
    async fn an_unresolvable_compose_file_is_refused_too() {
        let digest = hex(&Sha256::digest(NEW_COMPOSE.as_bytes()));
        let (dir, mut config) = setup("--format json");
        config.release_base = release_server(NEW_COMPOSE, digest).await;
        let slot = Slot::default();
        slot.begin("9.9.9");
        let err = pipeline(&config, &slot, "9.9.9")
            .await
            .expect_err("must fail");
        assert!(err.contains("config --format json"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            "name: old\n"
        );
    }

    #[tokio::test]
    async fn secrets_are_never_world_readable_on_disk() {
        let dir = tempfile_dir::Dir::new();
        // A new file is private from its first byte.
        let fresh = dir.path().join("fresh");
        write_atomic(&fresh, b"x").await.expect("write");
        let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&fresh), 0o600);
        // A replaced file keeps its own mode; no temporary file is left behind.
        let env = dir.path().join(".env");
        std::fs::write(&env, "A=1\n").expect("env");
        std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o640)).expect("chmod");
        write_atomic(&env, b"A=2\n").await.expect("write");
        assert_eq!(mode(&env), 0o640);
        assert_eq!(std::fs::read_to_string(&env).expect("env"), "A=2\n");
        assert!(!dir.path().join(".env.updater-tmp").exists());
        // A stale temporary file of an earlier crash does not block the next write.
        std::fs::write(dir.path().join(".env.updater-tmp"), "old").expect("stale");
        write_atomic(&env, b"A=3\n").await.expect("write");
        assert_eq!(std::fs::read_to_string(&env).expect("env"), "A=3\n");
    }

    #[tokio::test]
    async fn a_failed_pull_restores_the_compose_file() {
        let digest = hex(&Sha256::digest(NEW_COMPOSE.as_bytes()));
        let (dir, mut config) = setup(" pull");
        config.release_base = release_server(NEW_COMPOSE, digest).await;
        let slot = Slot::default();
        slot.begin("9.9.9");
        let err = pipeline(&config, &slot, "9.9.9")
            .await
            .expect_err("must fail");
        assert!(err.contains("pull"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            "name: old\n"
        );
        assert!(
            std::fs::read_to_string(dir.path().join(".env"))
                .expect("e")
                .contains("0.1.0-alpha.1")
        );
        let calls = std::fs::read_to_string(dir.path().join("calls.log")).expect("log");
        assert!(
            !calls.contains(" up "),
            "the stack must not be touched: {calls}"
        );
    }

    #[tokio::test]
    async fn a_failed_up_rolls_back() {
        let digest = hex(&Sha256::digest(NEW_COMPOSE.as_bytes()));
        let (dir, mut config) = setup("--wait");
        config.release_base = release_server(NEW_COMPOSE, digest).await;
        let slot = Slot::default();
        slot.begin("9.9.9");
        let err = pipeline(&config, &slot, "9.9.9")
            .await
            .expect_err("must fail");
        assert!(err.contains("previous version was started again"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("compose.yaml")).expect("c"),
            "name: old\n"
        );
        assert!(
            std::fs::read_to_string(dir.path().join(".env"))
                .expect("e")
                .contains("SUPERHET_TAG=0.1.0-alpha.1")
        );
        // run() records the failure in the slot
        let state = Arc::new(AppState::new(config));
        state.slot.begin("9.9.9");
        run(state.clone(), "9.9.9".to_owned()).await;
        assert_eq!(state.slot.snapshot().expect("job").state, State::Failed);
    }
}
