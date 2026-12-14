//! Frame and page pictures: a `data:image/png;base64,…` URL saved as the page's own canvas, and
//! a PNG of one game frame for drivers that look at what the game shows.
//!
//! No desktop screenshot is ever taken (privacy): the page renders its own WebGL canvas once and
//! [`png_bytes`] decodes exactly that; [`encode`] writes the core's framebuffer with an encoder that
//! needs no dependency, which keeps the packaged binary as it is.
//!
//! Only the encoder is needed for frames: 8-bit RGB, one IDAT of stored (uncompressed) deflate
//! blocks. That is a valid PNG for every viewer. The frames are 240–256 px wide and at most a few
//! hundred tall, so the size is harmless.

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

/// PNG signature.
#[cfg(unix)]
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A PNG (truecolour, 8 bits per channel, no interlacing) of ARGB8888 pixels.
#[must_use]
#[cfg(unix)]
pub fn encode(pixels: &[u32], width: usize, height: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            let px = pixels.get(y * width + x).copied().unwrap_or(0xFF00_0000);
            raw.extend_from_slice(&[(px >> 16) as u8, (px >> 8) as u8, px as u8]);
        }
    }
    let mut png = SIGNATURE.to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // depth 8, colour 2 (RGB), deflate, no filter, no interlace
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib_stored(&raw));
    chunk(&mut png, b"IEND", &[]);
    png
}

/// One PNG chunk: length, type, data, CRC over type and data.
#[cfg(unix)]
fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = Crc32::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finish().to_be_bytes());
}

/// A zlib stream whose deflate blocks are stored (BTYPE 00), so no compressor is needed.
#[cfg(unix)]
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 65_535 * 5 + 16);
    out.extend_from_slice(&[0x78, 0x01]); // CMF/FLG: deflate, 32 K window, no dictionary
    let mut rest = data;
    loop {
        let take = rest.len().min(65_535);
        let last = take == rest.len();
        out.push(u8::from(last)); // BFINAL in bit 0, BTYPE 00 (stored)
        out.extend_from_slice(&(take as u16).to_le_bytes());
        out.extend_from_slice(&(!(take as u16)).to_le_bytes());
        out.extend_from_slice(&rest[..take]);
        rest = &rest[take..];
        if last {
            break;
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Adler-32 of `data`, as zlib's trailer wants it.
#[cfg(unix)]
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

/// CRC-32 (the PNG/zlib polynomial), a nibble table at a time.
#[cfg(unix)]
struct Crc32(u32);

#[cfg(unix)]
impl Crc32 {
    fn new() -> Crc32 {
        Crc32(0xFFFF_FFFF)
    }

    fn update(&mut self, data: &[u8]) {
        for &byte in data {
            self.0 ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (self.0 & 1).wrapping_neg();
                self.0 = (self.0 >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }

    fn finish(self) -> u32 {
        self.0 ^ 0xFFFF_FFFF
    }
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

    /// The chunks of a PNG, in order, with their CRCs checked.
    #[cfg(unix)]
    fn chunks(png: &[u8]) -> Vec<(String, Vec<u8>)> {
        assert_eq!(png[..8], SIGNATURE, "signature");
        let mut out = Vec::new();
        let mut at = 8;
        while at < png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().expect("length")) as usize;
            let kind = &png[at + 4..at + 8];
            let data = &png[at + 8..at + 8 + len];
            let crc = u32::from_be_bytes(
                png[at + 8 + len..at + 12 + len]
                    .try_into()
                    .expect("crc"),
            );
            let mut check = Crc32::new();
            check.update(kind);
            check.update(data);
            assert_eq!(crc, check.finish(), "{} crate is right", String::from_utf8_lossy(kind));
            out.push((String::from_utf8_lossy(kind).to_string(), data.to_vec()));
            at += 12 + len;
        }
        out
    }

    #[cfg(unix)]
    #[test]
    fn a_two_by_one_image_has_the_header_a_viewer_reads() {
        let png = encode(&[0xFF11_2233, 0xFFFF_0000], 2, 1);
        let chunks = chunks(&png);
        let names: Vec<&str> = chunks.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(names, vec!["IHDR", "IDAT", "IEND"]);
        let ihdr = &chunks[0].1;
        assert_eq!(
            ihdr,
            &[0, 0, 0, 2, 0, 0, 0, 1, 8, 2, 0, 0, 0],
            "2x1, 8-bit, RGB, deflate, no filter, no interlace"
        );
        // Stored deflate: two bytes of zlib header, one block header, 6 raw RGB bytes, adler.
        let idat = &chunks[1].1;
        assert_eq!(&idat[..2], &[0x78, 0x01]);
        assert_eq!(&idat[2..7], &[0x01, 0x07, 0x00, 0xF8, 0xFF]);
        assert_eq!(&idat[7..14], &[0x00, 0x11, 0x22, 0x33, 0xFF, 0x00, 0x00]);
        assert_eq!(idat.len(), 7 + 7 + 4, "raw and its trailer");
    }

    #[cfg(unix)]
    #[test]
    fn a_tall_row_set_of_a_frame_packs_every_pixel() {
        let (w, h) = (4, 3);
        let pixels: Vec<u32> = (0..(w * h))
            .map(|n| 0xFF00_0000 | (n as u32) << 8)
            .collect();
        let png = encode(&pixels, w, h);
        let chunks = chunks(&png);
        let raw = &chunks[1].1[7..7 + h * (1 + w * 3)];
        assert_eq!(raw.len(), 39, "every row: one filter byte and its pixels");
        assert_eq!(raw[0], 0, "filter none");
        assert_eq!(&raw[1..4], &[0, 0, 0], "first pixel");
        assert_eq!(&raw[4..7], &[0, 1, 0], "second pixel's green");
    }
}
