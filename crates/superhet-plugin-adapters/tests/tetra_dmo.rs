//! The direct mode receiver against signals of the transmitter in `tests/dmo_air` (written from
//! the standard, separate from the decoder), and the coding both use against osmo-tetra's test
//! burst. No radio was recorded: everything here is synthetic.

mod dmo_air;

use dmo_air::{Addresses, Air, Channel, Noise, Sync};
use num_complex::Complex32;
use serde_json::{Value, json};
use superhet_plugin_adapters::tetra::dmo::burst::{Burst, Kind, Scanner};
use superhet_plugin_adapters::tetra::dmo::{Receiver, coding, pdu};
use superhet_plugin_adapters::tetra::phy::Demod;

const SETUP: u32 = 8;
const OCCUPIED: u32 = 13;
const RELEASE: u32 = 14;
const TX_CEASED: u32 = 15;
const RESERVED: u32 = 0;
const SDS_UDATA: u32 = 22;

/// What came out of a signal: events and the channel decoder blocks.
struct Heard {
    events: Vec<(String, Value)>,
    blocks: Vec<Vec<u8>>,
    syncs: usize,
}

impl Heard {
    fn kinds(&self) -> Vec<&str> {
        self.events.iter().map(|e| e.0.as_str()).collect()
    }

    fn all(&self, kind: &str) -> Vec<&Value> {
        self.events
            .iter()
            .filter(|e| e.0 == kind)
            .map(|e| &e.1)
            .collect()
    }

    fn only(&self, kind: &str) -> &Value {
        let found = self.all(kind);
        assert_eq!(found.len(), 1, "{kind}: {:?}", self.events);
        found[0]
    }
}

/// Feed the receiver in 20 ms chunks, then let ten seconds of silence pass.
fn hear(iq: &[num_complex::Complex32]) -> Heard {
    let mut scanner = Scanner::new(false);
    let mut receiver = Receiver::new(true);
    let mut heard = Heard {
        events: Vec::new(),
        blocks: Vec::new(),
        syncs: 0,
    };
    let mut bursts = Vec::new();
    let mut now = 1000;
    for chunk in iq.chunks(2880) {
        now += 20;
        bursts.clear();
        scanner.process(chunk, &mut bursts);
        let blocks = &mut heard.blocks;
        let output = receiver.process(
            &bursts,
            scanner.position(),
            now,
            1_700_000_000_000 + now,
            &mut |call, b| {
                if call.withheld {
                    return false;
                }
                blocks.push(b);
                true
            },
        );
        heard.syncs += usize::from(output.synced);
        let ticked = receiver.tracker.tick(now);
        for emit in output.emits.into_iter().chain(ticked) {
            heard.events.push((emit.kind.to_owned(), emit.data));
        }
    }
    for emit in receiver.tracker.tick(now + 10_000) {
        heard.events.push((emit.kind.to_owned(), emit.data));
    }
    heard
}

/// The channel decoder block of 432 speech bits, built word by word as `tetra-rx` does.
fn expected_block(speech: &[u8]) -> Vec<u8> {
    let mut words = [0i16; 690];
    for i in 0..6 {
        words[115 * i] = 0x6b21 + i as i16;
    }
    let soft = |b: u8| if b == 1 { -127 } else { 127 };
    for i in 0..114 {
        words[1 + i] = soft(speech[i]);
        words[116 + i] = soft(speech[114 + i]);
        words[231 + i] = soft(speech[228 + i]);
    }
    for i in 0..90 {
        words[346 + i] = soft(speech[342 + i]);
    }
    words.iter().flat_map(|w| w.to_ne_bytes()).collect()
}

/// A transmission as a radio makes it: DM-SETUP in slots 1 and 3 of two frames, speech in slot 1
/// of the frames after them with occupation in slot 3 of frames 6, 12 and 18, then DM-TX CEASED
/// (on the stealing channel), reservation and, if wanted, DM-RELEASE.
struct Call {
    sync: Sync,
    addresses: Addresses,
    group: bool,
    /// Frame of the grid the set-up starts in (from zero).
    start: usize,
    frames: usize,
    release: bool,
    end_to_end: bool,
}

