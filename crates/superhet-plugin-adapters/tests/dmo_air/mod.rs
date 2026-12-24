//! A direct mode transmitter for tests, written from the text of EN 300 396-2 and -3 and kept
//! apart from the decoder: its own CRC (long division as in equation 29), mother code,
//! interleaver, scrambler (equation 39 on an array), burst builder and pi/4-DQPSK modulator.
//! Nothing here calls the code under test.

#![allow(dead_code)]

use std::f64::consts::{PI, TAU};

use num_complex::Complex32;

/// Samples per symbol, symbols per timeslot, samples per timeslot.
pub const SPS: usize = 8;
pub const SLOT_SYMBOLS: usize = 255;
pub const SLOT: usize = SLOT_SYMBOLS * SPS;

// ---------------------------------------------------------------- bits

/// `value` as `n` bits, most significant first.
pub fn field(bits: &mut Vec<u8>, value: u32, n: usize) {
    for i in (0..n).rev() {
        bits.push(((value >> i) & 1) as u8);
    }
}

fn text_bits(s: &str) -> Vec<u8> {
    s.bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|b| b - b'0')
        .collect()
}

// ---------------------------------------------------------------- channel coding

/// Append the 16 check bits of equations 28 to 32.
pub fn block_code(info: &[u8]) -> Vec<u8> {
    let k1 = info.len();
    // Coefficients, highest degree first: X^16 M(X) + X^K1 (X^15 + ... + 1).
    let mut poly = info.to_vec();
    poly.extend([0u8; 16]);
    for bit in poly.iter_mut().take(16) {
        *bit ^= 1;
    }
    // G(X) = X^16 + X^12 + X^5 + 1.
    let generator = text_bits("1 0001 0000 0010 0001");
    for i in 0..k1 {
        if poly[i] == 1 {
            for (j, g) in generator.iter().enumerate() {
                poly[i + j] ^= g;
            }
        }
    }
    let mut out = info.to_vec();
    out.extend(poly[k1..].iter().map(|b| b ^ 1));
    out
}

/// Mother code (equations 20 to 23) punctured to rate 2/3 (equations 24 and 25).
pub fn rcpc(type2: &[u8]) -> Vec<u8> {
    let exponents: [&[usize]; 4] = [&[0, 1, 4], &[0, 2, 3, 4], &[0, 1, 2, 4], &[0, 1, 3, 4]];
    let mut v = vec![0u8; 4 * type2.len()];
    for k in 0..type2.len() {
        for (i, powers) in exponents.iter().enumerate() {
            v[4 * k + i] = powers
                .iter()
                .filter(|&&j| j <= k)
                .fold(0, |a, &j| a ^ type2[k - j]);
        }
    }
    let k3 = type2.len() * 3 / 2;
    let p = [1usize, 2, 5];
    (1..=k3)
        .map(|j| {
            let k = 8 * ((j - 1) / 3) + p[j - 3 * ((j - 1) / 3) - 1];
            v[k - 1]
        })
        .collect()
}

/// Equation 33.
pub fn interleave(type3: &[u8], a: usize) -> Vec<u8> {
    let n = type3.len();
    let mut out = vec![0u8; n];
    for i in 1..=n {
        let k = 1 + (a * i) % n;
        out[k - 1] = type3[i - 1];
    }
    out
}

/// Equations 36 to 40. `colour` is e(1)..e(30).
pub fn scramble(bits: &[u8], colour: &[u8]) -> Vec<u8> {
    let taps = [1, 2, 4, 5, 7, 8, 10, 11, 12, 16, 22, 23, 26, 32];
    // p[k + 31] holds p(k), k from -31.
    let mut p = vec![0u8; 32 + bits.len()];
    p[0] = 1;
    p[1] = 1;
    for k in -29i32..=0 {
        p[(k + 31) as usize] = colour[(1 - k) as usize - 1];
    }
    for k in 1..=bits.len() {
        p[k + 31] = taps.iter().fold(0, |a, &j| a ^ p[k + 31 - j]);
    }
    bits.iter()
        .enumerate()
        .map(|(i, b)| b ^ p[i + 32])
        .collect()
}

/// The DM colour code: the six last bits of the MNI (or repeater or gateway address), then the
/// source address (EN 300 396-3 clause 8.2.4).
pub fn colour_code(network: u32, source: u32) -> Vec<u8> {
    let mut e = Vec::new();
    field(&mut e, network & 63, 6);
    field(&mut e, source, 24);
    e
}

