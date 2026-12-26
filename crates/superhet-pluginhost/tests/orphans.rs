//! Decoder instances whose VFO is gone are removed; all others stay.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::json;
use superhet_pluginhost::ctl::Host;
use superhet_pluginhost::orphans::{DeviceVfos, Presence, Reaper, presence_in};
use superhet_pluginhost::registry::Registry;
use superhet_pluginhost::supervisor::{NullSink, Policy, StartSpec, Supervisor};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("superhet-orphans-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// State documents per device: (live entry, restore snapshot).
type Documents = (Option<Vec<u8>>, Option<Vec<u8>>);

#[derive(Default)]
struct Devices(Mutex<HashMap<String, Documents>>);

impl Devices {
    fn set(&self, device: &str, live: Option<&[u32]>, snapshot: Option<&[u32]>) {
        self.0
            .lock()
            .expect("lock")
            .insert(device.to_owned(), (live.map(state), snapshot.map(state)));
    }
}

impl DeviceVfos for Devices {
    async fn presence(&self, device: &str, vfo: u32) -> Presence {
        let docs = self.0.lock().expect("lock");
        let (live, snapshot) = docs.get(device).cloned().unwrap_or_default();
        presence_in(live.as_deref(), snapshot.as_deref(), vfo)
    }
}

fn state(ids: &[u32]) -> Vec<u8> {
    let vfos: Vec<_> = ids
        .iter()
        .map(|id| json!({"id": id, "paused": true}))
        .collect();
    json!({"v": 1, "vfos": vfos}).to_string().into_bytes()
}

fn package(dir: &Path, name: &str, extra: &str) -> PathBuf {
    let source = dir.join(format!("src-{name}"));
    std::fs::create_dir_all(&source).expect("mkdir");
    std::fs::write(
        source.join("plugin.toml"),
        format!(
            r#"
[plugin]
id = "org.superhet.test.{name}"
name = "{name}"
version = "0.0.1"
protocol = 1
license = "AGPL-3.0-only"
type = "decoder"

[runtime]
command = ["sleep", "60"]

{extra}
"#
        ),
    )
    .expect("manifest");
    source
}

fn host(dir: &Path) -> Host {
    let registry = Registry::open(&dir.join("plugins")).expect("registry");
    for (name, extra) in [
        (
            "shared",
            "[input]\nkind = \"audio\"\nsample_rate = 48000\nformat = \"s16le\"\n",
        ),
        (
            "exclusive",
            "[input]\nkind = \"iq\"\nsample_rate = 2400000\nformat = \"cu8\"\n\n\
             [device]\nexclusive = true\ncenter_hz = 1090000000\nsample_rate = 2400000\n",
        ),
    ] {
        registry
            .install(&package(dir, name, extra))
            .expect("install");
    }
    Host {
        registry: Arc::new(registry),
        supervisor: Supervisor::new(Policy::default(), Arc::new(NullSink)),
        store: Default::default(),
    }
}

/// Start an instance the way a restore does: with a stored id.
fn start(host: &Host, id: &str, plugin: &str, device: &str, vfo: Option<u32>) {
    let package = host
        .registry
        .get(&format!("org.superhet.test.{plugin}"))
        .expect("installed");
    host.supervisor
        .start_as(
            Some(id.to_owned()),
            package,
            StartSpec {
                device: Some(device.to_owned()),
                vfo,
                freq_hz: None,
                config: json!({}),
            },
        )
        .expect("start");
}

fn ids(host: &Host) -> Vec<String> {
    host.supervisor.list().into_iter().map(|i| i.id).collect()
}

#[tokio::test]
async fn only_instances_of_a_deleted_vfo_are_removed() {
    let dir = TempDir::new("deleted");
    let host = host(&dir.0);
    let devices = Devices::default();
    devices.set("dev0", Some(&[1, 2]), Some(&[1, 2]));
    devices.set("dev1", None, Some(&[1]));
    start(&host, "i-doomed", "shared", "dev0", Some(1));
    start(&host, "i-paused", "shared", "dev0", Some(2));
    // Restored with a VFO that was deleted before the restart.
    start(&host, "i-restored", "shared", "dev0", Some(7));
    start(&host, "i-offline", "shared", "dev1", Some(9));
    start(&host, "i-unseen", "shared", "dev2", Some(1));
    start(&host, "i-unbound", "shared", "dev0", None);
    start(&host, "i-exclusive", "exclusive", "dev0", Some(9));

    let mut reaper = Reaper::default();
    assert!(reaper.sweep(&host, &devices).await.is_empty());
    devices.set("dev0", Some(&[2]), Some(&[2]));
    let first: Vec<_> = reaper.sweep(&host, &devices).await;
    assert_eq!(
        first.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["i-restored"],
        "missing for one sweep only must not be enough"
    );
    let second: Vec<_> = reaper.sweep(&host, &devices).await;
    assert_eq!(
        second.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        ["i-doomed"]
    );
    assert_eq!(
        ids(&host),
        [
            "i-exclusive",
            "i-offline",
            "i-paused",
            "i-unbound",
            "i-unseen"
        ]
    );
    host.supervisor.shutdown().await;
}

#[tokio::test]
async fn a_vfo_that_shows_up_again_is_no_suspect_any_more() {
    let dir = TempDir::new("late");
    let host = host(&dir.0);
    let devices = Devices::default();
    start(&host, "i-new", "shared", "dev0", Some(3));
    let mut reaper = Reaper::default();
    for live in [&[1][..], &[1, 3], &[1], &[1, 3]] {
        devices.set("dev0", Some(live), None);
        assert!(reaper.sweep(&host, &devices).await.is_empty());
    }
    host.supervisor.shutdown().await;
}

#[test]
fn a_daemon_that_did_not_restore_costs_nobody_a_decoder() {
    let (live, snapshot) = (state(&[1]), state(&[1, 2]));
    let judge = |live: &[u8], snapshot: Option<&[u8]>| presence_in(Some(live), snapshot, 2);
    assert_eq!(judge(&live, Some(&snapshot)), Presence::Present);
    assert_eq!(judge(&live, Some(&live)), Presence::Gone);
    assert_eq!(judge(&live, None), Presence::Gone);
    assert_eq!(judge(&live, Some(b"junk")), Presence::Unknown);
    assert_eq!(judge(b"junk", None), Presence::Unknown);
    assert_eq!(judge(b"{}", None), Presence::Unknown);
    assert_eq!(presence_in(None, Some(&live), 2), Presence::Unknown);
}