impl Call {
    fn group(source: u32, group: u32) -> Self {
        Self {
            sync: Sync::default(),
            addresses: Addresses::group(source, group),
            group: true,
            start: 0,
            frames: 12,
            release: true,
            end_to_end: false,
        }
    }

    /// Put the transmission on the air; returns the speech of each traffic slot sent and the
    /// frame after the last burst.
    fn transmit(&self, air: &mut Air, noise: &mut Noise) -> (Vec<Vec<u8>>, usize) {
        let a = &self.addresses;
        let colour = a.colour(self.sync.comm);
        let elements = dmo_air::call_elements(self.group, self.end_to_end);
        for i in 0..2 {
            let frame = self.start + i;
            for slot in [0, 2] {
                air.message(
                    frame * 4 + slot,
                    &self.sync,
                    a,
                    1 - i as u32,
                    SETUP,
                    &elements,
                );
            }
        }
        let mut speech = Vec::new();
        let mut frame = self.start + 2;
        for _ in 0..self.frames {
            let number = frame % 18 + 1;
            if number != 18 {
                let bits = noise.bits(432);
                air.traffic(frame * 4, &bits, &colour);
                speech.push(bits);
            }
            if number.is_multiple_of(6) {
                air.message(frame * 4 + 2, &self.sync, a, 0, OCCUPIED, &elements);
            }
            frame += 1;
        }
        while frame % 18 == 17 {
            frame += 1;
        }
        // DM-TX CEASED in both halves of a stolen slot.
        let mut body = Vec::new();
        dmo_air::field(&mut body, 3, 6); // reservation time
        dmo_air::field(&mut body, 0, 5);
        dmo_air::field(&mut body, 0, 2); // priority
        dmo_air::field(&mut body, 1, 4); // normal end
        let comm = self.sync.comm;
        let ceased = dmo_air::mac_data(comm, a, true, TX_CEASED, &body, 124);
        let second = dmo_air::mac_data(comm, a, false, TX_CEASED, &body, 124);
        air.stolen(frame * 4, &ceased, Ok(&second), &colour);
        frame += 1;
        let mut reserved = Vec::new();
        dmo_air::field(&mut reserved, 0, 1);
        dmo_air::field(&mut reserved, 2, 6);
        dmo_air::field(&mut reserved, 0, 9);
        air.message(frame * 4, &self.sync, a, 0, RESERVED, &reserved);
        frame += 1;
        if self.release {
            let mut cause = Vec::new();
            dmo_air::field(&mut cause, 2, 4);
            air.message(frame * 4, &self.sync, a, 1, RELEASE, &cause);
            air.message((frame + 1) * 4, &self.sync, a, 0, RELEASE, &cause);
            frame += 2;
        }
        (speech, frame)
    }
}

fn group_call(channel: &Channel) -> (Heard, Vec<Vec<u8>>) {
    let mut air = Air::default();
    let (speech, _) = Call::group(2_620_001, 9001).transmit(&mut air, &mut Noise(77));
    (hear(&air.signal(channel)), speech)
}

fn assert_whole_call(heard: &Heard, speech: &[Vec<u8>]) {
    assert_eq!(heard.kinds(), ["tetra.call.start", "tetra.call.end"]);
    let start = heard.only("tetra.call.start");
    for (key, value) in [
        ("mode", json!("dmo")),
        ("via", json!("direct")),
        ("src", json!(2_620_001)),
        ("talker", json!(2_620_001)),
        ("dst", json!(9001)),
        ("call_type", json!("group")),
        ("mcc", json!(262)),
        ("mnc", json!(1001)),
        ("encrypted", json!(false)),
    ] {
        assert_eq!(start[key], value, "{key}: {start}");
    }
    let end = heard.only("tetra.call.end");
    assert_eq!(end["reason"], "release");
    assert_eq!(end["detail"], "released by user");
    assert_eq!(end["voice_ms"], json!(speech.len() * 60));
    assert_eq!(end["audio_ms"], end["voice_ms"]);
    assert_eq!(heard.blocks.len(), speech.len());
}