/// Type-1 bits to the multiplexed block: block code, tail, RCPC, interleaving, scrambling.
pub fn channel_encode(type1: &[u8], colour: &[u8]) -> Vec<u8> {
    let a = match type1.len() {
        60 => 11,
        124 => 101,
        268 => 103,
        other => panic!("no signalling channel of {other} bits"),
    };
    let mut type2 = block_code(type1);
    type2.extend([0u8; 4]);
    scramble(&interleave(&rcpc(&type2), a), colour)
}

/// Pad a MAC block, with the fill bits of EN 300 396-3 clause 8.5.5.1. Returns whether fill
/// bits were needed.
pub fn fill(mut pdu: Vec<u8>, size: usize) -> (Vec<u8>, bool) {
    assert!(pdu.len() <= size, "PDU of {} bits in {size}", pdu.len());
    let needed = pdu.len() < size;
    if needed {
        pdu.push(1);
        pdu.resize(size, 0);
    }
    (pdu, needed)
}

// ---------------------------------------------------------------- PDUs

/// The fields of the synchronisation burst's first block.
#[derive(Clone, Copy)]
pub struct Sync {
    pub system_code: u32,
    /// 0 direct, 1 repeater, 2 gateway, 3 repeater and gateway.
    pub comm: u32,
    pub master_link: u32,
    pub ab_usage: u32,
    /// 0 clear, 1 DM-2-C, 2 DM-2-A, 3 DM-2-B.
    pub encryption: u32,
}

impl Default for Sync {
    fn default() -> Self {
        Self {
            system_code: 0b1101,
            comm: 0,
            master_link: 0,
            ab_usage: 0,
            encryption: 0,
        }
    }
}

impl Sync {
    /// SCH/S of DMAC-SYNC (table 21) for slot `tn` of frame `fnr`.
    pub fn sch_s(&self, tn: u32, fnr: u32) -> Vec<u8> {
        let mut b = Vec::new();
        field(&mut b, self.system_code, 4);
        field(&mut b, 0, 2);
        field(&mut b, self.comm, 2);
        field(
            &mut b,
            if matches!(self.comm, 1 | 3) {
                self.master_link
            } else {
                0
            },
            1,
        );
        field(&mut b, 0, 1);
        field(&mut b, self.ab_usage, 2);
        field(&mut b, tn - 1, 2);
        field(&mut b, fnr, 5);
        field(&mut b, self.encryption, 2);
        if self.encryption == 0 {
            field(&mut b, 0, 32);
            field(&mut b, 0, 7);
        } else {
            field(&mut b, 0x0123_4567, 29);
            field(&mut b, 0, 1);
            field(&mut b, 1, 4);
            field(&mut b, 3, 5);
        }
        assert_eq!(b.len(), 60);
        b
    }
}

/// Addresses of a message: type (0 true, 1 pseudo, 2 none) and value.
#[derive(Clone, Copy)]
pub struct Addresses {
    pub destination: (u32, u32),
    pub source: (u32, u32),
    pub mcc: u32,
    pub mnc: u32,
    /// Repeater or gateway address.
    pub via: u32,
}

impl Addresses {
    pub fn group(source: u32, group: u32) -> Self {
        Self {
            destination: (0, group),
            source: (0, source),
            mcc: 262,
            mnc: 1001,
            via: 0,
        }
    }

    pub fn mni(&self) -> u32 {
        (self.mcc << 14) | self.mnc
    }

    fn put(&self, b: &mut Vec<u8>, comm: u32) {
        field(b, self.destination.0, 2);
        if self.destination.0 != 2 {
            field(b, self.destination.1, 24);
        }
        field(b, self.source.0, 2);
        if self.source.0 != 2 {
            field(b, self.source.1, 24);
        }
        if comm < 2 || self.destination.0 == 0 || self.source.0 == 0 {
            field(b, self.mni(), 24);
        }
    }

    /// The colour code of traffic and SCH/F for this communication type.
    pub fn colour(&self, comm: u32) -> Vec<u8> {
        let network = if comm == 0 { self.mni() } else { self.via };
        colour_code(network, self.source.1)
    }
}

