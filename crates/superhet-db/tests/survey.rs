//! Band survey storage against a real PostgreSQL; runs only when `DATABASE_URL` is set.

use superhet_db::survey::{self, ChannelFilter};
use superhet_survey::probe::{Outcome, Tool};
use superhet_survey::report::{HopInfo, Phase, Report, VERSION};
use superhet_survey::{Detection, Phase as P};

fn detection(freq_hz: u64, bw_hz: u32, occupancy: f32, clipped: bool) -> Detection {
    Detection {
        freq_hz,
        bw_hz,
        lo_hz: freq_hz - u64::from(bw_hz) / 2,
        hi_hz: freq_hz + u64::from(bw_hz) / 2,
        peak_db: -45.0,
        level_db: -52.0,
        occupancy,
        flatness_db: 0.0,
        peakiness_db: 6.0,
        burst_db: 6.0,
        clipped,
    }
}

fn report(ts_ms: u64, phase: Phase, observed_s: f32, detections: Vec<Detection>) -> Report {
    Report {
        v: VERSION,
        ts_ms,
        phase,
        full: phase == Phase::Watch,
        hop: HopInfo {
            center_hz: 466_000_000,
            lo_hz: 465_040_000,
            hi_hz: 466_960_000,
        },
        observed_s,
        frames: 100,
        floor_db: -95.0,
        detections,
        probes: Vec::new(),
    }
}

#[tokio::test]
async fn reports_become_classified_channels_with_occupancy_hops_and_a_heat_map() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database integration test");
        return;
    };
    let pool = superhet_db::connect(&url).await.expect("connect");
    superhet_db::migrate(&pool).await.expect("migrate");
    let dev = "survey-test";
    survey::clear(&pool, dev).await.expect("clear");

    // A POCSAG-like burst at 466.075 MHz: seen 10 % of one minute, then not at all, then again.
    let now = 1_700_000_000_000u64; // long ago: the recent heat map must not show it
    let _ = P::Watch;
    survey::ingest(
        &pool,
        dev,
        &report(
            now,
            Phase::Watch,
            60.0,
            vec![detection(466_075_000, 12_000, 0.1, false)],
        ),
    )
    .await
    .expect("ingest 1");
    survey::ingest(
        &pool,
        dev,
        &report(now + 60_000, Phase::Watch, 60.0, vec![]),
    )
    .await
    .expect("ingest 2");
    // The next sighting is 2.4 kHz off the first one: same channel.
    survey::ingest(
        &pool,
        dev,
        &report(
            now + 120_000,
            Phase::Watch,
            60.0,
            vec![detection(466_077_400, 12_500, 0.1, false)],
        ),
    )
    .await
    .expect("ingest 3");
    // A signal cut by the hop edge creates nothing on its own.
    survey::ingest(
        &pool,
        dev,
        &report(
            now + 180_000,
            Phase::Discovery,
            2.0,
            vec![detection(466_950_000, 30_000, 1.0, true)],
        ),
    )
    .await
    .expect("ingest 4");

    let (list, total) = survey::channels(
        &pool,
        dev,
        &ChannelFilter {
            limit: 50,
            sort: "freq".into(),
            ..ChannelFilter::default()
        },
    )
    .await
    .expect("list");
    assert_eq!(total, 1, "{list:?}");
    let ch = &list[0];
    assert_eq!(ch["class"], "pocsag");
    assert!(ch["confidence"].as_f64().expect("confidence") > 0.5);
    assert_eq!(ch["observations"], 2);
    // 12 s active of 182 s observed in the block.
    let occ = ch["occupancy"].as_f64().expect("occupancy");
    assert!((0.05..0.12).contains(&occ), "occupancy {occ}");

    let id = ch["id"].as_i64().expect("id");
    let detail = survey::channel(&pool, dev, id)
        .await
        .expect("detail")
        .expect("exists");
    assert!(
        detail["evidence"]
            .as_array()
            .expect("evidence")
            .iter()
            .any(|e| e["kind"] == "prior")
    );
    let hours = detail["occupancy_by_hour"].as_array().expect("hours");
    assert_eq!(hours.len(), 24);
    assert!(hours.iter().any(|h| h.as_f64().is_some_and(|v| v > 0.0)));
    assert_eq!(
        detail["occupancy_by_weekday"]
            .as_array()
            .expect("days")
            .len(),
        7
    );

    // Filters.
    let (none, n) = survey::channels(
        &pool,
        dev,
        &ChannelFilter {
            classes: vec!["tetra".into()],
            limit: 10,
            ..ChannelFilter::default()
        },
    )
    .await
    .expect("filtered");
    assert!((none.len(), n) == (0, 0));

    // A probe that found sync lifts the result and survives reclassification.
    assert!(
        survey::record_probe(
            &pool,
            dev,
            id,
            "pocsag",
            "POCSAG",
            true,
            "sync at 1200 baud"
        )
        .await
        .expect("probe")
    );
    survey::ingest(
        &pool,
        dev,
        &report(
            now + 240_000,
            Phase::Watch,
            60.0,
            vec![detection(466_075_000, 12_000, 0.1, false)],
        ),
    )
    .await
    .expect("ingest 5");
    let after = survey::channel(&pool, dev, id)
        .await
        .expect("detail")
        .expect("exists");
    assert!(after["confidence"].as_f64().expect("confidence") > 0.9);

    let hops = survey::hops(&pool, dev).await.expect("hops");
    assert_eq!(hops.len(), 1);
    assert!(hops[0]["watched_s"].as_f64().expect("watched") >= 240.0);
    assert!(hops[0]["last_watched_ms"].as_i64().is_some());

    // Heat map: the old fixed timestamp is outside "the last 24 h", so the data is invisible
    // there but present when asking far back; pruning removes it.
    let recent = survey::heatmap(&pool, dev, 466_000_000, 466_200_000, 24)
        .await
        .expect("heatmap");
    assert!(recent.is_empty());
    assert!(survey::prune(&pool, 1).await.expect("prune") > 0);

    survey::clear(&pool, dev).await.expect("clear");
    let (_, total) = survey::channels(
        &pool,
        dev,
        &ChannelFilter {
            limit: 1,
            ..ChannelFilter::default()
        },
    )
    .await
    .expect("empty");
    assert_eq!(total, 0);
}

