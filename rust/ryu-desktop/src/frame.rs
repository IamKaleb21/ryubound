//! The frame wire format shared by both transports: a fixed 24-byte header and the core's pixels.
//!
//! The core's framebuffer is XRGB8888 (little-endian bytes B, G, R, X); rows may carry padding, so
//! [`pack`] copies only the `width * 4` bytes that matter. The page uploads those bytes as RGBA and
//! swaps R and B in the shader, which costs the backend nothing per frame.

/// Bytes before the pixels: index (u64), timestamp (u64), width (u16), height (u16), format (u32).
pub const HEADER_LEN: usize = 24;

/// `format` of a core XRGB8888 framebuffer, packed as B, G, R, X per pixel.
pub const FORMAT_XRGB8888: u32 = 1;

/// The header of one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Frames produced since the core loaded, starting at 1.
    pub index: u64,
    /// Wall-clock time the frame was published, in nanoseconds since the Unix epoch (frame age).
    pub unix_ns: u64,
    pub width: u16,
    pub height: u16,
    pub format: u32,
}

impl Header {
    /// This header as its wire bytes.
    #[must_use]
    pub fn encode(self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..8].copy_from_slice(&self.index.to_le_bytes());
        out[8..16].copy_from_slice(&self.unix_ns.to_le_bytes());
        out[16..18].copy_from_slice(&self.width.to_le_bytes());
        out[18..20].copy_from_slice(&self.height.to_le_bytes());
        out[20..24].copy_from_slice(&self.format.to_le_bytes());
        out
    }

    /// The header at the start of `bytes`, or `None` when they are shorter than one.
    ///
    /// Only the page reads frames back in a real run (in JavaScript); the tests use this decoder to
    /// prove that what the transports send is what a reader of the format expects.
    #[cfg(test)]
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Header> {
        let head = bytes.get(..HEADER_LEN)?;
        Some(Header {
            index: u64::from_le_bytes(head[0..8].try_into().ok()?),
            unix_ns: u64::from_le_bytes(head[8..16].try_into().ok()?),
            width: u16::from_le_bytes(head[16..18].try_into().ok()?),
            height: u16::from_le_bytes(head[18..20].try_into().ok()?),
            format: u32::from_le_bytes(head[20..24].try_into().ok()?),
        })
    }
}

/// One produced frame, ready to be encoded for either transport.
#[derive(Debug, Clone)]
pub struct Frame {
    pub header: Header,
    /// `width * height * 4` bytes, no row padding.
    pub pixels: Vec<u8>,
}

impl Frame {
    /// Header then pixels, as both transports carry them.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.pixels.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(&self.pixels);
        out
    }
}

/// Copy the visible `width * 4` bytes of every one of the `height` rows of a pitched core
/// framebuffer into `out`, which is cleared first.
pub fn pack(src: &[u8], pitch: usize, width: usize, height: usize, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(width * height * 4);
    for y in 0..height {
        let start = y * pitch;
        match src.get(start..start + width * 4) {
            Some(row) => out.extend_from_slice(row),
            None => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            index: 0x0102_0304_0506_0708,
            unix_ns: 0x1112_1314_1516_1718,
            width: 256,
            height: 384,
            format: FORMAT_XRGB8888,
        }
    }

    #[test]
    fn header_round_trips_through_its_wire_bytes() {
        let bytes = header().encode();
        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(Header::decode(&bytes), Some(header()));
    }

    #[test]
    fn header_bytes_are_little_endian_and_field_ordered() {
        let h = Header {
            index: 1,
            unix_ns: 2,
            width: 3,
            height: 4,
            format: 5,
        };
        assert_eq!(
            h.encode(),
            [
                1, 0, 0, 0, 0, 0, 0, 0, // index
                2, 0, 0, 0, 0, 0, 0, 0, // unix_ns
                3, 0, // width
                4, 0, // height
                5, 0, 0, 0, // format
            ]
        );
    }

    #[test]
    fn decode_rejects_a_short_header() {
        assert_eq!(Header::decode(&[]), None);
        assert_eq!(Header::decode(&[0u8; HEADER_LEN - 1]), None);
        assert_eq!(Header::decode(&header().encode()), Some(header()));
    }

    #[test]
    fn pack_strips_row_padding_and_keeps_the_pixels() {
        // Two 2-pixel rows, each padded from 8 to 12 bytes.
        let src = [
            1, 1, 1, 1, 2, 2, 2, 2, 0xAA, 0xAA, 0xAA, 0xAA, // row 0
            3, 3, 3, 3, 4, 4, 4, 4, 0xAA, 0xAA, 0xAA, 0xAA, // row 1
        ];
        let mut out = vec![0xFF; 4]; // existing bytes must go
        pack(&src, 12, 2, 2, &mut out);
        assert_eq!(out, vec![1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4]);
    }

    #[test]
    fn pack_stops_at_a_truncated_row() {
        let src = [7u8; 8]; // one whole row of two pixels, no second row
        let mut out = Vec::new();
        pack(&src, 8, 2, 2, &mut out);
        assert_eq!(out, vec![7; 8], "the second row is missing and dropped");
    }

    #[test]
    fn encode_puts_the_header_before_the_pixels() {
        let frame = Frame {
            header: Header {
                index: 9,
                unix_ns: 10,
                width: 2,
                height: 1,
                format: FORMAT_XRGB8888,
            },
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let wire = frame.encode();
        assert_eq!(wire.len(), HEADER_LEN + 8);
        assert_eq!(Header::decode(&wire), Some(frame.header));
        assert_eq!(&wire[HEADER_LEN..], &frame.pixels);
    }
}