// ------------------------------------------------------------------ shared coding

/// The synchronisation block of osmo-tetra's TMO test burst uses the same CRC, RCPC code,
/// interleaver and scrambler (EN 300 392-2 clause 8): both the decoder and the test encoder must
/// agree with it.
#[test]
fn the_coding_matches_osmo_tetras_tmo_sync_burst() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tetra/sync-burst.bits"),
    )
    .expect("fixture");
    let bits: Vec<u8> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .flat_map(str::bytes)
        .map(|b| b - b'0')
        .collect();
    let training = superhet_plugin_adapters::tetra::dmo::burst::SYNC_TRAINING;
    let at = bits
        .windows(training.len())
        .position(|w| w == training)
        .expect("training sequence");
    let on_air = &bits[at - 120..at];
    let soft: Vec<f32> = on_air
        .iter()
        .map(|&b| if b == 1 { 1.0 } else { -1.0 })
        .collect();
    let type1 = coding::decode(coding::SCH_S, &soft, 0).expect("CRC of the TMO sync block");
    let field = |from: usize, n: usize| {
        type1[from..from + n]
            .iter()
            .fold(0u32, |a, &b| (a << 1) | u32::from(b))
    };
    // TMO SYNC PDU (EN 300 392-2 clause 21.4.4.2): colour code, MCC, MNC.
    assert_eq!((field(4, 6), field(31, 10), field(41, 14)), (0, 262, 42));
    assert_eq!(dmo_air::channel_encode(&type1, &[0; 30]), on_air);
    // A TMO system code is not taken for direct mode.
    assert_eq!(pdu::parse_sch_s(&type1), None);
}

#[test]
fn decoder_and_test_encoder_agree_on_every_channel_and_colour() {
    let mut noise = Noise(5);
    for channel in [coding::SCH_S, coding::SCH_H, coding::SCH_F] {
        let colour = dmo_air::colour_code((262 << 14) | 1001, 2_620_001);
        let type1 = noise.bits(channel.info);
        let mut soft: Vec<f32> = dmo_air::channel_encode(&type1, &colour)
            .iter()
            .map(|&b| if b == 1 { 1.0 } else { -1.0 })
            .collect();
        // A few wrong bits are corrected.
        for i in (7..soft.len()).step_by(61) {
            soft[i] = -soft[i];
        }
        let code = coding::colour_code((262 << 14) | 1001, 2_620_001);
        assert_eq!(coding::decode(channel, &soft, code), Some(type1));
        assert_eq!(coding::decode(channel, &soft, code ^ 1), None);
    }
}

// ------------------------------------------------------------------ calls

#[test]
fn a_direct_group_call_start_to_release_with_every_speech_bit() {
    let (heard, speech) = group_call(&Channel::default());
    assert_whole_call(&heard, &speech);
    for (block, bits) in heard.blocks.iter().zip(&speech) {
        assert_eq!(block, &expected_block(bits));
    }
}

#[test]
fn carrier_offsets_of_1500_hz_and_timing_offsets_do_not_matter() {
    for (offset_hz, delay) in [
        (-1500.0, 0.0),
        (1500.0, 3.5),
        (-700.0, 1234.25),
        (900.0, 4071.5),
    ] {
        let (heard, speech) = group_call(&Channel {
            offset_hz,
            delay,
            es_n0_db: Some(20.0),
            seed: 3,
        });
        assert_whole_call(&heard, &speech);
    }
}

#[test]
fn a_noisy_channel_still_gives_the_call() {
    for offset_hz in [-1500.0, 0.0, 1500.0] {
        let (heard, speech) = group_call(&Channel {
            offset_hz,
            delay: 17.3,
            es_n0_db: Some(12.0),
            seed: 11,
        });
        assert_eq!(heard.only("tetra.call.start")["src"], 2_620_001);
        // Traffic has no check of its own: some bits of the speech are wrong, which the codec
        // corrects, but the slots are there.
        assert!(
            heard.blocks.len() * 10 >= speech.len() * 9,
            "{} of {} at {offset_hz} Hz",
            heard.blocks.len(),
            speech.len()
        );
    }
}