#[tokio::test]
async fn recent_reports_show_up_in_the_heat_map() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        return;
    };
    let pool = superhet_db::connect(&url).await.expect("connect");
    superhet_db::migrate(&pool).await.expect("migrate");
    let dev = "survey-heat";
    survey::clear(&pool, dev).await.expect("clear");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;
    survey::ingest(
        &pool,
        dev,
        &report(
            now,
            Phase::Watch,
            30.0,
            vec![detection(466_075_000, 12_000, 0.5, false)],
        ),
    )
    .await
    .expect("ingest");
    let rows = survey::heatmap(&pool, dev, 466_000_000, 466_200_000, 24)
        .await
        .expect("heatmap");
    assert!(!rows.is_empty());
    let share = rows[0]["share"].as_f64().expect("share");
    assert!((0.4..=0.6).contains(&share), "share {share}");
    survey::clear(&pool, dev).await.expect("clear");
}

fn probe(freq_hz: u64, synced: bool) -> Outcome {
    Outcome {
        freq_hz,
        class: "pocsag".into(),
        label: "POCSAG paging".into(),
        synced,
        frames: u32::from(synced) * 3,
        tool: Tool::MultimonNg,
        duration_s: 14.0,
        detail: if synced {
            "multimon-ng: POCSAG 1200 baud, 3 frames in 14 s".into()
        } else {
            "multimon-ng: no POCSAG paging sync in 20 s".into()
        },
    }
}

