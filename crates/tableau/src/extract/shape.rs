//! What a custom shape's image draws, decided from its pixels.
//!
//! A workbook keeps each custom shape as base64 PNG text in `external/shapes/shape`. Only a
//! derived fact is kept, never the bytes: extracts are compared byte for byte.

/// `Some(true)` when the image decodes and no pixel has an alpha above zero, `Some(false)`
/// when some pixel is visible, `None` when there are no bytes or they are not a PNG that
/// decodes to its end: a file that stops before `IEND`, or holds a bad chunk after the image
/// data, is unknown even where its pixels were read.
pub(crate) fn shape_blank(text: &str) -> Option<bool> {
    let bytes = base64(text)?;
    if bytes.is_empty() {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    reader.finish().ok()?;
    let pixels = &buffer[..info.buffer_size()];
    let sample = match info.bit_depth {
        png::BitDepth::Sixteen => 2,
        _ => 1,
    };
    let channels = match info.color_type {
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgba => 4,
        // With no alpha channel after expansion every pixel is opaque.
        _ => return Some(false),
    };
    let stride = channels * sample;
    let alpha = (channels - 1) * sample;
    Some(
        pixels
            .chunks_exact(stride)
            .all(|pixel| pixel[alpha..].iter().all(|&byte| byte == 0)),
    )
}

/// Standard base64 with whitespace ignored; `None` on any other character or a bad length.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits, mut padding) = (0u32, 0u32, 0usize);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    (padding <= 2).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::{base64, shape_blank};

    fn encode(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> String {
        text(&png(width, height, color, pixels))
    }

    fn png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(pixels).unwrap();
        }
        bytes
    }

    fn text(bytes: &[u8]) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut text = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
            for i in 0..4 {
                if i <= chunk.len() {
                    text.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    text.push('=');
                }
            }
            // Tableau wraps its base64 text in whitespace.
            text.push_str("\n  ");
        }
        text
    }

    #[test]
    fn a_fully_transparent_image_is_blank() {
        let text = encode(2, 2, png::ColorType::Rgba, &[9, 9, 9, 0].repeat(4));
        assert_eq!(shape_blank(&text), Some(true));
    }

    #[test]
    fn one_visible_pixel_is_not_blank() {
        for alpha in [3, 7, 11, 15] {
            let mut pixels = [0, 0, 0, 0].repeat(4);
            pixels[alpha] = 1;
            let text = encode(2, 2, png::ColorType::Rgba, &pixels);
            assert_eq!(shape_blank(&text), Some(false), "alpha at byte {alpha}");
        }
        let text = encode(1, 1, png::ColorType::Rgb, &[0, 0, 0]);
        assert_eq!(shape_blank(&text), Some(false));
    }

    #[test]
    fn a_sixteen_bit_alpha_counts_both_bytes() {
        for (high, low) in [(0, 1), (1, 0)] {
            let mut bytes = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Sixteen);
                let mut writer = encoder.write_header().unwrap();
                writer
                    .write_image_data(&[0, 0, 0, 0, 0, 0, high, low])
                    .unwrap();
            }
            assert_eq!(shape_blank(&text(&bytes)), Some(false));
        }
    }

    #[test]
    fn what_does_not_decode_is_unknown() {
        assert_eq!(shape_blank(""), None);
        assert_eq!(shape_blank("  \n "), None);
        assert_eq!(shape_blank("bm90IGEgcG5n"), None);
        assert_eq!(shape_blank("not base64!"), None);
    }

    #[test]
    fn an_image_that_does_not_decode_to_its_end_is_unknown() {
        let whole = png(2, 2, png::ColorType::Rgba, &[0, 0, 0, 0].repeat(4));
        assert_eq!(shape_blank(&text(&whole)), Some(true));
        // `IEND` is the last 12 bytes: a file cut there has every pixel but no end.
        assert_eq!(shape_blank(&text(&whole[..whole.len() - 12])), None);
        // Bytes that are no chunk after the image data, as in a truncated upload.
        let mut garbage = whole[..whole.len() - 12].to_vec();
        garbage.extend_from_slice(&[0x5a; 40]);
        assert_eq!(shape_blank(&text(&garbage)), None);
    }

    #[test]
    fn base64_ignores_whitespace_and_padding() {
        assert_eq!(base64("aGk=\n").unwrap(), b"hi");
        assert_eq!(base64("aG k").unwrap(), b"hi");
        assert!(base64("aG=k").is_none());
    }
}
