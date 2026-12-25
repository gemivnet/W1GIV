//! A received picture as PNG: 8-bit RGB, no filter, one IDAT.

use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

fn crc32(bytes: &[u8]) -> u32 {
    let mut h = flate2::Crc::new();
    h.update(bytes);
    h.sum()
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// RGB bytes (width x height x 3) as a PNG file; only the first `lines` rows when given (a picture still coming in).
pub fn png(width: usize, height: usize, rgb: &[u8], lines: Option<usize>) -> Vec<u8> {
    let h = lines.unwrap_or(height).min(height).max(1);
    let stride = width * 3;
    let mut raw = vec![0u8; (stride + 1) * h];
    for y in 0..h {
        let src = y * stride..(y + 1) * stride;
        if src.end <= rgb.len() {
            raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)].copy_from_slice(&rgb[src]);
        }
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut z = ZlibEncoder::new(Vec::new(), Compression::new(6));
    z.write_all(&raw).expect("writing to memory");
    let idat = z.finish().expect("writing to memory");
    let mut out = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &idat);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    #[test]
    fn only_the_lines_received() {
        let rgb = vec![200u8; 4 * 3 * 3];
        let f = png(4, 3, &rgb, Some(2));
        assert_eq!(&f[1..4], b"PNG");
        assert_eq!(u32::from_be_bytes(f[16..20].try_into().unwrap()), 4);
        assert_eq!(
            u32::from_be_bytes(f[20..24].try_into().unwrap()),
            2,
            "only the lines received"
        );
        let at = f.windows(4).position(|w| w == b"IDAT").unwrap();
        let len = u32::from_be_bytes(f[at - 4..at].try_into().unwrap()) as usize;
        let mut raw = Vec::new();
        ZlibDecoder::new(&f[at + 4..at + 4 + len])
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw.len(), 2 * (1 + 4 * 3));
        // the CRC of IHDR
        assert_eq!(
            u32::from_be_bytes(f[29..33].try_into().unwrap()),
            crc32(&f[12..29])
        );
    }

    #[test]
    fn zero_lines_still_one() {
        let f = png(2, 2, &[0; 12], Some(0));
        assert_eq!(u32::from_be_bytes(f[20..24].try_into().unwrap()), 1);
    }
}
