//! What a downloaded `compose.yaml` may ask for (ADR-0037, trust boundary).
//!
//! The release's `compose.yaml` and its checksum come from the same release, so the checksum only
//! proves the download was not damaged: anyone who can publish a release (or hijack the account)
//! controls both. `docker compose up` on a hostile compose file is root on the host. The updater
//! therefore resolves the new file (`docker compose config --format json`) and compares it with the
//! resolved file that runs now, and refuses anything that widens the host exposure:
//!
//! - images must be `ghcr.io/bxnnyg/<name>:<target version>`, or a repository that the running
//!   stack already uses (postgres, nats, ...; a new tag of those is fine)
//! - no `build`, no `privileged`, no `cap_add`, `security_opt`, `devices`, `device_cgroup_rules`,
//!   `group_add`, `volumes_from` or published `ports` that the same service does not already have
//! - no host bind mount that the same service does not already have; the updater service has to
//!   keep exactly the mounts it has
//! - `network_mode`, `pid`, `ipc`, `uts`, `userns_mode`, `cgroup` only as they are today
//! - top-level volumes, networks, configs and secrets that reach the host (driver options, external
//!   resources, `file` / `environment` sources) only as they are today
//!
//! The decision is a pure function of two JSON documents so that it can be tested without Docker.
//! Provenance (a Sigstore attestation of the image build) is not verified here: it needs a
//! verifier the image does not carry (docs/updates.md).

use std::collections::BTreeSet;

use serde_json::Value;

/// Repositories published by this project: the only ones that may appear for the first time.
const OWN_PREFIX: &str = "ghcr.io/bxnnyg/";

/// Keys whose value, when set, has to be the same as in the running configuration.
const SAME_AS_TODAY: [&str; 6] = ["network_mode", "pid", "ipc", "uts", "userns_mode", "cgroup"];
/// Keys holding lists where every entry has to exist today already.
const SUBSET_OF_TODAY: [&str; 7] = [
    "cap_add",
    "security_opt",
    "devices",
    "device_cgroup_rules",
    "group_add",
    "volumes_from",
    "ports",
];

/// Facts about this installation the policy needs.
pub struct Context<'a> {
    /// The version being installed (the tag own images must carry).
    pub version: &'a str,
    /// The updater's own service name.
    pub self_service: &'a str,
    /// The install directory (mounted into the updater).
    pub install_dir: &'a str,
}