/// Not an assertion on a number but the measurement the notes quote: run with `--nocapture`.
#[test]
fn sensitivity_of_the_synchronisation_burst() {
    let sync = Sync::default();
    let a = Addresses::group(2_620_001, 9001);
    let elements = dmo_air::call_elements(true, false);
    let mut rates = Vec::new();
    for es_n0 in [4.0, 6.0, 8.0, 10.0, 12.0] {
        let mut decoded = 0;
        let trials = 100u32;
        for trial in 0..trials {
            let mut air = Air::default();
            air.message(2, &sync, &a, 0, SETUP, &elements);
            let channel = Channel {
                offset_hz: (f64::from(trial % 7) - 3.0) * 500.0,
                delay: f64::from(trial) * 0.37,
                es_n0_db: Some(es_n0),
                seed: 100 + u64::from(trial),
            };
            decoded += usize::from(hear(&air.signal(&channel)).syncs > 0);
        }
        println!("Es/N0 {es_n0} dB: {decoded} of {trials} synchronisation bursts");
        rates.push(decoded);
    }
    assert!(rates[2] >= 70, "{rates:?}");
    assert!(rates[4] >= 98, "{rates:?}");
}

/// Speech slots found and their raw bit error rate (before the codec's own error correction).
#[test]
fn sensitivity_of_the_traffic() {
    for es_n0 in [8.0, 10.0, 12.0, 16.0] {
        let (mut sent, mut found, mut wrong) = (0, 0, 0usize);
        for seed in 0..10 {
            let (heard, speech) = group_call(&Channel {
                offset_hz: 800.0,
                delay: 5.3,
                es_n0_db: Some(es_n0),
                seed: 500 + seed,
            });
            sent += speech.len();
            found += heard.blocks.len();
            // Each block against the slot it is closest to.
            for block in &heard.blocks {
                wrong += speech
                    .iter()
                    .map(|bits| {
                        expected_block(bits)
                            .iter()
                            .zip(block)
                            .step_by(2)
                            .filter(|(a, b)| a != b)
                            .count()
                    })
                    .min()
                    .unwrap_or(0);
            }
        }
        let rate = wrong as f64 / (found.max(1) * 432) as f64;
        println!("Es/N0 {es_n0} dB: {found} of {sent} speech slots, bit error rate {rate:.4}");
        if es_n0 >= 12.0 {
            assert!(found * 100 >= sent * 95 && rate < 0.01);
        }
    }
}

#[test]
fn a_receiver_that_tunes_in_late_joins_at_the_next_occupation_message() {
    let mut air = Air::default();
    let call = Call {
        frames: 24,
        ..Call::group(2_620_001, 9001)
    };
    let (speech, _) = call.transmit(&mut air, &mut Noise(2));
    // Start in the traffic of frame 4; occupation comes in frame 6.
    let heard = hear(&air.starting_at(3 * 4).signal(&Channel {
        offset_hz: 600.0,
        ..Channel::default()
    }));
    assert_eq!(heard.kinds(), ["tetra.call.start", "tetra.call.end"]);
    let start = heard.only("tetra.call.start");
    assert_eq!(
        (start["src"].as_u64(), start["dst"].as_u64()),
        (Some(2_620_001), Some(9001))
    );
    // Frames 3 to 5 were missed or came before the colour code was known; frame 7 on is heard.
    let first_heard = speech
        .iter()
        .position(|bits| expected_block(bits) == heard.blocks[0])
        .expect("speech");
    assert_eq!(first_heard, 4, "from frame 7");
    assert_eq!(heard.blocks.len(), speech.len() - 4);
}