#[tokio::test]
async fn a_decoder_probe_lifts_the_confidence_and_a_later_failure_does_not_undo_it() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database integration test");
        return;
    };
    let pool = superhet_db::connect(&url).await.expect("connect");
    superhet_db::migrate(&pool).await.expect("migrate");
    let dev = "survey-probe-test";
    survey::clear(&pool, dev).await.expect("clear");
    let now = 1_700_000_000_000u64;
    let fetch = || async {
        let (list, _) = survey::channels(&pool, dev, &ChannelFilter::default())
            .await
            .expect("channels");
        list.into_iter().next().expect("one channel")
    };

    let mut r = report(
        now,
        Phase::Watch,
        60.0,
        vec![detection(466_075_000, 12_000, 0.1, false)],
    );
    survey::ingest(&pool, dev, &r).await.expect("ingest");
    let before = fetch().await;
    assert!(before["confidence"].as_f64().expect("confidence") <= 0.85);

    // A probe 2 kHz off the channel (tuner error) still belongs to it.
    r.ts_ms = now + 60_000;
    r.detections.clear();
    r.probes = vec![probe(466_077_000, true)];
    survey::ingest(&pool, dev, &r).await.expect("ingest probe");
    let after = fetch().await;
    assert!((after["confidence"].as_f64().expect("confidence") - 0.97).abs() < 1e-6);
    let id = after["id"].as_i64().expect("id");
    let detail = survey::channel(&pool, dev, id)
        .await
        .expect("detail")
        .expect("found");
    assert!(
        detail["evidence"]
            .as_array()
            .expect("evidence")
            .iter()
            .any(|e| e["kind"] == "probe"
                && e["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains("1200 baud")))
    );

    // Silence in a later probe is no proof against the sync; a new sighting keeps the sync too.
    r.ts_ms = now + 120_000;
    r.probes = vec![probe(466_075_000, false)];
    r.detections = vec![detection(466_075_000, 12_000, 0.1, false)];
    survey::ingest(&pool, dev, &r)
        .await
        .expect("ingest failed probe");
    let still = fetch().await;
    assert!((still["confidence"].as_f64().expect("confidence") - 0.97).abs() < 1e-6);

    // A probe of a frequency nothing was seen at is dropped.
    r.probes = vec![probe(433_920_000, true)];
    r.detections.clear();
    survey::ingest(&pool, dev, &r)
        .await
        .expect("ingest stray probe");
    let (_, total) = survey::channels(&pool, dev, &ChannelFilter::default())
        .await
        .expect("channels");
    assert_eq!(total, 1);
    survey::clear(&pool, dev).await.expect("clear");
}

#[tokio::test]
async fn ingest_reports_new_channels_and_the_changes_view_tells_new_from_silent() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database integration test");
        return;
    };
    let pool = superhet_db::connect(&url).await.expect("connect");
    superhet_db::migrate(&pool).await.expect("migrate");
    let dev = "survey-changes-test";
    survey::clear(&pool, dev).await.expect("clear");
    let t0 = 1_700_000_000_000u64;
    let hour = 3_600_000u64;

    // A is found first, B an hour later; the second report is a long watch of the same hop.
    let created = survey::ingest(
        &pool,
        dev,
        &report(
            t0,
            Phase::Discovery,
            2.0,
            vec![detection(466_075_000, 12_000, 0.3, false)],
        ),
    )
    .await
    .expect("ingest A");
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].freq_hz, 466_075_000);
    assert!(!created[0].class.is_empty());
    let again = survey::ingest(
        &pool,
        dev,
        &report(
            t0 + hour,
            Phase::Watch,
            120.0,
            vec![
                detection(466_075_000, 12_000, 0.3, false),
                detection(466_500_000, 12_000, 0.3, false),
            ],
        ),
    )
    .await
    .expect("ingest B");
    assert_eq!(again.len(), 1, "only B is new: {again:?}");
    assert_eq!(again[0].freq_hz, 466_500_000);
    // A signal cut by the hop edge never creates a channel.
    let clipped = survey::ingest(
        &pool,
        dev,
        &report(
            t0 + hour,
            Phase::Watch,
            1.0,
            vec![detection(465_050_000, 40_000, 0.3, true)],
        ),
    )
    .await
    .expect("ingest clipped");
    assert!(clipped.is_empty());

    // Since 30 minutes after the start: B is new. A was seen in the watch after that, so it did
    // not go silent.
    let since = i64::try_from(t0 + hour / 2).expect("ms");
    let (new, silent) = survey::changes(&pool, dev, since, since + 3_600_000, 50)
        .await
        .expect("changes");
    assert_eq!(new.len(), 1);
    assert_eq!(new[0]["freq_hz"], 466_500_000);
    assert!(silent.is_empty(), "{silent:?}");

    // Later: the hop was watched again and only B showed up, so A went quiet.
    let created = survey::ingest(
        &pool,
        dev,
        &report(
            t0 + 3 * hour,
            Phase::Watch,
            120.0,
            vec![detection(466_500_000, 12_000, 0.3, false)],
        ),
    )
    .await
    .expect("ingest later");
    assert!(created.is_empty());
    let since = i64::try_from(t0 + 2 * hour).expect("ms");
    let (new, silent) = survey::changes(&pool, dev, since, since + 3_600_000, 50)
        .await
        .expect("changes");
    assert!(new.is_empty());
    assert_eq!(silent.len(), 1);
    assert_eq!(silent[0]["freq_hz"], 466_075_000);

    // Not watched since: silence that was not observed is not reported.
    let since = i64::try_from(t0 + 4 * hour).expect("ms");
    let (new, silent) = survey::changes(&pool, dev, since, since + 3_600_000, 50)
        .await
        .expect("changes");
    assert!(new.is_empty() && silent.is_empty());

    // The confirmed filter follows the decoder probe.
    let (all, _) = survey::channels(&pool, dev, &ChannelFilter::default())
        .await
        .expect("channels");
    assert!(all.iter().all(|c| c["confirmed"] == false));
    let mut r = report(t0 + 3 * hour + 1000, Phase::Watch, 1.0, Vec::new());
    r.probes = vec![probe(466_075_000, true)];
    survey::ingest(&pool, dev, &r).await.expect("probe");
    let (confirmed, total) = survey::channels(
        &pool,
        dev,
        &ChannelFilter {
            confirmed: Some(true),
            limit: 50,
            ..ChannelFilter::default()
        },
    )
    .await
    .expect("confirmed");
    assert_eq!(total, 1);
    assert_eq!(confirmed[0]["freq_hz"], 466_075_000);
    assert_eq!(confirmed[0]["confirmed"], true);
    survey::clear(&pool, dev).await.expect("clear");
}

