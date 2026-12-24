//! Reply format of `ctl.iqring.read` (the IQ ring dump, `docs/recordings.md`).
//!
//! The API pulls a dump one chunk at a time with request / reply, so at most one chunk is in
//! flight however slow its disk is. A data reply is [`MAGIC`], the offset of the chunk within the
//! dump (u64, little endian) and the `cu8` bytes; a refusal is the usual JSON error object.

/// First bytes of a data reply (a JSON error starts with `{`).
pub const MAGIC: [u8; 4] = *b"IQRB";
/// Largest data part of one reply (NATS allows 1 MiB per message by default).
pub const CHUNK: usize = 256 * 1024;
/// Bytes before the data.
pub const HEADER: usize = MAGIC.len() + 8;

/// Frame `data` that starts `offset` bytes into the dump.
#[must_use]
pub fn encode_chunk(offset: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + data.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// The offset and data of a reply, or `None` when it is not a data reply.
#[must_use]
pub fn decode_chunk(reply: &[u8]) -> Option<(u64, &[u8])> {
    let rest = reply.strip_prefix(&MAGIC)?;
    let (offset, data) = rest.split_first_chunk::<8>()?;
    Some((u64::from_le_bytes(*offset), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chunk_round_trips_and_an_error_is_not_a_chunk() {
        let frame = encode_chunk(1 << 33, &[1, 2, 3, 4]);
        assert_eq!(decode_chunk(&frame), Some((1 << 33, &[1u8, 2, 3, 4][..])));
        assert_eq!(decode_chunk(br#"{"ok":false}"#), None);
        assert_eq!(decode_chunk(b"IQRB"), None);
    }
}