#[test]
fn two_calls_in_a_row_and_a_changeover_within_one() {
    let mut air = Air::default();
    let mut noise = Noise(9);
    let first = Call {
        release: false,
        ..Call::group(2_620_001, 9001)
    };
    let (_, frame) = first.transmit(&mut air, &mut noise);
    // Another party of the same group answers: the same call.
    let answer = Call {
        start: frame + 1,
        ..Call::group(2_620_002, 9001)
    };
    let (_, frame) = answer.transmit(&mut air, &mut noise);
    let second = Call {
        start: frame + 3,
        group: false,
        ..Call::group(2_620_003, 2_620_004)
    };
    second.transmit(&mut air, &mut noise);
    let heard = hear(&air.signal(&Channel::default()));
    assert_eq!(
        heard.kinds(),
        [
            "tetra.call.start",
            "tetra.call.end",
            "tetra.call.start",
            "tetra.call.end"
        ]
    );
    let ends = heard.all("tetra.call.end");
    assert_eq!(ends[0]["src"], 2_620_001);
    assert_eq!(ends[0]["talker"], 2_620_002);
    assert_eq!(ends[1]["src"], 2_620_003);
    assert_eq!(ends[1]["call_type"], "individual");
}

#[test]
fn a_call_that_just_goes_silent_ends_as_lost_and_a_new_one_replaces_it() {
    let mut air = Air::default();
    let mut noise = Noise(4);
    let first = Call {
        release: false,
        ..Call::group(2_620_001, 9001)
    };
    let (_, frame) = first.transmit(&mut air, &mut noise);
    let other = Call {
        start: frame,
        ..Call::group(2_620_005, 9002)
    };
    other.transmit(&mut air, &mut noise);
    let heard = hear(&air.signal(&Channel::default()));
    let ends = heard.all("tetra.call.end");
    assert_eq!(ends[0]["reason"], "new-call");
    assert_eq!(ends[1]["dst"], 9002);

    let mut air = Air::default();
    first.transmit(&mut air, &mut noise);
    let heard = hear(&air.signal(&Channel::default()));
    assert_eq!(heard.only("tetra.call.end")["reason"], "lost");
}

#[test]
fn a_repeater_heard_on_both_links_gives_one_call_without_doubled_audio() {
    let mut air = Air::default();
    let mut addresses = Addresses::group(2_620_001, 9001);
    addresses.via = 613;
    let colour = addresses.colour(1);
    let elements = dmo_air::call_elements(true, false);
    let master = Sync {
        comm: 1,
        master_link: 1,
        ..Sync::default()
    };
    let slave = Sync {
        comm: 1,
        master_link: 0,
        ..Sync::default()
    };
    // The downlink runs three slots behind, with its own numbering.
    let relayed = |air: &mut Air, slot: usize, message: u32| {
        air.message(slot, &master, &addresses, 0, message, &elements);
        let block = dmo_air::sch_h(&slave, &addresses, 0, 0, message, &elements);
        let mut down = Air::default();
        down.sync_pdu(slot, &slave, &block);
        air.bursts.push((slot + 3, down.bursts.remove(0).1));
    };
    relayed(&mut air, 0, SETUP);
    let mut noise = Noise(8);
    let mut sent = Vec::new();
    for frame in 2..14 {
        let bits = noise.bits(432);
        air.traffic(frame * 4, &bits, &colour);
        air.traffic(frame * 4 + 3, &bits, &colour);
        if frame % 6 == 5 {
            relayed(&mut air, frame * 4 + 1, OCCUPIED);
        }
        sent.push(bits);
    }
    let heard = hear(&air.signal(&Channel::default()));
    let start = heard.only("tetra.call.start");
    assert_eq!(start["via"], "repeater");
    assert_eq!(start["repeater_address"], 613);
    assert_eq!(heard.blocks.len(), sent.len(), "one copy of each slot");
    assert!(
        sent.iter()
            .zip(&heard.blocks)
            .all(|(bits, block)| block == &expected_block(bits))
    );
}

#[test]
fn a_call_through_a_gateway_names_the_gateway() {
    let mut air = Air::default();
    let mut call = Call::group(2_620_001, 9001);
    call.sync.comm = 2;
    call.addresses.via = 42;
    let (speech, _) = call.transmit(&mut air, &mut Noise(21));
    let heard = hear(&air.signal(&Channel::default()));
    let start = heard.only("tetra.call.start");
    assert_eq!(start["via"], "gateway");
    assert_eq!(start["gateway_address"], 42);
    assert_eq!(heard.blocks.len(), speech.len());
    assert_eq!(heard.blocks[0], expected_block(&speech[0]));
}