#[tokio::test]
async fn only_news_is_announced_and_long_dead_channels_are_not_silent() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database integration test");
        return;
    };
    let pool = superhet_db::connect(&url).await.expect("connect");
    superhet_db::migrate(&pool).await.expect("migrate");
    let dev = "survey-baseline-test";
    survey::clear(&pool, dev).await.expect("clear");
    let t0 = 1_700_000_000_000u64;
    let day = 86_400_000u64;
    let watch = |ts, full, detections| {
        let mut r = report(ts, Phase::Watch, 60.0, detections);
        r.full = full;
        r
    };
    let one = |f, bw| vec![detection(f, bw, 0.3, false)];

    // The first long dwell of a hop is the baseline, its interval reports included.
    for (ts, full, f) in [(t0, false, 466_075_000), (t0 + 1000, true, 466_200_000)] {
        let new = survey::ingest(&pool, dev, &watch(ts, full, one(f, 12_000)))
            .await
            .expect("baseline");
        assert_eq!(new.len(), 1);
        assert!(!new[0].announce, "{new:?}");
    }
    let new = survey::ingest(
        &pool,
        dev,
        &watch(t0 + 2000, true, one(466_500_000, 12_000)),
    )
    .await
    .expect("news");
    assert!(new[0].announce);
    // Measured wider and a bit off, it gets a row of its own but is no news.
    let again = survey::ingest(
        &pool,
        dev,
        &watch(t0 + 3000, true, one(466_508_000, 60_000)),
    )
    .await
    .expect("again");
    assert!(again.iter().all(|c| !c.announce), "{again:?}");

    // Ten days later the hop is watched: nothing last seen ten days before the asked hour counts.
    survey::ingest(&pool, dev, &watch(t0 + 10 * day, true, Vec::new()))
        .await
        .expect("later");
    let since = i64::try_from(t0 + 10 * day - 3_600_000).expect("ms");
    let (_, silent) = survey::changes(&pool, dev, since, since + 3_600_000, 50)
        .await
        .expect("changes");
    assert!(silent.is_empty(), "{silent:?}");
    survey::clear(&pool, dev).await.expect("clear");
}