/// SCH/H of DMAC-SYNC (table 22): `message` type and its elements and DM-SDU in `body`. With
/// `slots` > 0 the body is the first fragment and must fill the block.
pub fn sch_h(
    sync: &Sync,
    a: &Addresses,
    countdown: u32,
    slots: u32,
    message: u32,
    body: &[u8],
) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, a.via, 10);
    let fill_at = b.len();
    field(&mut b, 0, 1);
    field(&mut b, u32::from(slots > 0), 1);
    if slots > 0 {
        field(&mut b, slots, 4);
    }
    field(&mut b, countdown, 2);
    a.put(&mut b, sync.comm);
    field(&mut b, message, 5);
    b.extend_from_slice(body);
    let (mut b, filled) = fill(b, 124);
    b[fill_at] = u8::from(filled);
    b
}

/// DMAC-DATA (table 23) for SCH/F (268 bits) or STCH (124).
pub fn mac_data(
    comm: u32,
    a: &Addresses,
    second_stolen: bool,
    message: u32,
    body: &[u8],
    size: usize,
) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, 0, 2);
    field(&mut b, 0, 1); // fill bit indication, set below
    field(&mut b, u32::from(second_stolen), 1);
    field(&mut b, 0, 1); // fragmentation
    field(&mut b, 0, 1); // null
    field(&mut b, 0, 2); // frame countdown
    field(&mut b, 0, 2); // encryption
    a.put(&mut b, comm);
    field(&mut b, message, 5);
    b.extend_from_slice(body);
    let (mut b, filled) = fill(b, size);
    b[2] = u8::from(filled);
    b
}

/// DMAC-FRAG (`end` false) or DMAC-END (tables 24 and 25) on SCH/F.
pub fn mac_fragment(end: bool, data: &[u8]) -> Vec<u8> {
    let mut b = vec![0, 1, u8::from(end), 0];
    b.extend_from_slice(data);
    let (mut b, filled) = fill(b, 268);
    b[3] = u8::from(filled);
    b
}

/// Elements of DM-SETUP and DM-OCCUPIED (tables 31 and 36) for a speech call.
pub fn call_elements(group: bool, end_to_end: bool) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, 0, 1); // timing flag
    field(&mut b, 0, 1); // LCH in frame 3
    field(&mut b, 1, 1); // pre-emption
    field(&mut b, 3, 3); // power class
    field(&mut b, 0, 1); // power control
    field(&mut b, 0, 2);
    field(&mut b, 0, 1); // dual watch
    field(&mut b, 0, 1); // two frequency
    field(&mut b, 0, 4); // circuit mode: speech
    field(&mut b, 0, 4);
    field(&mut b, 0, 2); // priority
    field(&mut b, u32::from(end_to_end), 1);
    field(&mut b, u32::from(group), 1);
    field(&mut b, 0, 3);
    b
}

/// DM-SDS UDATA elements (table 45) carrying user defined data 4.
pub fn sds_data4(data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, 4, 4); // time remaining
    field(&mut b, 0, 1);
    field(&mut b, 0, 2);
    field(&mut b, 0, 1); // no FCS
    field(&mut b, 0, 1); // no additional address
    field(&mut b, 3, 4); // SDTI: length indicator and user defined data 4
    field(&mut b, data.len() as u32, 11);
    b.extend_from_slice(data);
    b
}

/// DM-SDS UDATA elements with a precoded status.
pub fn sds_status(status: u32) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, 0, 9);
    field(&mut b, 4, 4);
    field(&mut b, status, 16);
    b
}

/// A text message of the SDS-TL text messaging protocol, Latin-1 (EN 300 392-2 tables 29.14
/// and 29.28).
pub fn sds_text(text: &str) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, 0x82, 8);
    field(&mut b, 0, 4); // SDS-TRANSFER
    field(&mut b, 0, 4); // no report, no short form, no storage
    field(&mut b, 7, 8); // message reference
    field(&mut b, 0, 1); // no time stamp
    field(&mut b, 1, 7); // Latin-1
    for c in text.bytes() {
        field(&mut b, u32::from(c), 8);
    }
    b
}

// ---------------------------------------------------------------- bursts

/// The phase step of a bit pair in units of pi/4 (table 1).
fn step(a: u8, b: u8) -> i32 {
    match (a, b) {
        (1, 1) => -3,
        (0, 1) => 3,
        (0, 0) => 1,
        _ => -1,
    }
}

