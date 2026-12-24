//! LZ4 frame decompression, for the buffers of an Arrow answer ([`crate::arrow`]).
//!
//! The LZ4 frame format (magic `0x184D2204`) wraps blocks in the LZ4 block format. Linked and
//! independent blocks are both read, since every block is decoded into one output whose earlier
//! bytes a match may copy. Checksums are skipped, not verified: the answer comes over TLS, and
//! the decoded buffer's length is checked against the length Arrow records for it.

/// Why an LZ4 frame could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the LZ4 frame is not well formed: {0}")]
pub struct Lz4Error(pub &'static str);

const MAGIC: u32 = 0x184D_2204;
const MIN_MATCH: usize = 4;

/// The bytes one LZ4 frame holds, which must be `expected` bytes long.
///
/// # Errors
///
/// [`Lz4Error`] when the frame is cut short, has an unknown magic or version, refers back
/// before the start of its output, or decodes to another length than `expected`.
pub fn decompress_frame(frame: &[u8], expected: usize) -> Result<Vec<u8>, Lz4Error> {
    decompress(frame, expected, None)
}

pub(crate) fn decompress_bounded(
    frame: &[u8],
    expected: usize,
    expired: impl Fn() -> bool,
) -> Result<Vec<u8>, Lz4Error> {
    decompress(frame, expected, Some(&expired))
}

fn decompress(
    frame: &[u8],
    expected: usize,
    expired: Option<&dyn Fn() -> bool>,
) -> Result<Vec<u8>, Lz4Error> {
    let mut input = Input {
        bytes: frame,
        at: 0,
    };
    if input.u32()? != MAGIC {
        return Err(Lz4Error("not an LZ4 frame"));
    }
    let flags = input.u8()?;
    if flags >> 6 != 1 {
        return Err(Lz4Error("an unknown frame version"));
    }
    let block_checksum = flags & 0x10 != 0;
    let content_size = flags & 0x08 != 0;
    let content_checksum = flags & 0x04 != 0;
    let dictionary = flags & 0x01 != 0;
    let _block_descriptor = input.u8()?;
    if content_size {
        input.skip(8)?;
    }
    if dictionary {
        return Err(Lz4Error("a frame with a dictionary"));
    }
    let _header_checksum = input.u8()?;
    let mut out = Vec::with_capacity(expected);
    loop {
        check_time(expired)?;
        let size = input.u32()?;
        if size == 0 {
            break;
        }
        let stored = size & 0x8000_0000 != 0;
        let length = usize::try_from(size & 0x7FFF_FFFF).map_err(|_| Lz4Error("a block size"))?;
        let block = input.take(length)?;
        // Only bounded callers check room before writes; keep default error precedence.
        if stored {
            if expired.is_some() {
                check_room(&out, length, expected)?;
            }
            out.extend_from_slice(block);
        } else {
            decompress_block(block, &mut out, expected, expired)?;
        }
        if out.len() > expected {
            return Err(Lz4Error("more bytes than the buffer's length"));
        }
        if block_checksum {
            input.skip(4)?;
        }
    }
    if content_checksum {
        input.skip(4)?;
    }
    if expired.is_some() && !input.is_empty() {
        return Err(Lz4Error("extra bytes after the LZ4 frame"));
    }
    if out.len() != expected {
        return Err(Lz4Error("fewer bytes than the buffer's length"));
    }
    Ok(out)
}

/// Appends one LZ4 block's bytes to `out`; a match may copy any byte already in `out`.
fn decompress_block(
    block: &[u8],
    out: &mut Vec<u8>,
    expected: usize,
    expired: Option<&dyn Fn() -> bool>,
) -> Result<(), Lz4Error> {
    let mut input = Input {
        bytes: block,
        at: 0,
    };
    while !input.is_empty() {
        check_time(expired)?;
        let token = input.u8()?;
        let literals = input.length(usize::from(token >> 4))?;
        if expired.is_some() {
            check_room(out, literals, expected)?;
        }
        out.extend_from_slice(input.take(literals)?);
        if input.is_empty() {
            break;
        }
        let offset = usize::from(u16::from_le_bytes([input.u8()?, input.u8()?]));
        if offset == 0 || offset > out.len() {
            return Err(Lz4Error("a match before the start of the output"));
        }
        let length = input.length(usize::from(token & 0x0F))? + MIN_MATCH;
        if expired.is_some() {
            check_room(out, length, expected)?;
        }
        let start = out.len() - offset;
        // A match may overlap the bytes it writes, so it is copied one byte at a time.
        for i in 0..length {
            if expired.is_some() && i % 4096 == 0 {
                check_time(expired)?;
            }
            let byte = out[start + i];
            out.push(byte);
        }
    }
    Ok(())
}

fn check_time(expired: Option<&dyn Fn() -> bool>) -> Result<(), Lz4Error> {
    if expired.is_some_and(|check| check()) {
        Err(Lz4Error("the decoding deadline elapsed"))
    } else {
        Ok(())
    }
}

fn check_room(out: &[u8], len: usize, expected: usize) -> Result<(), Lz4Error> {
    if len > expected.saturating_sub(out.len()) {
        Err(Lz4Error("more bytes than the buffer's length"))
    } else {
        Ok(())
    }
}

struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Lz4Error> {
        let end = self
            .at
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(Lz4Error("cut short"))?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn skip(&mut self, n: usize) -> Result<(), Lz4Error> {
        self.take(n).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, Lz4Error> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, Lz4Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A literal or match length: the token's nibble, extended by bytes while they are 255.
    fn length(&mut self, nibble: usize) -> Result<usize, Lz4Error> {
        let mut length = nibble;
        if nibble == 15 {
            loop {
                let byte = self.u8()?;
                length = length
                    .checked_add(usize::from(byte))
                    .ok_or(Lz4Error("a length overflows"))?;
                if byte != 255 {
                    break;
                }
            }
        }
        Ok(length)
    }
}

#[cfg(test)]
mod bounded_tests {
    use std::cell::Cell;

    use super::*;

    fn frame(block: &[u8], stored: bool) -> Vec<u8> {
        [
            &[4, 34, 77, 24, 0x60, 0x40, 0x82][..],
            &((block.len() as u32) | (u32::from(stored) << 31)).to_le_bytes(),
            block,
            &[0; 4],
        ]
        .concat()
    }

    #[test]
    fn bounded_lz4_rejects_writes_before_the_later_block_error() {
        for (block, stored) in [
            (&[0x30, b'x', b'y'][..], false),
            (&[0x20, b'x', b'y', 3, 0], false),
            (&[0x10, b'x', 1, 0, 0, 0, 0], false),
            (b"xy", true),
        ] {
            assert_eq!(
                decompress_bounded(&frame(block, stored), 1, || false),
                Err(Lz4Error("more bytes than the buffer's length")),
                "block {block:?}, stored {stored}"
            );
        }
    }

    #[test]
    fn bounded_lz4_rejects_a_frame_tail_and_checks_time_during_a_match() {
        let mut frame = frame(b"x", true);
        assert_eq!(
            decompress_bounded(&frame, 1, || true),
            Err(Lz4Error("the decoding deadline elapsed"))
        );
        frame.push(0);
        assert_eq!(
            decompress_bounded(&frame, 1, || false),
            Err(Lz4Error("extra bytes after the LZ4 frame"))
        );

        let checks = Cell::new(0);
        let expired = || {
            checks.set(checks.get() + 1);
            checks.get() >= 2
        };
        let mut out = Vec::new();
        assert_eq!(
            decompress_block(&[0x10, b'x', 1, 0], &mut out, 5, Some(&expired)),
            Err(Lz4Error("the decoding deadline elapsed"))
        );
        assert_eq!(out, b"x");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(blocks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut f = MAGIC.to_le_bytes().to_vec();
        f.extend([0x40, 0x40, 0x00]);
        for (block, stored) in blocks {
            let size = u32::try_from(block.len()).unwrap() | if *stored { 0x8000_0000 } else { 0 };
            f.extend(size.to_le_bytes());
            f.extend(*block);
        }
        f.extend(0u32.to_le_bytes());
        f
    }

    #[test]
    fn literals_and_an_overlapping_match() {
        // "ab", then a match of offset 2 and length 2 + 4: "ab" repeated, overlapping itself.
        let block = [0x22, b'a', b'b', 0x02, 0x00];
        let out = decompress_frame(&frame(&[(&block, false)]), 8).unwrap();
        assert_eq!(out, b"abababab");
    }

    #[test]
    fn long_lengths_stored_blocks_and_a_match_across_blocks() {
        // 20 literals (15 + 5), then a stored block, then a block that copies from the first.
        let mut first = vec![0xF0, 5];
        first.extend(b"abcdefghijklmnopqrst");
        let third = [0x00, 0x10, 0x00];
        let out = decompress_frame(
            &frame(&[(&first, false), (b"XY", true), (&third, false)]),
            26,
        )
        .unwrap();
        assert_eq!(out, b"abcdefghijklmnopqrstXYghij");
    }

    #[test]
    fn malformed_frames_are_errors() {
        let block = [0x24, b'a', b'b', 0x09, 0x00];
        assert!(decompress_frame(&frame(&[(&block, false)]), 8).is_err());
        assert!(decompress_frame(b"\x04\x22\x4d", 1).is_err());
        assert!(decompress_frame(&frame(&[(b"ab", true)]), 3).is_err());
        let mut bad = frame(&[(b"ab", true)]);
        bad[0] = 0;
        assert!(decompress_frame(&bad, 2).is_err());
    }
}