/// `Ok` when `new` may replace `current`; otherwise every reason found (never values of
/// environment variables, so nothing secret reaches the job output).
///
/// # Errors
/// The list of violations.
pub fn check(new: &Value, current: &Value, ctx: &Context<'_>) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    let empty = serde_json::Map::new();
    let new_services = new
        .get("services")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let cur_services = current
        .get("services")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    if new_services.is_empty() {
        problems.push("the new compose file defines no services".to_owned());
    }
    let known_repos: BTreeSet<String> = cur_services
        .values()
        .filter_map(|s| s.get("image").and_then(Value::as_str))
        .map(|i| repository(i).to_owned())
        .collect();
    let known_images: BTreeSet<String> = cur_services
        .values()
        .filter_map(|s| s.get("image").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    for (name, svc) in new_services {
        let cur = cur_services.get(name).unwrap_or(&Value::Null);
        check_service(
            name,
            svc,
            cur,
            &known_repos,
            &known_images,
            ctx,
            &mut problems,
        );
    }
    for kind in ["volumes", "networks", "configs", "secrets"] {
        check_top_level(kind, new, current, &mut problems);
    }
    if problems.is_empty() {
        Ok(())
    } else {
        problems.truncate(12);
        Err(problems)
    }
}

/// `registry/repo` without tag or digest.
fn repository(image: &str) -> &str {
    let no_digest = image.split('@').next().unwrap_or(image);
    match no_digest.rfind(':') {
        Some(i) if !no_digest[i..].contains('/') => &no_digest[..i],
        _ => no_digest,
    }
}

/// The tag of an image reference (`None` for a digest-only or untagged reference).
fn tag(image: &str) -> Option<&str> {
    if image.contains('@') {
        return None;
    }
    let i = image.rfind(':')?;
    (!image[i..].contains('/')).then(|| &image[i + 1..])
}

fn entries(svc: &Value, key: &str) -> BTreeSet<String> {
    svc.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Host bind mounts as `source -> target`.
fn binds(svc: &Value) -> BTreeSet<String> {
    svc.get("volumes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|v| v.get("type").and_then(Value::as_str) == Some("bind"))
                .map(|v| {
                    format!(
                        "{} -> {}",
                        v.get("source").and_then(Value::as_str).unwrap_or("?"),
                        v.get("target").and_then(Value::as_str).unwrap_or("?")
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

fn check_service(
    name: &str,
    svc: &Value,
    cur: &Value,
    known_repos: &BTreeSet<String>,
    known_images: &BTreeSet<String>,
    ctx: &Context<'_>,
    problems: &mut Vec<String>,
) {
    let mut bad = |what: String| problems.push(format!("service {name}: {what}"));
    if svc.get("build").is_some_and(|b| !b.is_null()) {
        bad("builds an image (not allowed)".into());
    }
    match svc.get("image").and_then(Value::as_str) {
        None => bad("has no image".into()),
        Some(image) => {
            let repo = repository(image);
            // Our own repositories only at the target version (or exactly as running now);
            // anything else only if the stack already uses that repository.
            let allowed = if repo.starts_with(OWN_PREFIX) {
                tag(image) == Some(ctx.version) || known_images.contains(image)
            } else {
                known_repos.contains(repo)
            };
            if !allowed {
                bad(format!(
                    "image {image} is neither {OWN_PREFIX}*:{} nor a repository the stack already uses",
                    ctx.version
                ));
            }
        }
    }
    if truthy(svc.get("privileged")) && !truthy(cur.get("privileged")) {
        bad("is privileged".into());
    }
    for key in SAME_AS_TODAY {
        if let Some(v) = svc.get(key).filter(|v| !v.is_null())
            && cur.get(key) != Some(v)
        {
            bad(format!("sets {key} differently from today"));
        }
    }
    for key in SUBSET_OF_TODAY {
        let today = entries(cur, key);
        if let Some(extra) = entries(svc, key).difference(&today).next() {
            bad(format!("adds to {key}: {extra}"));
        }
    }
    let new_binds = binds(svc);
    let cur_binds = binds(cur);
    if name == ctx.self_service {
        // The one service with the Docker socket: its mounts stay exactly what they are. A first
        // appearance may only mount the socket and the install directory.
        let allowed: BTreeSet<String> = if cur.is_null() {
            [
                "/var/run/docker.sock -> /var/run/docker.sock".to_owned(),
                format!("{0} -> {0}", ctx.install_dir),
            ]
            .into()
        } else {
            cur_binds
        };
        if new_binds != allowed {
            bad("mounts differ from the updater's current mounts".into());
        }
    } else if let Some(extra) = new_binds.difference(&cur_binds).next() {
        bad(format!("adds a host mount: {extra}"));
    }
}

/// Top-level resources that reach the host, or a foreign driver, must equal today's.
fn check_top_level(kind: &str, new: &Value, current: &Value, problems: &mut Vec<String>) {
    let Some(items) = new.get(kind).and_then(Value::as_object) else {
        return;
    };
    for (name, item) in items {
        let risky = item.get("driver_opts").is_some_and(|v| !v.is_null())
            || item
                .get("external")
                .is_some_and(|v| !v.is_null() && v != false)
            || item.get("file").is_some_and(|v| !v.is_null())
            || item.get("environment").is_some_and(|v| !v.is_null())
            || item
                .get("driver")
                .and_then(Value::as_str)
                .is_some_and(|d| !matches!(d, "local" | "bridge"));
        if !risky {
            continue;
        }
        let same = current
            .get(kind)
            .and_then(|c| c.get(name))
            .is_some_and(|c| c == item);
        if !same {
            problems.push(format!(
                "{kind} {name}: reaches the host and is not as today"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VERSION: &str = "0.2.0";

    fn ctx() -> Context<'static> {
        Context {
            version: VERSION,
            self_service: "superhet-updater",
            install_dir: "/opt/superhet",
        }
    }

    fn today() -> Value {
        json!({
            "services": {
                "postgres": {"image": "postgres:18.6-alpine"},
                "superhet-api": {
                    "image": "ghcr.io/bxnnyg/superhet:0.1.0",
                    "ports": [{"mode": "ingress", "target": 8073, "published": "8073", "protocol": "tcp"}],
                },
                "superhet-sdrd": {
                    "image": "ghcr.io/bxnnyg/superhet:0.1.0",
                    "group_add": ["46"],
                    "device_cgroup_rules": ["c 189:* rwm"],
                    "volumes": [{"type": "bind", "source": "/dev/bus/usb", "target": "/dev/bus/usb"}],
                },
                "superhet-updater": {
                    "image": "ghcr.io/bxnnyg/superhet-updater:0.1.0",
                    "volumes": [
                        {"type": "bind", "source": "/var/run/docker.sock", "target": "/var/run/docker.sock"},
                        {"type": "bind", "source": "/opt/superhet", "target": "/opt/superhet"},
                    ],
                },
            },
            "volumes": {"postgres-data": {"name": "superhet_postgres-data"}},
            "networks": {"backend": {"internal": true}, "edge": {}},
        })
    }

    fn next() -> Value {
        let mut v = today();
        for s in ["superhet-api", "superhet-sdrd"] {
            v["services"][s]["image"] = json!("ghcr.io/bxnnyg/superhet:0.2.0");
        }
        v["services"]["superhet-updater"]["image"] = json!("ghcr.io/bxnnyg/superhet-updater:0.2.0");
        v["services"]["postgres"]["image"] = json!("postgres:18.7-alpine");
        v
    }

    fn refused(new: &Value) -> String {
        check(new, &today(), &ctx())
            .expect_err("must be refused")
            .join("; ")
    }

    #[test]
    fn an_ordinary_release_passes() {
        check(&next(), &today(), &ctx()).expect("allowed");
    }

    #[test]
    fn images_must_be_ours_at_the_target_version_or_already_in_use() {
        let mut v = next();
        v["services"]["superhet-api"]["image"] = json!("evil.example/superhet:0.2.0");
        assert!(refused(&v).contains("evil.example"));
        let mut v = next();
        v["services"]["superhet-api"]["image"] = json!("ghcr.io/bxnnyg/superhet:latest");
        assert!(refused(&v).contains("superhet-api"));
        let mut v = next();
        v["services"]["extra"] = json!({"image": "ghcr.io/bxnnyg/other:0.2.0"});
        check(&v, &today(), &ctx()).expect("a new own image at the version is fine");
        v["services"]["extra"] = json!({"image": "alpine:3"});
        assert!(refused(&v).contains("service extra"));
        let mut v = next();
        v["services"]["superhet-api"]["build"] = json!({"context": "/"});
        assert!(refused(&v).contains("builds"));
        // Look-alike prefix.
        let mut v = next();
        v["services"]["superhet-api"]["image"] = json!("ghcr.io/bxnnyg-evil/x:0.2.0");
        assert!(refused(&v).contains("neither"));
    }

    #[test]
    fn nothing_widens_the_host_exposure() {
        for (key, value, needle) in [
            ("privileged", json!(true), "privileged"),
            ("cap_add", json!(["SYS_ADMIN"]), "cap_add"),
            (
                "security_opt",
                json!(["seccomp=unconfined"]),
                "security_opt",
            ),
            ("devices", json!(["/dev/sda:/dev/sda"]), "devices"),
            ("network_mode", json!("host"), "network_mode"),
            ("pid", json!("host"), "pid"),
            ("ipc", json!("host"), "ipc"),
            ("userns_mode", json!("host"), "userns_mode"),
            ("volumes_from", json!(["superhet-updater"]), "volumes_from"),
            (
                "volumes",
                json!([{"type": "bind", "source": "/", "target": "/host"}]),
                "host mount",
            ),
        ] {
            let mut v = next();
            v["services"]["superhet-api"][key] = value;
            let why = refused(&v);
            assert!(why.contains(needle), "{key}: {why}");
        }
        // A new published port is exposure too.
        let mut v = next();
        v["services"]["postgres"]["ports"] = json!([{"target": 5432, "published": "5432"}]);
        assert!(refused(&v).contains("ports"));
    }

    #[test]
    fn what_exists_today_stays_allowed() {
        // The usb mount, group and cgroup rule of sdrd, the published port of the api, and a
        // user's host-network override all exist in the running configuration already.
        let mut cur = today();
        cur["services"]["superhet-api"]["network_mode"] = json!("host");
        cur["services"]["superhet-api"]["privileged"] = json!(true);
        let mut v = next();
        v["services"]["superhet-api"]["network_mode"] = json!("host");
        v["services"]["superhet-api"]["privileged"] = json!(true);
        check(&v, &cur, &ctx()).expect("unchanged exposure");
        // ... but not for another service.
        v["services"]["postgres"]["network_mode"] = json!("host");
        assert!(check(&v, &cur, &ctx()).is_err());
    }

    #[test]
    fn the_updater_keeps_exactly_its_mounts() {
        let mut v = next();
        v["services"]["superhet-updater"]["volumes"]
            .as_array_mut()
            .expect("mounts")
            .push(json!({"type": "bind", "source": "/etc", "target": "/etc"}));
        assert!(refused(&v).contains("updater's current mounts"));
        let mut v = next();
        v["services"]["superhet-updater"]["volumes"] = json!([
            {"type": "bind", "source": "/var/run/docker.sock", "target": "/var/run/docker.sock"}
        ]);
        assert!(refused(&v).contains("updater's current mounts"));
        // First appearance: the socket and the install directory, nothing else.
        let mut cur = today();
        cur["services"]
            .as_object_mut()
            .expect("services")
            .remove("superhet-updater");
        check(&next(), &cur, &ctx()).expect("socket and install dir");
        let mut v = next();
        v["services"]["superhet-updater"]["volumes"] =
            json!([{"type": "bind", "source": "/", "target": "/host"}]);
        assert!(check(&v, &cur, &ctx()).is_err());
    }

    #[test]
    fn top_level_resources_that_reach_the_host_are_pinned() {
        let mut v = next();
        v["volumes"]["data"] =
            json!({"driver": "local", "driver_opts": {"type": "none", "o": "bind", "device": "/"}});
        assert!(refused(&v).contains("volumes data"));
        let mut v = next();
        v["configs"] = json!({"x": {"file": "/etc/shadow"}});
        assert!(refused(&v).contains("configs x"));
        let mut v = next();
        v["networks"]["edge"] = json!({"external": true, "name": "host"});
        assert!(refused(&v).contains("networks edge"));
        // Inline content (the NATS config) is fine, and so is the same risky thing as today.
        let mut v = next();
        v["configs"] = json!({"nats": {"content": "x"}});
        check(&v, &today(), &ctx()).expect("inline content");
        let mut cur = today();
        cur["volumes"]["data"] = json!({"driver_opts": {"device": "/srv"}});
        let mut v = next();
        v["volumes"]["data"] = json!({"driver_opts": {"device": "/srv"}});
        check(&v, &cur, &ctx()).expect("as today");
    }

    #[test]
    fn an_empty_or_service_less_file_is_refused() {
        assert!(refused(&json!({})).contains("no services"));
    }

    #[test]
    fn image_references_split_correctly() {
        assert_eq!(repository("postgres:18"), "postgres");
        assert_eq!(repository("localhost:5000/x"), "localhost:5000/x");
        assert_eq!(repository("ghcr.io/a/b:1@sha256:abc"), "ghcr.io/a/b");
        assert_eq!(tag("ghcr.io/a/b:1.2.3"), Some("1.2.3"));
        assert_eq!(tag("localhost:5000/x"), None);
        assert_eq!(tag("ghcr.io/a/b@sha256:abc"), None);
    }
}