/// The phase adjustment pair: minus the sum of the steps of symbols 8 to 126 (tables 18, 67).
fn phase_adjustment(burst: &mut [u8]) {
    let sum: i32 = (8..=126)
        .map(|n| step(burst[2 * n - 2], burst[2 * n - 1]))
        .sum();
    let want = (-sum).rem_euclid(8);
    let pair = match want {
        1 => (0, 0),
        3 => (0, 1),
        5 => (1, 1),
        _ => (1, 0),
    };
    burst[12] = pair.0;
    burst[13] = pair.1;
}

/// A synchronisation burst (table 16) from the two multiplexed blocks.
pub fn sync_burst(block1: &[u8], block2: &[u8]) -> Vec<u8> {
    let mut b = text_bits("000101000111");
    b.extend([0, 0]);
    b.extend([1u8; 8]);
    b.extend([0u8; 64]);
    b.extend([1u8; 8]);
    b.extend_from_slice(block1);
    b.extend(text_bits("11000001100111001110100111000001100111"));
    b.extend_from_slice(block2);
    b.extend([0, 0]);
    assert_eq!(b.len(), 470);
    phase_adjustment(&mut b);
    b
}

/// A normal burst (table 15) with training sequence 1 (traffic, SCH/F) or 2 (stolen).
pub fn normal_burst(block1: &[u8], block2: &[u8], stolen: bool) -> Vec<u8> {
    let (preamble, training) = if stolen {
        ("100110101001", "0111101001000011011110")
    } else {
        ("001100100011", "1101000011101001110100")
    };
    let mut b = text_bits(preamble);
    b.extend([0, 0]);
    b.extend_from_slice(block1);
    b.extend(text_bits(training));
    b.extend_from_slice(block2);
    b.extend([0, 0]);
    assert_eq!(b.len(), 470);
    phase_adjustment(&mut b);
    b
}

// ---------------------------------------------------------------- the air

/// Bursts placed on a slot grid. Slot 0 is timeslot 1 of frame 1.
#[derive(Default)]
pub struct Air {
    pub bursts: Vec<(usize, Vec<u8>)>,
}

pub fn tn(slot: usize) -> u32 {
    (slot % 4) as u32 + 1
}

pub fn fnr(slot: usize) -> u32 {
    ((slot / 4) % 18) as u32 + 1
}

impl Air {
    pub fn sync_pdu(&mut self, slot: usize, sync: &Sync, block2: &[u8]) {
        let zero = vec![0u8; 30];
        let one = channel_encode(&sync.sch_s(tn(slot), fnr(slot)), &zero);
        let two = channel_encode(block2, &zero);
        self.bursts.push((slot, sync_burst(&one, &two)));
    }

    /// A message in a synchronisation burst.
    #[allow(clippy::too_many_arguments)]
    pub fn message(
        &mut self,
        slot: usize,
        sync: &Sync,
        a: &Addresses,
        countdown: u32,
        message: u32,
        body: &[u8],
    ) {
        let block = sch_h(sync, a, countdown, 0, message, body);
        self.sync_pdu(slot, sync, &block);
    }

    /// A full speech slot: 432 bits from the speech encoder, scrambled.
    pub fn traffic(&mut self, slot: usize, speech: &[u8], colour: &[u8]) {
        let type5 = scramble(speech, colour);
        self.bursts
            .push((slot, normal_burst(&type5[..216], &type5[216..], false)));
    }

    /// A signalling slot (SCH/F).
    pub fn full(&mut self, slot: usize, type1: &[u8], colour: &[u8]) {
        let type5 = channel_encode(type1, colour);
        self.bursts
            .push((slot, normal_burst(&type5[..216], &type5[216..], false)));
    }

    /// A stolen slot: STCH in the first half, STCH or the given scrambled bits in the second.
    pub fn stolen(
        &mut self,
        slot: usize,
        first: &[u8],
        second: Result<&[u8], &[u8]>,
        colour: &[u8],
    ) {
        let one = channel_encode(first, colour);
        let two = match second {
            Ok(type1) => channel_encode(type1, colour),
            Err(raw) => raw.to_vec(),
        };
        self.bursts.push((slot, normal_burst(&one, &two, true)));
    }

    /// Without the bursts before `slot`, for a receiver that tunes in late.
    pub fn starting_at(mut self, slot: usize) -> Self {
        self.bursts.retain(|(s, _)| *s >= slot);
        self
    }

