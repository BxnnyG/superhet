//! Burst receiver for direct mode (EN 300 396-2 clause 9.4). Direct mode has a carrier only
//! while somebody transmits, so nothing here tracks a loop: the matched filter output is
//! correlated with the training sequences on the *phase steps* between symbols, which finds a
//! burst and its timing without knowing the carrier offset, and the argument of the correlation
//! *is* that offset. Each burst is then demodulated on its own.
//!
//! Positions are sample indices of the filtered stream at 144 kHz (8 samples per symbol).
//! A burst's position `t0` is the instant of its first symbol (SN1); the timeslot starts 18
//! symbols earlier for both burst types, so two bursts in the same slot of a frame are a
//! multiple of a frame apart.

use std::f32::consts::{FRAC_PI_4, TAU};

use num_complex::Complex32;

use super::{SYNC_BLOCK_1, coding, pdu};
use crate::tetra::phy::{SPS, bits_step, rrc_taps};

/// Samples of a timeslot (255 symbols, clause 9.3.2).
pub const SLOT: i64 = 255 * SPS as i64;
/// Samples of a frame of four timeslots.
pub const FRAME: i64 = 4 * SLOT;
/// Symbols of a burst (470 bits, clause 9.4.3).
const SYMBOLS: usize = 235;
/// Index (from zero) of the last symbol of both training sequences (bit 252).
const TRAINING_END: usize = 125;

/// The preambles (the first 12 bits of a burst) and training sequences (ending with bit 252) of
/// clauses 9.4.3.3.3 and 9.4.3.3.4.
pub const SYNC_PREAMBLE: [u8; 12] = [0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 1, 1];
pub const NORMAL_PREAMBLE_1: [u8; 12] = [0, 0, 1, 1, 0, 0, 1, 0, 0, 0, 1, 1];
pub const NORMAL_PREAMBLE_2: [u8; 12] = [1, 0, 0, 1, 1, 0, 1, 0, 1, 0, 0, 1];
pub const SYNC_TRAINING: [u8; 38] = [
    1, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0, 0, 1, 1, 1, 0, 1, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 1,
    1, 0, 0, 1, 1, 1,
];
pub const NORMAL_TRAINING_1: [u8; 22] = [
    1, 1, 0, 1, 0, 0, 0, 0, 1, 1, 1, 0, 1, 0, 0, 1, 1, 1, 0, 1, 0, 0,
];
pub const NORMAL_TRAINING_2: [u8; 22] = [
    0, 1, 1, 1, 1, 0, 1, 0, 0, 1, 0, 0, 0, 0, 1, 1, 0, 1, 1, 1, 1, 0,
];

/// Smallest normalised correlation of a synchronisation burst and of a normal burst.
const SYNC_THRESHOLD: f32 = 0.6;
const NORMAL_THRESHOLD: f32 = 0.6;
/// Preamble and training bits that may be wrong (of 50 and of 34).
const SYNC_ERRORS: usize = 7;
const NORMAL_ERRORS: usize = 5;
/// Input components beyond this (or not finite) are a fault of the source and read as zero.
const MAX_INPUT: f32 = 1e6;
/// Normal bursts are searched for this long after a direct mode synchronisation burst. Without
/// one nothing in them can be read, and searching only for synchronisation bursts is what keeps
/// the idle receiver cheap next to the trunked mode demodulator.
const NORMAL_SEARCH: i64 = 5 * 144_000;
/// Input is processed in pieces short enough that the search for normal bursts has started
/// before the slot after the synchronisation burst is correlated.
const PIECE: usize = 1024;
/// A correlation peak must be the largest within this many samples on each side.
const PEAK: usize = SPS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Synchronisation burst (DSB).
    Sync,
    /// Normal burst with training sequence 1: traffic or SCH/F.
    Normal,
    /// Normal burst with training sequence 2: stolen (STCH).
    Stolen,
}

/// A demodulated burst.
#[derive(Clone, Debug)]
pub struct Burst {
    pub kind: Kind,
    pub t0: i64,
    /// Soft values of the 470 bits.
    pub soft: Vec<f32>,
    /// Carrier offset, radians per symbol.
    pub offset: f32,
    /// Mean amplitude of the burst's symbols.
    pub level: f32,
}

impl Burst {
    /// Bits `from..to` (zero based, BN1 is 0).
    #[must_use]
    pub fn bits(&self, from: usize, to: usize) -> &[f32] {
        &self.soft[from..to]
    }
}

