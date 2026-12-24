//! Burst receiver for direct mode (EN 300 396-2 clause 9.4). Direct mode has a carrier only
//! while somebody transmits, so nothing here tracks a loop: the matched filter output is
//! correlated with the training sequences on the *phase steps* between symbols, which finds a
//! burst and its timing without knowing the carrier offset, and the argument of the correlation
//! *is* that offset. Each burst is then demodulated on its own.
//!
//! Positions are sample indices of the filtered stream at 144 kHz (8 samples per symbol).
//! A burst's position `t0` is the instant of its first symbol (SN1); the timeslot starts 17
//! symbols earlier for both burst types, so two bursts in the same slot of a frame are a
//! multiple of a frame apart.

use std::f32::consts::FRAC_PI_4;

use num_complex::Complex32;

use crate::tetra::phy::{SPS, bits_step, rrc_taps};

/// Samples of a timeslot (255 symbols, clause 9.3.2).
pub const SLOT: i64 = 255 * SPS as i64;
/// Samples of a frame of four timeslots.
pub const FRAME: i64 = 4 * SLOT;
/// Symbols of a burst (470 bits, clause 9.4.3).
const SYMBOLS: usize = 235;
/// Index (from zero) of the last symbol of both training sequences (bit 252).
const TRAINING_END: usize = 125;

/// Preamble-independent training sequences (clause 9.4.3.3.3 and 9.4.3.3.4).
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
/// Training sequence bits that may be wrong.
const SYNC_ERRORS: usize = 5;
const NORMAL_ERRORS: usize = 4;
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

struct Pattern {
    kind: Kind,
    /// `e^(-j step)` of each symbol of the training sequence.
    reference: Vec<Complex32>,
    bits: &'static [u8],
}

impl Pattern {
    fn new(kind: Kind, bits: &'static [u8]) -> Self {
        let reference = bits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| Complex32::from_polar(1.0, -(bits_step(*pair) as f32) * FRAC_PI_4))
            .collect();
        Self {
            kind,
            reference,
            bits,
        }
    }
}

pub struct Scanner {
    taps: Vec<f32>,
    invert: bool,
    pending: Vec<Complex32>,
    /// Filtered samples from `base` on, and their phase steps over one symbol.
    y: Vec<Complex32>,
    d: Vec<Complex32>,
    base: i64,
    /// Correlation quality of the three patterns, from `base` on.
    q: [Vec<f32>; 3],
    patterns: [Pattern; 3],
    /// Next training sequence end to judge.
    next: i64,
}

impl Scanner {
    #[must_use]
    pub fn new(invert: bool) -> Self {
        Self {
            taps: rrc_taps(),
            invert,
            pending: Vec::new(),
            y: Vec::new(),
            d: Vec::new(),
            base: 0,
            q: [Vec::new(), Vec::new(), Vec::new()],
            patterns: [
                Pattern::new(Kind::Sync, &SYNC_TRAINING),
                Pattern::new(Kind::Normal, &NORMAL_TRAINING_1),
                Pattern::new(Kind::Stolen, &NORMAL_TRAINING_2),
            ],
            next: 0,
        }
    }

    /// Samples filtered so far (the time base of the positions).
    #[must_use]
    pub fn position(&self) -> i64 {
        self.base + self.y.len() as i64
    }

    /// Feed baseband samples; appends the bursts that are now complete.
    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<Burst>) {
        if self.invert {
            self.pending.extend(iq.iter().map(Complex32::conj));
        } else {
            self.pending.extend_from_slice(iq);
        }
        self.filter();
        self.correlate();
        self.detect(out);
        self.discard();
    }

    fn filter(&mut self) {
        let n = self.taps.len();
        if self.pending.len() < n {
            return;
        }
        let outputs = self.pending.len() - n + 1;
        for start in 0..outputs {
            let mut value = Complex32::new(0.0, 0.0);
            for (tap, sample) in self.taps.iter().zip(&self.pending[start..start + n]) {
                value += *sample * *tap;
            }
            let i = self.y.len();
            self.y.push(value);
            self.d.push(if i >= SPS {
                value * self.y[i - SPS].conj()
            } else {
                Complex32::new(0.0, 0.0)
            });
        }
        self.pending.drain(..outputs);
    }

    /// Correlation at training sequence end `i` (index into `d`).
    fn correlation(&self, pattern: &Pattern, i: usize) -> (Complex32, f32) {
        let first = i - (pattern.reference.len() - 1) * SPS;
        let mut sum = Complex32::new(0.0, 0.0);
        let mut magnitude = 0.0f32;
        for (k, reference) in pattern.reference.iter().enumerate() {
            let step = self.d[first + k * SPS];
            sum += step * reference;
            magnitude += step.norm();
        }
        (sum, magnitude)
    }

    fn correlate(&mut self) {
        for which in 0..3 {
            for i in self.q[which].len()..self.y.len() {
                let span = self.patterns[which].reference.len() * SPS;
                let value = if i < span {
                    0.0
                } else {
                    let (sum, magnitude) = self.correlation(&self.patterns[which], i);
                    if magnitude > 0.0 {
                        sum.norm() / magnitude
                    } else {
                        0.0
                    }
                };
                self.q[which].push(value);
            }
        }
    }

    fn detect(&mut self, out: &mut Vec<Burst>) {
        let behind = (SYMBOLS - TRAINING_END) * SPS;
        let ahead = TRAINING_END * SPS + SPS;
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
                    out.push(burst);
                }
            }
        }
    }

    /// Demodulate the burst whose training sequence ends at index `i`; `None` when too many of
    /// its training bits are wrong.
    fn demodulate(&self, pattern: &Pattern, i: usize) -> Option<Burst> {
        let start = i - TRAINING_END * SPS;
        let (sum, _) = self.correlation(pattern, i);
        let mut offset = sum.arg();
        // One decision-directed pass over the whole burst refines the offset.
        let mut fine = Complex32::new(0.0, 0.0);
        for k in 0..SYMBOLS {
            let step = self.d[start + k * SPS] * Complex32::from_polar(1.0, -offset);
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
        for k in 0..SYMBOLS {
            let step = self.d[start + k * SPS] * rotation;
            magnitude += step.norm();
            level += self.y[start + k * SPS].norm();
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
        let first = 2 * (TRAINING_END + 1) - pattern.bits.len();
        let wrong = pattern
            .bits
            .iter()
            .zip(&soft[first..])
            .filter(|(bit, value)| u8::from(**value > 0.0) != **bit)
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
        self.d.drain(..drop);
        for q in &mut self.q {
            q.drain(..drop);
        }
        self.base += drop as i64;
    }
}
