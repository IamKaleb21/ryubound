//! The one picture the spike saves: `canvas.toDataURL('image/png')` arrives base64, and the backend
//! writes the bytes to a file in the run's scratch directory.
//!
//! No desktop screenshot is ever taken (privacy): the page renders its own WebGL canvas once and
//! this decodes exactly that.

/// The bytes of a `data:image/png;base64,…` URL, or `None` when it is not one.
#[must_use]
pub fn png_bytes(data_url: &str) -> Option<Vec<u8>> {
    let (_, payload) = data_url.split_once(",")?;
    if !data_url.starts_with("data:") {
        return None;
    }
    decode_base64(payload)
}

/// Decode standard (RFC 4648) base64 with `=` padding.
#[must_use]
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut chunk: u32 = 0;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => u32::from(byte - b'A'),
            b'a'..=b'z' => u32::from(byte - b'a') + 26,
            b'0'..=b'9' => u32::from(byte - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        chunk = (chunk << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((chunk >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_every_padding_case() {
        assert_eq!(decode_base64("AAEC").expect("bytes"), vec![0, 1, 2]);
        assert_eq!(decode_base64("QQ==").expect("one byte"), b"A".to_vec());
        assert_eq!(decode_base64("QUI=").expect("two bytes"), b"AB".to_vec());
        assert_eq!(decode_base64("").expect("empty"), Vec::<u8>::new());
    }

    #[test]
    fn decodes_the_standard_alphabet_including_plus_and_slash() {
        assert_eq!(decode_base64("+/8=").expect("bytes"), vec![0xFB, 0xFF]);
    }

    #[test]
    fn rejects_a_character_outside_the_alphabet() {
        assert_eq!(decode_base64("AB$D"), None);
        assert_eq!(
            decode_base64("AB\nCD"),
            Some(vec![0x00, 0x10, 0x83]),
            "line breaks are fine"
        );
    }

    #[test]
    fn png_bytes_takes_the_payload_after_the_comma() {
        let url = "data:image/png;base64,AAEC";
        assert_eq!(png_bytes(url), Some(vec![0, 1, 2]));
        assert_eq!(png_bytes("AAEC"), None, "not a data URL");
        assert_eq!(png_bytes("data:image/png;base64,@@@"), None);
    }
}