/// The known symbols of one burst type: its preamble and its training sequence. Both are
/// correlated coherently; the training sequence alone occurs too often in the data.
struct Pattern {
    kind: Kind,
    /// Symbol index in the burst and `e^(-j step)` of the known step.
    reference: Vec<(usize, Complex32)>,
    bits: Vec<(usize, u8)>,
}

impl Pattern {
    fn new(kind: Kind, preamble: &[u8], training: &[u8]) -> Self {
        let first = 2 * (TRAINING_END + 1) - training.len();
        let bits: Vec<(usize, u8)> = preamble
            .iter()
            .enumerate()
            .chain(training.iter().enumerate().map(|(i, b)| (first + i, b)))
            .map(|(i, b)| (i, *b))
            .collect();
        let reference = bits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[a, b]| {
                let step = bits_step([a.1, b.1]) as f32 * FRAC_PI_4;
                (a.0 / 2, Complex32::from_polar(1.0, -step))
            })
            .collect();
        Self {
            kind,
            reference,
            bits,
        }
    }
}

/// Does SCH/S of this synchronisation burst decode as direct mode? A trunked mode cell's
/// synchronisation burst has the same training sequence but not the system code.
fn is_direct_mode(burst: &Burst) -> bool {
    let block = burst.bits(SYNC_BLOCK_1.0, SYNC_BLOCK_1.1);
    coding::decode(coding::SCH_S, block, 0)
        .and_then(|bits| pdu::parse_sch_s(&bits))
        .is_some()
}

/// Dot product in eight lanes (a plain float sum is not vectorised).
fn dot(samples: &[f32], taps: &[f32]) -> f32 {
    let (blocks, rest) = samples.as_chunks::<8>();
    let (tap_blocks, tap_rest) = taps.as_chunks::<8>();
    let mut lanes = [0.0f32; 8];
    for (block, tap) in blocks.iter().zip(tap_blocks) {
        for ((lane, x), t) in lanes.iter_mut().zip(block).zip(tap) {
            *lane += x * t;
        }
    }
    let tail: f32 = rest.iter().zip(tap_rest).map(|(x, t)| x * t).sum();
    lanes.iter().sum::<f32>() + tail
}

pub struct Scanner {
    taps: Vec<f32>,
    invert: bool,
    /// Input not yet filtered, real and imaginary parts apart so the filter vectorises.
    pending_re: Vec<f32>,
    pending_im: Vec<f32>,
    /// Filtered samples from `base` on, and their phase steps over one symbol.
    y: Vec<Complex32>,
    d_re: Vec<f32>,
    d_im: Vec<f32>,
    /// Magnitude of each phase step.
    m: Vec<f32>,
    /// Scratch of the correlation.
    sum: [Vec<f32>; 3],
    base: i64,
    /// Correlation quality of the three patterns, from `base` on.
    q: [Vec<f32>; 3],
    patterns: [Pattern; 3],
    /// Next training sequence end to judge.
    next: i64,
    /// Position up to which normal bursts are searched for.
    normal_until: i64,
}

impl Scanner {
    #[must_use]
    pub fn new(invert: bool) -> Self {
        Self {
            taps: rrc_taps(),
            invert,
            pending_re: Vec::new(),
            pending_im: Vec::new(),
            y: Vec::new(),
            d_re: Vec::new(),
            d_im: Vec::new(),
            sum: [Vec::new(), Vec::new(), Vec::new()],
            m: Vec::new(),
            base: 0,
            q: [Vec::new(), Vec::new(), Vec::new()],
            patterns: [
                Pattern::new(Kind::Sync, &SYNC_PREAMBLE, &SYNC_TRAINING),
                Pattern::new(Kind::Normal, &NORMAL_PREAMBLE_1, &NORMAL_TRAINING_1),
                Pattern::new(Kind::Stolen, &NORMAL_PREAMBLE_2, &NORMAL_TRAINING_2),
            ],
            next: 0,
            normal_until: 0,
        }
    }

    /// Samples filtered so far (the time base of the positions).
    #[must_use]
    pub fn position(&self) -> i64 {
        self.base + self.y.len() as i64
    }