// ------------------------------------------------------------------ encryption

#[test]
fn encrypted_calls_are_flagged_and_not_played() {
    // DM-2-A and DM-2-B (the latter hides the destination), and end-to-end.
    for (encryption, end_to_end) in [(2, false), (3, false), (0, true)] {
        let mut air = Air::default();
        let mut call = Call::group(2_620_001, 9001);
        call.sync.encryption = encryption;
        call.end_to_end = end_to_end;
        call.transmit(&mut air, &mut Noise(1));
        let heard = hear(&air.signal(&Channel::default()));
        let end = heard.only("tetra.call.end");
        assert_eq!(end["encrypted"], true, "{encryption}");
        assert_eq!(end["muted"], true);
        assert_eq!(end["audio_ms"], 0);
        assert!(heard.blocks.is_empty());
        assert_eq!(end["src"], 2_620_001);
        assert_eq!(end["dst"].is_null(), encryption == 3);
    }
}

#[test]
fn with_class_c_nothing_but_the_encrypted_transmission_is_known() {
    let mut air = Air::default();
    let sync = Sync {
        encryption: 1,
        ..Sync::default()
    };
    let mut noise = Noise(31);
    // Everything from the destination address on is cipher text.
    let mut block = vec![0u8; 14];
    block.extend(noise.bits(110));
    for slot in [0, 2, 4, 6] {
        air.sync_pdu(slot, &sync, &block);
    }
    let heard = hear(&air.signal(&Channel::default()));
    assert_eq!(heard.kinds(), ["tetra.call.start", "tetra.call.end"]);
    let start = heard.only("tetra.call.start");
    assert_eq!(start["encrypted"], true);
    assert!(start["src"].is_null() && start["dst"].is_null(), "{start}");
}

// ------------------------------------------------------------------ traffic details

#[test]
fn a_stolen_half_slot_and_frame_18_are_not_speech() {
    let mut air = Air::default();
    let call = Call {
        frames: 3,
        release: false,
        ..Call::group(2_620_001, 9001)
    };
    let mut noise = Noise(6);
    let colour = call.addresses.colour(0);
    let (speech, frame) = call.transmit(&mut air, &mut noise);
    // Signalling stolen from the first half; the second half is half a slot of speech.
    let null = {
        let mut bits = vec![0, 0, 0, 0, 0, 1, 1];
        bits.resize(124, 0);
        bits
    };
    // The same channel has to be transmitting again.
    air.message(
        frame * 4,
        &call.sync,
        &call.addresses,
        0,
        SETUP,
        &dmo_air::call_elements(true, false),
    );
    let half = noise.bits(216);
    air.stolen((frame + 1) * 4, &null, Err(&half), &colour);
    // Frame 18 (index 17) carries no traffic, whatever looks like a normal burst there.
    air.traffic(17 * 4, &noise.bits(432), &colour);
    let heard = hear(&air.signal(&Channel::default()));
    assert_eq!(heard.blocks.len(), speech.len());
    let end = heard.only("tetra.call.end");
    assert_eq!(end["audio_ms"], json!(speech.len() * 60));
    assert_eq!(end["voice_ms"], json!((speech.len() + 1) * 60));
}

// ------------------------------------------------------------------ short data

