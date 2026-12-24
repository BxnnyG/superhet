//! Short data of DM-SDS UDATA and DM-SDS DATA (EN 300 396-3 tables 45 and 46, clause 9.7) and
//! the text protocols inside it (EN 300 392-2 clause 29.5).

use super::pdu::Bits;

/// Longest description kept in an event.
const MAX_INFO: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortData {
    /// Precoded status (16 bits).
    Status { status: u16, calling: Option<u32> },
    Data {
        /// Protocol identifier of user defined data 4.
        protocol: Option<u8>,
        text: Option<String>,
        info: String,
        calling: Option<u32>,
    },
}

/// Parse the message dependent elements and DM-SDU of DM-SDS UDATA or DM-SDS DATA. `None` when
/// the layout cannot be followed (gateway specific additional addresses).
#[must_use]
pub fn parse(body: &[u8]) -> Option<ShortData> {
    let mut r = Bits::new(body);
    r.skip(7)?; // SDS time remaining, transaction type, priority
    let fcs = r.flag()?;
    let mut calling = None;
    if r.flag()? {
        match r.take(4)? {
            1 => {
                r.skip(24)?; // MNI
                calling = Some(r.take(24)?);
            }
            _ => return None,
        }
    }
    let kind = r.take(4)?;
    let data = match kind {
        4 => {
            return Some(ShortData::Status {
                status: r.take(16)? as u16,
                calling,
            });
        }
        0..=2 => {
            let length = 16usize << kind;
            let part = r.rest().get(..length)?;
            ShortData::Data {
                protocol: None,
                text: None,
                info: format!("user defined data {}: {}", kind + 1, hex(part)),
                calling,
            }
        }
        3 => {
            let length = r.take(11)? as usize;
            let rest = r.rest();
            // A frame check sequence follows the data (clause 9.7.10).
            let available = rest.len().saturating_sub(if fcs { 32 } else { 0 });
            let part = rest.get(..length.min(available))?;
            user_data(part, length > available, calling)
        }
        _ => return None,
    };
    Some(data)
}

/// User defined data 4: a protocol identifier and the application data.
fn user_data(bits: &[u8], truncated: bool, calling: Option<u32>) -> ShortData {
    let mut r = Bits::new(bits);
    let protocol = r.take(8).map(|v| v as u8);
    let text = protocol.and_then(|p| text(p, r));
    let mut info = format!("{} bits: {}", bits.len(), hex(bits));
    if truncated {
        info = format!("incomplete, {info}");
    }
    info.truncate(MAX_INFO);
    ShortData::Data {
        protocol,
        text,
        info,
        calling,
    }
}

/// The text of the text messaging protocols: simple (identifiers 0x02 and 0x09, EN 300 392-2
/// table 29.27) and SDS-TL transfer (0x82 and 0x89, tables 29.14 and 29.28).
fn text(protocol: u8, mut r: Bits<'_>) -> Option<String> {
    match protocol {
        0x02 | 0x09 => r.skip(1)?,
        0x82 | 0x89 => {
            // Message type SDS-TRANSFER is 0.
            if r.take(4)? != 0 {
                return None;
            }
            r.skip(3)?; // delivery report request, short form report
            let stored = r.flag()?;
            r.skip(8)?; // message reference
            if stored {
                r.skip(5)?; // validity period
                match r.take(3)? {
                    0 => r.skip(8)?,
                    1 => r.skip(24)?,
                    2 => r.skip(48)?,
                    3 => {
                        let digits = r.take(8)? as usize;
                        r.skip(digits.div_ceil(2) * 8)?;
                    }
                    _ => {}
                }
            }
            let stamped = r.flag()?;
            let scheme = r.take(7)? as u8;
            if stamped {
                r.skip(24)?;
            }
            return decode_text(scheme, r.rest());
        }
        _ => return None,
    }
    let scheme = r.take(7)? as u8;
    decode_text(scheme, r.rest())
}

/// Latin-1 (scheme 1) and UCS-2 (scheme 26); other coding schemes (table 29.29) are not
/// decoded.
fn decode_text(scheme: u8, bits: &[u8]) -> Option<String> {
    let mut r = Bits::new(bits);
    let text: String = match scheme {
        1 => std::iter::from_fn(|| r.take(8))
            .map(|v| char::from(v as u8))
            .collect(),
        26 => char::decode_utf16(std::iter::from_fn(|| r.take(16)).map(|v| v as u16))
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
        _ => return None,
    };
    Some(
        text.chars()
            .filter(|c| *c == '\n' || !(c.is_control() || is_bidi_or_break(*c)))
            .collect(),
    )
}

/// Direction marks, embeddings, overrides and isolates, and the Unicode line breaks: none of
/// them may reorder or split what is shown around a received text.
fn is_bidi_or_break(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn hex(bits: &[u8]) -> String {
    bits.chunks(4)
        .map(|c| {
            let value = c.iter().fold(0u8, |a, &b| (a << 1) | b) << (4 - c.len());
            char::from_digit(u32::from(value), 16).unwrap_or('?')
        })
        .take(MAX_INFO / 2)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_and_direction_characters_are_taken_out_of_text() {
        let text = "a\u{202e}b\u{2066}c\u{200f}d\u{7}e\u{2028}f\ng";
        let bits: Vec<u8> = text
            .encode_utf16()
            .flat_map(|u| (0..16).rev().map(move |i| (u >> i) as u8 & 1))
            .collect();
        assert_eq!(decode_text(26, &bits).as_deref(), Some("abcdef\ng"));
    }
}
