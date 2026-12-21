//! Preview pictures: GOO's raw big-endian RGB565, and the RGB15 runs
//! CHITUBOX projects keep their thumbnail in.

use anyhow::Result;
use slicecraft_domain::resin::Preview;

use crate::bytes::In;

pub fn rgb565_be(p: &Preview) -> Vec<u8> {
    let mut out = Vec::with_capacity((p.width * p.height * 2) as usize);
    for px in p.rgb.chunks_exact(3) {
        let v =
            (u16::from(px[0] & 0xF8) << 8) | (u16::from(px[1] & 0xFC) << 3) | u16::from(px[2] >> 3);
        out.extend_from_slice(&v.to_be_bytes());
    }
    out
}

pub fn from_rgb565_be(data: &[u8], width: u32, height: u32) -> Preview {
    let mut p = Preview::blank(width, height);
    for (i, px) in data
        .chunks_exact(2)
        .take((width * height) as usize)
        .enumerate()
    {
        let v = u16::from_be_bytes([px[0], px[1]]);
        p.rgb[i * 3] = ((v & 0xF800) >> 8) as u8;
        p.rgb[i * 3 + 1] = ((v & 0x07E0) >> 3) as u8;
        p.rgb[i * 3 + 2] = ((v & 0x1F) << 3) as u8;
    }
    p
}

fn rgb15(px: &[u8]) -> u16 {
    (u16::from(px[2]) >> 3) | ((u16::from(px[1]) >> 2) << 5) | ((u16::from(px[0]) >> 3) << 11)
}

/// CHITUBOX's RGB15 run-length picture, little-endian words.
pub fn rgb15_rle(p: &Preview) -> Vec<u8> {
    let mut out = Vec::new();
    let emit = |color: u16, count: u32, out: &mut Vec<u8>| {
        let c = color & !0x20;
        match count {
            0 => {}
            1 => out.extend_from_slice(&c.to_le_bytes()),
            2 => {
                out.extend_from_slice(&c.to_le_bytes());
                out.extend_from_slice(&c.to_le_bytes());
            }
            _ => {
                out.extend_from_slice(&(c | 0x20).to_le_bytes());
                out.extend_from_slice(&(((count - 1) as u16) | 0x3000).to_le_bytes());
            }
        }
    };
    let mut current: Option<(u16, u32)> = None;
    for px in p.rgb.chunks_exact(3) {
        let c = rgb15(px) & !0x20;
        current = match current {
            Some((col, n)) if col == c && n < 0xFFF => Some((col, n + 1)),
            Some((col, n)) => {
                emit(col, n, &mut out);
                Some((c, 1))
            }
            None => Some((c, 1)),
        };
    }
    if let Some((col, n)) = current {
        emit(col, n, &mut out);
    }
    out
}

pub fn from_rgb15_rle(data: &[u8], width: u32, height: u32) -> Result<Preview> {
    let mut p = Preview::blank(width, height);
    let total = (width * height) as usize;
    let mut r = In::new(data, crate::bytes::Order::Little);
    let mut at = 0;
    while at < total && r.at + 2 <= data.len() {
        let c = r.u16()?;
        let count = if c & 0x20 != 0 {
            1 + (r.u16()? & 0x0FFF) as usize
        } else {
            1
        };
        let rgb = [
            (((c >> 11) & 0x1F) << 3) as u8,
            (((c >> 6) & 0x1F) << 3) as u8,
            ((c & 0x1F) << 3) as u8,
        ];
        for _ in 0..count.min(total - at) {
            p.rgb[at * 3..at * 3 + 3].copy_from_slice(&rgb);
            at += 1;
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Preview {
        let mut p = Preview::blank(30, 20);
        for y in 0..20 {
            for x in 0..30 {
                let i = ((y * 30 + x) * 3) as usize;
                p.rgb[i..i + 3].copy_from_slice(&if x < 12 { [248, 0, 0] } else { [0, 248, 248] });
            }
        }
        p
    }

    #[test]
    fn both_encodings_round_trip_at_their_depth() {
        let p = sample();
        let a = from_rgb565_be(&rgb565_be(&p), 30, 20);
        assert_eq!(a, p);
        let b = from_rgb15_rle(&rgb15_rle(&p), 30, 20).unwrap();
        assert_eq!(b, p);
        assert!(rgb15_rle(&p).len() < 30 * 20 * 2 / 4);
    }
}
