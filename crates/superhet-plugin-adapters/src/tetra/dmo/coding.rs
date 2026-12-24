//! Lower MAC coding of direct mode (EN 300 396-2 clause 8), shared with TMO
//! (EN 300 392-2 clause 8): CRC, the 16-state RCPC code of rate 2/3, block interleaving and
//! scrambling. Pure functions; `docs/tetra-dmo-notes.md` lists every constant with its clause.
//!
//! Soft values: one `f32` per bit, positive for a one, negative for a zero, magnitude is the
//! confidence.

/// Scrambling register taps (clause 8.2.5.2): the powers of the connection polynomial.
const TAPS: [u32; 14] = [1, 2, 4, 5, 7, 8, 10, 11, 12, 16, 22, 23, 26, 32];
/// Generator polynomials of the 16-state mother code (clause 8.2.3.1.1), bit j = coefficient D^j.
const GENERATORS: [u8; 4] = [0b1_0011, 0b1_1101, 0b1_0111, 0b1_1011];

/// A logical channel's block sizes (clause 8.3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    /// Type-1 (information) bits.
    pub info: usize,
    /// Type-3, -4 and -5 bits.
    pub coded: usize,
    /// Interleaver parameter `a`.
    pub a: usize,
}

/// Synchronisation signalling channel (clause 8.3.1.1).
pub const SCH_S: Channel = Channel {
    info: 60,
    coded: 120,
    a: 11,
};
/// Half slot signalling channel and stealing channel (clause 8.3.1.2).
pub const SCH_H: Channel = Channel {
    info: 124,
    coded: 216,
    a: 101,
};
/// Full slot signalling channel (clause 8.3.1.3).
pub const SCH_F: Channel = Channel {
    info: 268,
    coded: 432,
    a: 103,
};

/// The 30-bit DM colour code e(1)..e(30) (clause 8.2.4 of EN 300 396-3, -4, -5): the six least
/// significant bits of the MNI (direct), repeater address (via a repeater) or gateway address
/// (via a gateway) followed by the 24 bits of the source address, most significant first. Bit
/// 29 of the result is e(1).
#[must_use]
pub fn colour_code(network_part: u32, source: u32) -> u32 {
    ((network_part & 0x3f) << 24) | (source & 0x00ff_ffff)
}

/// Apply the scrambling sequence of a colour code to soft values (clause 8.2.5). Code 0 is used
/// for SCH/S and SCH/H of the synchronisation burst.
pub fn descramble(soft: &mut [f32], colour: u32) {
    for (value, bit) in soft.iter_mut().zip(Scrambler::new(colour)) {
        if bit == 1 {
            *value = -*value;
        }
    }
}

/// The scrambling sequence p(1), p(2), ... of a colour code.
pub struct Scrambler {
    /// Bit i holds p(k - 1 - i).
    history: u32,
}

impl Scrambler {
    #[must_use]
    pub fn new(colour: u32) -> Self {
        // p(k) = e(1 - k) for k = -29..0, p(-31) = p(-30) = 1 (equation 40). `colour` has e(1)
        // in bit 29: history bit i (p(-i)) is e(1 + i).
        let mut history = 0u32;
        for i in 0..30 {
            history |= ((colour >> (29 - i)) & 1) << i;
        }
        history |= 0b11 << 30;
        Self { history }
    }
}

impl Iterator for Scrambler {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        let mut bit = 0;
        for tap in TAPS {
            bit ^= (self.history >> (tap - 1)) & 1;
        }
        self.history = (self.history << 1) | bit;
        Some(u8::from(bit == 1))
    }
}

/// Undo the (K, a) block interleaver: b4(1 + (a i) mod K) = b3(i), i = 1..K (clause 8.2.4.1).
#[must_use]
pub fn deinterleave(soft: &[f32], a: usize) -> Vec<f32> {
    let k = soft.len();
    (1..=k).map(|i| soft[(a * i) % k]).collect()
}

/// The four mother code output bits for the register contents (bit j = input delayed by j).
fn mother(register: u8) -> [u8; 4] {
    GENERATORS.map(|g| (register & g).count_ones() as u8 & 1)
}

