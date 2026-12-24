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
                Pattern::new(Kind::Sync, &SYNC_PREAMBLE, &SYNC_TRAINING),
                Pattern::new(Kind::Normal, &NORMAL_PREAMBLE_1, &NORMAL_TRAINING_1),
                Pattern::new(Kind::Stolen, &NORMAL_PREAMBLE_2, &NORMAL_TRAINING_2),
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
        let start = i - TRAINING_END * SPS;
        let mut sum = Complex32::new(0.0, 0.0);
        let mut magnitude = 0.0f32;
        for (symbol, reference) in &pattern.reference {
            let step = self.d[start + symbol * SPS];
            sum += step * reference;
            magnitude += step.norm();
        }
        (sum, magnitude)
    }

    fn correlate(&mut self) {
        for which in 0..3 {
            for i in self.q[which].len()..self.y.len() {
                let span = TRAINING_END * SPS + SPS;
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
        let mut line = Complex32::new(0.0, 0.0);
        for n in 0..SYMBOLS * SPS {
            let phase = TAU * (n % SPS) as f32 / SPS as f32;
            line += Complex32::from_polar(self.y[start + n].norm_sqr(), -phase);
        }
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
        let (sum, _) = self.correlation(pattern, i);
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
        self.d.drain(..drop);
        for q in &mut self.q {
            q.drain(..drop);
        }
        self.base += drop as i64;
    }
}