    /// Feed baseband samples; appends the bursts that are now complete.
    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<Burst>) {
        for piece in iq.chunks(PIECE) {
            self.take(piece);
            self.filter(out);
        }
    }

    /// The same for samples that already went through the matched filter (and the inversion),
    /// as the trunked mode demodulator's do: in `auto` mode the filter runs only once.
    pub fn process_filtered(&mut self, filtered: &[Complex32], out: &mut Vec<Burst>) {
        for piece in filtered.chunks(PIECE) {
            for &value in piece {
                self.push(value);
            }
            self.search(out);
        }
    }

    fn search(&mut self, out: &mut Vec<Burst>) {
        self.correlate();
        self.detect(out);
        self.discard();
    }

    fn push(&mut self, value: Complex32) {
        // Also false for NaN.
        let sound = value.re.abs() <= MAX_INPUT && value.im.abs() <= MAX_INPUT;
        let value = if sound {
            value
        } else {
            Complex32::new(0.0, 0.0)
        };
        let i = self.y.len();
        self.y.push(value);
        let step = if i >= SPS {
            value * self.y[i - SPS].conj()
        } else {
            Complex32::new(0.0, 0.0)
        };
        self.d_re.push(step.re);
        self.d_im.push(step.im);
        self.m.push(step.norm_sqr().sqrt());
    }

    fn take(&mut self, iq: &[Complex32]) {
        for &x in iq {
            // Also false for NaN.
            let sound = x.re.abs() <= MAX_INPUT && x.im.abs() <= MAX_INPUT;
            let (re, im) = if sound { (x.re, x.im) } else { (0.0, 0.0) };
            self.pending_re.push(re);
            self.pending_im.push(if self.invert { -im } else { im });
        }
    }

    fn filter(&mut self, out: &mut Vec<Burst>) {
        let n = self.taps.len();
        if self.pending_re.len() < n {
            return;
        }
        let outputs = self.pending_re.len() - n + 1;
        for start in 0..outputs {
            let value = Complex32::new(
                dot(&self.pending_re[start..start + n], &self.taps),
                dot(&self.pending_im[start..start + n], &self.taps),
            );
            self.push(value);
        }
        self.pending_re.drain(..outputs);
        self.pending_im.drain(..outputs);
        self.search(out);
    }

    /// Correlation at training sequence end `i` (index into the phase steps).
    fn correlation(&self, pattern: &Pattern, i: usize) -> Complex32 {
        let start = i - TRAINING_END * SPS;
        let mut sum = Complex32::new(0.0, 0.0);
        for (symbol, reference) in &pattern.reference {
            let at = start + symbol * SPS;
            sum += Complex32::new(self.d_re[at], self.d_im[at]) * reference;
        }
        sum
    }

    /// Extend the correlation quality over the new samples: for all of them at once, known
    /// symbol by known symbol, which the compiler turns into vector code.
    fn correlate(&mut self) {
        let span = TRAINING_END * SPS + SPS;
        for (pattern, q) in self.patterns.iter().zip(&mut self.q) {
            let end = self.y.len();
            q.resize(q.len().max(span.min(end)), 0.0);
            let from = q.len();
            let count = end - from;
            if pattern.kind != Kind::Sync && self.base + from as i64 >= self.normal_until {
                q.resize(end, 0.0);
                continue;
            }
            if count == 0 {
                continue;
            }
            for sum in &mut self.sum {
                sum.clear();
                sum.resize(count, 0.0);
            }
            let [re, im, magnitude] = &mut self.sum;
            for (symbol, reference) in &pattern.reference {
                let at = from - TRAINING_END * SPS + symbol * SPS;
                let d = self.d_re[at..at + count].iter();
                let d = d.zip(&self.d_im[at..at + count]);
                for ((re, im), (x, y)) in re.iter_mut().zip(im.iter_mut()).zip(d) {
                    *re += x * reference.re - y * reference.im;
                    *im += x * reference.im + y * reference.re;
                }
                for (total, m) in magnitude.iter_mut().zip(&self.m[at..at + count]) {
                    *total += m;
                }
            }
            q.extend(re.iter().zip(im.iter()).zip(magnitude.iter()).map(
                |((re, im), magnitude)| {
                    if *magnitude > 0.0 {
                        (re * re + im * im).sqrt() / magnitude
                    } else {
                        0.0
                    }
                },
            ));
        }
    }

    fn detect(&mut self, out: &mut Vec<Burst>) {
        let behind = (SYMBOLS - TRAINING_END + 1) * SPS;
        let ahead = TRAINING_END * SPS + 2 * SPS;
        while self.next + (behind as i64) < self.position() {
            let at = self.next;
            self.next += 1;
            let i = at - self.base;
            if i < ahead as i64 {
                continue;
            }
            let i = i as usize;
            for which in 0..3 {
                let pattern = &self.patterns[which];
                let threshold = if pattern.kind == Kind::Sync {
                    SYNC_THRESHOLD
                } else {
                    NORMAL_THRESHOLD
                };
                let q = &self.q[which];
                if q[i] < threshold
                    || q[i - PEAK..i].iter().any(|v| *v >= q[i])
                    || q[i + 1..=i + PEAK].iter().any(|v| *v > q[i])
                {
                    continue;
                }
                if let Some(burst) = self.demodulate(pattern, i) {
                    if burst.kind == Kind::Sync && is_direct_mode(&burst) {
                        self.normal_until = burst.t0 + NORMAL_SEARCH;
                    }
                    out.push(burst);
                }
            }
        }
    }

    /// Demodulate the burst whose training sequence ends at index `i`; `None` when too many of
    /// its training bits are wrong.
    fn demodulate(&self, pattern: &Pattern, i: usize) -> Option<Burst> {
        let start = i - TRAINING_END * SPS;
        // The correlation says where the burst is to within a few samples; the symbol rate
        // line of its envelope (Oerder and Meyr, over all 235 symbols) gives the sampling
        // instant much better.
        // Summed per sample phase first: only eight rotations are needed, not one per sample.
        let mut envelope = [0.0f32; SPS];
        for symbol in self.y[start..start + SYMBOLS * SPS].as_chunks::<SPS>().0 {
            for (sum, sample) in envelope.iter_mut().zip(symbol) {
                *sum += sample.norm_sqr();
            }
        }
        let line: Complex32 = envelope
            .iter()
            .enumerate()
            .map(|(n, &power)| Complex32::from_polar(power, -TAU * n as f32 / SPS as f32))
            .sum();
        let half = SPS as f32 / 2.0;
        let shift = (-line.arg() / TAU * SPS as f32 + half).rem_euclid(SPS as f32) - half;
        let at = |k: usize| {
            let position = (start + k * SPS) as f32;
            let whole = shift.floor();
            let lower = (position + whole) as usize;
            let fraction = shift - whole;
            let value = |i: usize| self.y[i] * (1.0 - fraction) + self.y[i + 1] * fraction;
            (value(lower), value(lower - SPS))
        };
        let steps: Vec<(Complex32, f32)> = (0..SYMBOLS)
            .map(|k| {
                let (now, before) = at(k);
                (now * before.conj(), now.norm())
            })
            .collect();
        let sum = self.correlation(pattern, i);
        let mut offset = sum.arg();
        // One decision-directed pass over the whole burst refines the offset.
        let mut fine = Complex32::new(0.0, 0.0);
        for (step, _) in &steps {
            let step = *step * Complex32::from_polar(1.0, -offset);
            let decided = Complex32::new(step.re.signum(), step.im.signum());
            fine += step * decided.conj();
        }
        if fine.norm_sqr() > 0.0 {
            offset += fine.arg();
        }
        let rotation = Complex32::from_polar(1.0, -offset);
        let mut soft = Vec::with_capacity(2 * SYMBOLS);
        let mut magnitude = 0.0f32;
        let mut level = 0.0f32;
        for (step, amplitude) in &steps {
            let step = *step * rotation;
            magnitude += step.norm();
            level += amplitude;
            // Bit pairs of table 1 (clause 5.4): the first is the sign of the step, the second
            // tells 3 pi/4 from pi/4.
            soft.push(-step.im);
            soft.push(-step.re);
        }
        if magnitude <= 0.0 {
            return None;
        }
        let scale = SYMBOLS as f32 / magnitude;
        for value in &mut soft {
            *value *= scale;
        }
        let wrong = pattern
            .bits
            .iter()
            .filter(|(at, bit)| u8::from(soft[*at] > 0.0) != *bit)
            .count();
        let allowed = if pattern.kind == Kind::Sync {
            SYNC_ERRORS
        } else {
            NORMAL_ERRORS
        };
        (wrong <= allowed).then(|| Burst {
            kind: pattern.kind,
            t0: self.base + start as i64,
            soft,
            offset,
            level: level / SYMBOLS as f32,
        })
    }

    fn discard(&mut self) {
        // Keep a training sequence's worth of history before the next position to judge.
        let history = (TRAINING_END * SPS + 2 * SPS + PEAK) as i64;
        let drop = (self.next - history - self.base).max(0) as usize;
        // In larger pieces, so the buffers are not shifted on every call.
        if drop < 4096 {
            return;
        }
        self.y.drain(..drop);
        self.d_re.drain(..drop);
        self.d_im.drain(..drop);
        self.m.drain(..drop);
        for q in &mut self.q {
            q.drain(..drop);
        }
        self.base += drop as i64;
    }
}