    /// The bursts as samples at 144 kHz.
    pub fn signal(&self, channel: &Channel) -> Vec<Complex32> {
        let last = self.bursts.iter().map(|(s, _)| *s).max().unwrap_or(0);
        let first = self.bursts.iter().map(|(s, _)| *s).min().unwrap_or(0);
        let start = first.saturating_sub(2);
        let length = (last + 4 - start) * SLOT;
        let taps = pulse();
        let mut clean = vec![Complex32::new(0.0, 0.0); length + taps.len()];
        for (slot, bits) in &self.bursts {
            // SN0, the phase reference, is 17 symbols after the start of the slot (table 14).
            let origin = (slot - start) * SLOT + 17 * SPS;
            let mut phase = 0.0f64;
            let mut symbols = vec![phase];
            for pair in bits.as_chunks::<2>().0 {
                phase += f64::from(step(pair[0], pair[1])) * PI / 4.0;
                symbols.push(phase);
            }
            for (n, phase) in symbols.iter().enumerate() {
                let value = Complex32::new(phase.cos() as f32, phase.sin() as f32);
                for (j, tap) in taps.iter().enumerate() {
                    clean[origin + n * SPS + j] += value * *tap;
                }
            }
        }
        channel.apply(&clean)
    }
}

/// Root raised cosine, roll-off 0.35, unit energy, 8 samples per symbol.
fn pulse() -> Vec<f32> {
    let alpha = 0.35;
    let mut taps: Vec<f64> = (-64i32..=64)
        .map(|i| {
            let t = f64::from(i) / SPS as f64;
            let denominator = PI * t * (1.0 - (4.0 * alpha * t).powi(2));
            if i == 0 {
                1.0 + alpha * (4.0 / PI - 1.0)
            } else if denominator.abs() < 1e-9 {
                let x = PI / (4.0 * alpha);
                alpha / 2f64.sqrt() * ((1.0 + 2.0 / PI) * x.sin() + (1.0 - 2.0 / PI) * x.cos())
            } else {
                ((PI * t * (1.0 - alpha)).sin() + 4.0 * alpha * t * (PI * t * (1.0 + alpha)).cos())
                    / denominator
            }
        })
        .collect();
    let energy = taps.iter().map(|v| v * v).sum::<f64>().sqrt();
    for tap in &mut taps {
        *tap /= energy;
    }
    taps.into_iter().map(|v| v as f32).collect()
}

/// What happens on the way.
#[derive(Clone, Copy)]
pub struct Channel {
    pub offset_hz: f64,
    /// Samples (with fraction) by which the receiver's time is shifted.
    pub delay: f64,
    /// Energy per symbol over noise density, dB; `None` is noiseless.
    pub es_n0_db: Option<f64>,
    pub seed: u64,
}

impl Default for Channel {
    fn default() -> Self {
        Self {
            offset_hz: 0.0,
            delay: 0.0,
            es_n0_db: None,
            seed: 1,
        }
    }
}

impl Channel {
    pub fn apply(&self, clean: &[Complex32]) -> Vec<Complex32> {
        let mut noise = Noise(self.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        // The pulse has unit energy and the symbols unit amplitude, so Es = 1.
        let sigma = self
            .es_n0_db
            .map_or(0.0, |db| (10f64.powf(-db / 10.0) / 2.0).sqrt());
        let whole = self.delay.floor() as usize;
        let fraction = (self.delay - self.delay.floor()) as f32;
        (0..clean.len() + whole)
            .map(|n| {
                let at = |i: usize| clean.get(i).copied().unwrap_or_default();
                let value = match n.checked_sub(whole) {
                    Some(i) => {
                        at(i) * (1.0 - fraction)
                            + i.checked_sub(1).map(at).unwrap_or_default() * fraction
                    }
                    None => Complex32::default(),
                };
                let angle = TAU * self.offset_hz * n as f64 / 144_000.0 + 0.4;
                let (x, y) = noise.gauss();
                value * Complex32::new(angle.cos() as f32, angle.sin() as f32)
                    + Complex32::new((x * sigma) as f32, (y * sigma) as f32)
            })
            .collect()
    }
}

/// Deterministic Gaussian noise (xorshift and Box-Muller).
pub struct Noise(pub u64);

impl Noise {
    pub fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn gauss(&mut self) -> (f64, f64) {
        let r = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        let a = TAU * self.uniform();
        (r * a.cos(), r * a.sin())
    }

    pub fn bits(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| u8::from(self.uniform() < 0.5)).collect()
    }
}
