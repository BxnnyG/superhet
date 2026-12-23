//! AIS "seen before" against a real PostgreSQL; runs only when `DATABASE_URL` is set, in a
//! throwaway database.

mod common;

use common::TestDb;
use serde_json::json;
use superhet_db::ais;
use superhet_db::decoder_events::{self, NewEvent};

#[tokio::test(flavor = "multi_thread")]
async fn vessel_history_summarises_the_decoder_events_of_one_vessel() {
    let Some(db) = TestDb::create("aishist", true).await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let event = |ts_ms: i64, device: &str, source: &str, data: serde_json::Value| NewEvent {
        ts_ms,
        device: device.into(),
        vfo: None,
        freq_hz: None,
        mode: None,
        kind: "ais.vessel".into(),
        source: source.into(),
        value: "x".into(),
        meta: json!({"instance": "i1", "ts": null, "data": data}),
    };
    let plugin = "org.superhet.decoder.ais";
    let day = 86_400_000;
    let t0 = 1_790_000_000_000;
    for e in [
        event(t0, "dev0", plugin, json!({"mmsi": 244_670_316})),
        event(
            t0 + 1000,
            "dev0",
            plugin,
            json!({"mmsi": 244_670_316, "name": "EVER GIVEN"}),
        ),
        event(
            t0 + 2 * day,
            "dev0",
            plugin,
            json!({"mmsi": 244_670_316, "name": "EVER FORWARD"}),
        ),
        event(
            t0 + 3 * day,
            "dev1",
            plugin,
            json!({"mmsi": 244_670_316, "name": "OTHER"}),
        ),
        event(t0, "dev0", plugin, json!({"mmsi": 211_000_001})),
        // Another plugin's event with an mmsi field is not ours.
        event(
            t0,
            "dev0",
            "org.example.other",
            json!({"mmsi": 244_670_316}),
        ),
    ] {
        decoder_events::insert(&db.pool, &e).await.expect("insert");
    }

    let h = ais::vessel_history(&db.pool, 244_670_316, &[])
        .await
        .expect("history")
        .expect("seen");
    assert_eq!((h.events, h.days), (4, 3));
    assert_eq!((h.first_ms, h.last_ms), (t0, t0 + 3 * day));
    let names: Vec<&str> = h.names.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["OTHER", "EVER FORWARD", "EVER GIVEN"]);

    // A device the caller may not see does not leak through the history.
    let h = ais::vessel_history(&db.pool, 244_670_316, &["dev1".to_owned()])
        .await
        .expect("history")
        .expect("seen");
    assert_eq!((h.events, h.last_ms), (3, t0 + 2 * day));
    assert!(h.names.iter().all(|n| n.name != "OTHER"));

    assert!(
        ais::vessel_history(&db.pool, 123_456_789, &[])
            .await
            .expect("history")
            .is_none()
    );
    db.drop().await;
}