#[test]
fn a_status_and_a_text_message_fragmented_over_full_slots() {
    let sync = Sync::default();
    let a = Addresses {
        destination: (0, 2_620_002),
        ..Addresses::group(2_620_001, 0)
    };
    let colour = a.colour(0);
    let mut air = Air::default();
    for slot in [0, 2, 4, 6] {
        air.message(
            slot,
            &sync,
            &a,
            u32::from(slot < 4),
            SDS_UDATA,
            &dmo_air::sds_status(32_800),
        );
    }
    let text = "Direct mode text: longer than one synchronisation burst can carry, so it goes on in full slots. 0123456789";
    let body = dmo_air::sds_data4(&dmo_air::sds_text(text));
    // What fits after the SCH/H header: 124 - 101 bits.
    let first = 124
        - dmo_air::sch_h(&sync, &a, 0, 1, SDS_UDATA, &[])
            .iter()
            .rposition(|&b| b == 1)
            .expect("fill");
    let rest = &body[first..];
    let parts: Vec<&[u8]> = rest.chunks(264).collect();
    assert!(parts.len() >= 3, "{}", parts.len());
    let block = dmo_air::sch_h(&sync, &a, 0, parts.len() as u32, SDS_UDATA, &body[..first]);
    for slot in [40, 42] {
        air.sync_pdu(slot, &sync, &block);
    }
    for (i, part) in parts.iter().enumerate() {
        let pdu = dmo_air::mac_fragment(i + 1 == parts.len(), part);
        air.full((11 + i) * 4, &pdu, &colour);
    }
    let heard = hear(&air.signal(&Channel::default()));
    assert_eq!(
        heard.kinds(),
        ["tetra.status", "tetra.sds"],
        "{:?}",
        heard.events
    );
    let status = heard.only("tetra.status");
    assert_eq!(status["status"], 32_800);
    assert_eq!(status["src"], 2_620_001);
    assert_eq!(status["dst"], 2_620_002);
    assert_eq!(status["mode"], "dmo");
    let sds = heard.only("tetra.sds");
    assert_eq!(sds["text"], text);
    assert_eq!(sds["protocol"], "0x82");
}

/// A short data message over a DSB in frame `start` (and one more if `countdown`) and SCH/F;
/// `lose` leaves one fragment out, `garble` sends it unreadable.
fn fragmented(start: usize, countdown: u32, lose: Option<usize>, garble: Option<usize>) -> Heard {
    let sync = Sync::default();
    let a = Addresses {
        destination: (0, 2_620_002),
        ..Addresses::group(2_620_001, 0)
    };
    let colour = a.colour(0);
    let body = dmo_air::sds_data4(&dmo_air::sds_text(&"fragment ".repeat(10)));
    let first = 124
        - dmo_air::sch_h(&sync, &a, 0, 1, SDS_UDATA, &[])
            .iter()
            .rposition(|&b| b == 1)
            .expect("fill");
    let parts: Vec<&[u8]> = body[first..].chunks(264).collect();
    assert!(parts.len() >= 3, "{}", parts.len());
    let mut air = Air::default();
    let mut frame = start;
    for left in (0..=countdown).rev() {
        let count = parts.len() as u32;
        let block = dmo_air::sch_h(&sync, &a, left, count, SDS_UDATA, &body[..first]);
        air.sync_pdu(frame * 4, &sync, &block);
        frame += 1;
    }
    for (i, part) in parts.iter().enumerate() {
        if frame % 18 == 17 {
            frame += 1;
        }
        let pdu = dmo_air::mac_fragment(i + 1 == parts.len(), part);
        let code = if garble == Some(i) {
            Addresses::group(1, 2).colour(0)
        } else {
            colour.clone()
        };
        if lose != Some(i) {
            air.full(frame * 4, &pdu, &code);
        }
        frame += 1;
    }
    hear(&air.signal(&Channel::default()))
}

#[test]
fn a_fragmented_message_is_delivered_only_when_complete() {
    assert_eq!(fragmented(10, 0, None, None).kinds(), ["tetra.sds"]);
    // Countdown before the first fragment, and frame 18 between them.
    assert_eq!(fragmented(10, 2, None, None).kinds(), ["tetra.sds"]);
    assert_eq!(fragmented(15, 0, None, None).kinds(), ["tetra.sds"]);
    for i in 0..2 {
        assert!(
            fragmented(10, 0, Some(i), None).events.is_empty(),
            "lost {i}"
        );
        assert!(
            fragmented(10, 0, None, Some(i)).events.is_empty(),
            "bad {i}"
        );
    }
}