/// Viterbi decoding of the rate 2/3 RCPC code (clauses 8.2.3.1.2 and 8.2.3.1.3): of the eight
/// mother code bits of two input bits, the first and second bit of the first and the first bit
/// of the second are sent. The encoder starts and, with four tail bits, ends in state zero.
/// Returns the `coded.len() * 2 / 3` input bits (tail included).
#[must_use]
pub fn viterbi(coded: &[f32]) -> Vec<u8> {
    let steps = coded.len() * 2 / 3;
    let mut metric = [f32::NEG_INFINITY; 16];
    metric[0] = 0.0;
    let mut decisions = Vec::with_capacity(steps);
    for step in 0..steps {
        let base = step / 2 * 3;
        let soft = if step % 2 == 0 {
            [
                coded.get(base).copied().unwrap_or(0.0),
                coded.get(base + 1).copied().unwrap_or(0.0),
            ]
        } else {
            [coded.get(base + 2).copied().unwrap_or(0.0), 0.0]
        };
        let mut next = [f32::NEG_INFINITY; 16];
        let mut chosen = 0u16;
        for (state, &value) in metric.iter().enumerate() {
            if value == f32::NEG_INFINITY {
                continue;
            }
            for input in 0..2u8 {
                let register = ((state as u8) << 1) | input;
                let out = mother(register);
                let mut score = value;
                for (s, bit) in soft.iter().zip(out) {
                    score += if bit == 1 { *s } else { -*s };
                }
                let to = usize::from(register & 0x0f);
                if score > next[to] {
                    next[to] = score;
                    // The bit that leaves the register identifies the predecessor.
                    let dropped = (register >> 4) & 1;
                    chosen = (chosen & !(1 << to)) | (u16::from(dropped) << to);
                }
            }
        }
        metric = next;
        decisions.push(chosen);
    }
    let mut state = 0usize;
    let mut out = vec![0u8; steps];
    for (bit, chosen) in out.iter_mut().zip(&decisions).rev() {
        *bit = (state & 1) as u8;
        let dropped = usize::from((chosen >> state) & 1);
        state = (state >> 1) | (dropped << 3);
    }
    out
}

/// The 16 check bits of the (K1 + 16, K1) code (clause 8.2.3.2) in transmission order:
/// CRC-CCITT (x^16 + x^12 + x^5 + 1), register preset to ones, result complemented.
#[must_use]
pub fn crc16(bits: &[u8]) -> u16 {
    let mut register = 0xffffu16;
    for &bit in bits {
        let feedback = ((register >> 15) as u8) ^ bit;
        register <<= 1;
        if feedback & 1 == 1 {
            register ^= 0x1021;
        }
    }
    !register
}

/// Decode a signalling channel block: descramble, deinterleave, Viterbi, CRC. `None` when the
/// CRC does not match. Returns the type-1 bits.
#[must_use]
pub fn decode(channel: Channel, type5: &[f32], colour: u32) -> Option<Vec<u8>> {
    if type5.len() != channel.coded {
        return None;
    }
    let mut type4 = type5.to_vec();
    descramble(&mut type4, colour);
    let mut type2 = viterbi(&deinterleave(&type4, channel.a));
    if type2.len() != channel.info + 16 + 4 {
        return None;
    }
    let sent = type2[channel.info..channel.info + 16]
        .iter()
        .fold(0u16, |acc, &b| (acc << 1) | u16::from(b));
    if sent != crc16(&type2[..channel.info]) {
        return None;
    }
    type2.truncate(channel.info);
    Some(type2)
}

/// The channel decoder input block of one full-slot speech traffic slot, in the format
/// `tetra-rx` (osmo-tetra-sq5bpf, `tetra_lower_mac.c`) hands to the user's `cdecoder`: 690
/// native-endian `int16`, the 432 type-4 bits as +127 (zero) and -127 (one) in blocks of 114,
/// each block preceded by a marker 0x6b21 + block number.
#[must_use]
pub fn speech_block(type5: &[f32], colour: u32) -> Vec<u8> {
    let mut type4 = type5.to_vec();
    descramble(&mut type4, colour);
    let mut block = [0i16; 690];
    for (i, marker) in (0x6b21..0x6b27).enumerate() {
        block[115 * i] = marker;
    }
    for (i, value) in type4.iter().take(432).enumerate() {
        // Bits 0..114 go to words 1..115, 114..228 to 116..230, 228..342 to 231..345, the
        // last 90 to 346..436.
        let word = 1 + i + i / 114;
        block[word] = if *value > 0.0 { -127 } else { 127 };
    }
    block.iter().flat_map(|w| w.to_ne_bytes()).collect()
}
