//! Removes decoder instances whose VFO no longer exists (ADR-0015).
//!
//! VFOs are deleted in several ways (a user, the guest cleanup, a profile load, a daemon that
//! drops a VFO it cannot restore), and the host may be down when it happens. So the host does not
//! wait for a deletion message: it compares its instances with the device state the daemon keeps
//! in the `STATE` KV bucket, which also covers the instances restored at start-up.
//!
//! An instance is removed only when its VFO is positively gone: the device's live entry exists
//! and does not list it, the restore snapshot does not list it either (a daemon that started
//! without restoring must not cost anybody a decoder), and both hold on two sweeps in a row
//! (a VFO created a moment ago may not have reached the bucket yet). A paused VFO is still
//! listed; an offline device has no live entry. Exclusive plugins own the device, not a VFO.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use async_nats::jetstream;
use serde_json::{Value, json};
use superhet_bus::audit::{Outcome, SystemEvent};
use superhet_bus::subjects;
use superhet_plugin_protocol::ctl::InstanceInfo;

use crate::ctl::Host;

/// Time between two sweeps.
pub const SWEEP_EVERY: Duration = Duration::from_secs(5);
/// How long reading the state of one device may take before it counts as unknown.
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// Audit action of a removed instance.
const AUDIT_ACTION: &str = "plugin.orphan_removed";
/// Audit source of the plugin host.
const AUDIT_SOURCE: &str = "pluginhost";

/// Whether a VFO exists, as far as the bus knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// The device lists it (running or paused), or a snapshot still does.
    Present,
    /// The device is there and does not have it.
    Gone,
    /// The device state is not known (offline, never seen, unreadable).
    Unknown,
}

/// Source of the VFO sets of the devices.
pub trait DeviceVfos: Send + Sync {
    /// Look up `vfo` of `device`.
    fn presence(&self, device: &str, vfo: u32) -> impl Future<Output = Presence> + Send;
}

/// Whether a state document lists `vfo`; `None` if it cannot be read as one.
fn lists(document: &[u8], vfo: u32) -> Option<bool> {
    let value: Value = serde_json::from_slice(document).ok()?;
    Some(
        value
            .get("vfos")?
            .as_array()?
            .iter()
            .any(|v| v["id"].as_u64() == Some(u64::from(vfo))),
    )
}

/// Judge `vfo` from the live state entry and the restore snapshot of its device.
#[must_use]
pub fn presence_in(live: Option<&[u8]>, snapshot: Option<&[u8]>, vfo: u32) -> Presence {
    match live.and_then(|doc| lists(doc, vfo)) {
        None => Presence::Unknown,
        Some(true) => Presence::Present,
        Some(false) => match snapshot.map(|doc| lists(doc, vfo)) {
            None | Some(Some(false)) => Presence::Gone,
            Some(Some(true)) => Presence::Present,
            Some(None) => Presence::Unknown,
        },
    }
}

/// [`DeviceVfos`] over the `STATE` KV bucket.
pub struct BusVfos {
    client: async_nats::Client,
}

impl BusVfos {
    /// A source over `client`.
    #[must_use]
    pub fn new(client: async_nats::Client) -> Self {
        Self { client }
    }

    async fn read(&self, device: &str, vfo: u32) -> Option<Presence> {
        let key = subjects::state_key(device).ok()?;
        let restore_key = subjects::restore_key(device).ok()?;
        let store = jetstream::new(self.client.clone())
            .get_key_value(subjects::STATE_BUCKET)
            .await
            .ok()?;
        let live = store.get(key).await.ok()?;
        let snapshot = store.get(restore_key).await.ok()?;
        Some(presence_in(live.as_deref(), snapshot.as_deref(), vfo))
    }
}

impl DeviceVfos for BusVfos {
    async fn presence(&self, device: &str, vfo: u32) -> Presence {
        tokio::time::timeout(READ_TIMEOUT, self.read(device, vfo))
            .await
            .ok()
            .flatten()
            .unwrap_or(Presence::Unknown)
    }
}

/// Remembers which instances looked orphaned at the previous sweep.
#[derive(Debug, Default)]
pub struct Reaper {
    suspects: HashSet<String>,
}

impl Reaper {
    /// Look at every VFO bound instance once; stop and forget those whose VFO was already gone
    /// at the previous sweep. Returns the removed instances.
    pub async fn sweep(&mut self, host: &Host, devices: &impl DeviceVfos) -> Vec<InstanceInfo> {
        let mut suspects = HashSet::new();
        let mut removed = Vec::new();
        for instance in host.supervisor.list() {
            let (false, Some(device), Some(vfo)) =
                (instance.exclusive, instance.device.as_deref(), instance.vfo)
            else {
                continue;
            };
            if devices.presence(device, vfo).await != Presence::Gone {
                continue;
            }
            if !self.suspects.contains(&instance.id) {
                suspects.insert(instance.id);
                continue;
            }
            // `None`: somebody else stopped it meanwhile.
            if let Some(info) = host.supervisor.stop(&instance.id).await {
                host.store.forget(&info.id).await;
                tracing::info!(
                    instance = %info.id,
                    plugin = %info.plugin_id,
                    device,
                    vfo,
                    "the VFO of this instance no longer exists; instance removed"
                );
                removed.push(info);
            }
        }
        self.suspects = suspects;
        removed
    }
}

/// Publish the audit event of a removed instance.
async fn audit(client: &async_nats::Client, instance: &InstanceInfo) {
    let event = SystemEvent {
        v: 1,
        ts_ms: None,
        action: AUDIT_ACTION.to_owned(),
        source: AUDIT_SOURCE.to_owned(),
        target: Some(instance.id.clone()),
        outcome: Outcome::Ok,
        details: Some(json!({
            "plugin": instance.plugin_id,
            "device": instance.device,
            "vfo": instance.vfo,
            "reason": "vfo_deleted",
        })),
    };
    let (Ok(subject), Ok(body)) = (subjects::audit(AUDIT_SOURCE), serde_json::to_vec(&event))
    else {
        return;
    };
    if let Err(err) = client.publish(subject, body.into()).await {
        tracing::warn!(%err, "could not publish the audit event");
    }
}

/// Sweep every [`SWEEP_EVERY`] until the task is dropped.
pub async fn run(client: async_nats::Client, host: Host) {
    let devices = BusVfos::new(client.clone());
    let mut reaper = Reaper::default();
    let mut tick = tokio::time::interval(SWEEP_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        for instance in reaper.sweep(&host, &devices).await {
            audit(&client, &instance).await;
        }
    }
}