#[test]
fn samples_that_are_no_numbers_do_no_harm() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e38, -f32::MAX] {
        let mut air = Air::default();
        let (_, _) = Call::group(2_620_001, 9001).transmit(&mut air, &mut Noise(77));
        let mut iq = air.signal(&Channel::default());
        // Inside a burst, around it, and a long run.
        for i in (0..iq.len()).step_by(997) {
            iq[i] = Complex32::new(bad, 0.0);
        }
        iq.extend(std::iter::repeat_n(Complex32::new(bad, bad), 20_000));
        let _ = hear(&iq);
        hear(&vec![Complex32::new(bad, bad); 30_000]);
    }
}

#[test]
fn the_demodulators_filter_output_gives_the_same_bursts() {
    let mut air = Air::default();
    let (_, _) = Call::group(2_620_001, 9001).transmit(&mut air, &mut Noise(77));
    let iq = air.signal(&Channel::default());
    let (mut own, mut tapped) = (Scanner::new(false), Scanner::new(false));
    let mut demod = Demod::new(false);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let (mut bits, mut filtered) = (Vec::new(), Vec::new());
    for chunk in iq.chunks(1440) {
        own.process(chunk, &mut a);
        filtered.clear();
        demod.process_tapped(chunk, &mut bits, &mut filtered);
        tapped.process_filtered(&filtered, &mut b);
    }
    let summary =
        |bursts: &[Burst]| -> Vec<(Kind, i64)> { bursts.iter().map(|b| (b.kind, b.t0)).collect() };
    assert!(a.len() > 10);
    assert_eq!(summary(&a), summary(&b));
}

// ------------------------------------------------------------------ noise

#[test]
fn a_minute_of_pure_noise_gives_nothing() {
    let mut scanner = Scanner::new(false);
    let mut receiver = Receiver::new(true);
    let mut noise = Noise(0x1234_5678);
    let mut bursts = Vec::new();
    let (mut candidates, mut syncs) = (0, 0);
    for i in 0..3000 {
        let chunk: Vec<_> = (0..2880)
            .map(|_| {
                let (x, y) = noise.gauss();
                num_complex::Complex32::new(x as f32, y as f32)
            })
            .collect();
        bursts.clear();
        scanner.process(&chunk, &mut bursts);
        candidates += bursts.len();
        let output = receiver.process(
            &bursts,
            scanner.position(),
            i * 20,
            i * 20,
            &mut |call, _| !call.withheld,
        );
        syncs += usize::from(output.synced);
        assert!(output.emits.is_empty(), "{:?}", output.emits);
    }
    println!("noise, 60 s: {candidates} bursts passed the training check, {syncs} the CRC");
    assert_eq!(syncs, 0);
}

/// Not a check: prints what the adapter spends on the same samples in `tmo` mode (the TMO
/// demodulator) and in `auto` mode (that and the direct mode receiver).
/// `cargo test --release --test tetra_dmo cpu -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn cpu_of_auto_against_tmo() {
    let mut noise = Noise(5);
    let second: Vec<Complex32> = (0..144_000)
        .map(|_| {
            let (re, im) = noise.gauss();
            Complex32::new(re as f32, im as f32) * 0.1
        })
        .collect();
    let seconds = 60;
    let run = |auto: bool| {
        let mut demod = Demod::new(false);
        let mut scanner = Scanner::new(false);
        let (mut bits, mut bursts, mut filtered) = (Vec::new(), Vec::new(), Vec::new());
        let start = std::time::Instant::now();
        for _ in 0..seconds {
            for chunk in second.chunks(1440) {
                if auto {
                    demod.process_tapped(chunk, &mut bits, &mut filtered);
                    scanner.process_filtered(&filtered, &mut bursts);
                } else {
                    demod.process(chunk, &mut bits);
                }
                filtered.clear();
                bits.clear();
                bursts.clear();
            }
        }
        start.elapsed().as_secs_f64() / f64::from(seconds) * 100.0
    };
    let (tmo, auto) = (run(false), run(true));
    println!("tmo {tmo:.2} % of a core, auto {auto:.2} % of a core");
}
