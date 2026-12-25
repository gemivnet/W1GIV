//! SSTV: the mode table, the encoder (a picture as audio), the decoder (audio as pictures) and a PNG writer.
//! Audio is mono at [`RATE`] samples a second.

pub mod decode;
pub mod encode;
pub mod modes;
pub mod png;

/// Sample rate of the audio the codec reads and writes.
pub const RATE: usize = 12_000;

/// `Buffer.from(s, 'base64')`: what is not of the alphabet (either of them) is passed over, `=` ends it. Never fails.
pub fn base64_node(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_as_node_reads_it() {
        use super::base64_node as d;
        assert_eq!(d("aGVsbG8="), b"hello");
        assert_eq!(d("aGVs\nbG8"), b"hello");
        assert_eq!(d("aGVsbG8=aGVs"), b"hello");
        assert_eq!(d("a"), b"");
        assert_eq!(d("!!!"), b"");
        assert_eq!(d("-_8"), d("+/8"));
    }
}
