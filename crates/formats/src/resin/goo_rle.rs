//! GOO v3 layer images: `0x55`, chunks, checksum.

use anyhow::{bail, Result};
use slicecraft_domain::resin::{RowSplitter, RunSink};

/// Encodes runs as they come; gaps are black.
pub struct GooEncoder {
    out: Vec<u8>,
    width: u64,
    /// Next pixel not yet encoded.
    cursor: u64,
    /// The run being grown: value and length.
    pending: (u8, u64),
    /// Colour of the last chunk, for diff chunks.
    prev: u8,
}

impl GooEncoder {
    pub fn new(width: u32) -> Self {
        Self {
            out: vec![0x55],
            width: u64::from(width),
            cursor: 0,
            pending: (0, 0),
            prev: 0,
        }
    }

    fn push(&mut self, value: u8, len: u64) {
        if len == 0 {
            return;
        }
        if self.pending.0 == value {
            self.pending.1 += len;
        } else {
            self.flush();
            self.pending = (value, len);
        }
    }

    fn flush(&mut self) {
        let (value, mut len) = self.pending;
        while len > 0 {
            let n = len.min(0x0FFF_FFFF);
            self.chunk(value, n as u32);
            len -= n;
        }
        self.pending.1 = 0;
    }

    fn chunk(&mut self, value: u8, len: u32) {
        let diff = i16::from(value) - i16::from(self.prev);
        if (1..=254).contains(&value) && diff.abs() <= 15 && len <= 255 {
            let mut b0 = 0b1000_0000 | diff.unsigned_abs() as u8;
            if diff < 0 {
                b0 |= 0b0010_0000;
            }
            if len > 1 {
                b0 |= 0b0001_0000;
                self.out.push(b0);
                self.out.push(len as u8);
            } else {
                self.out.push(b0);
            }
        } else {
            let kind: u8 = match value {
                0 => 0b00,
                255 => 0b11,
                _ => 0b01,
            };
            let low = (len & 0xF) as u8;
            let (extra, bytes): (u8, Vec<u8>) = if len <= 0xF {
                (0, vec![])
            } else if len <= 0xFFF {
                (1, vec![(len >> 4) as u8])
            } else if len <= 0xF_FFFF {
                (2, vec![(len >> 12) as u8, (len >> 4) as u8])
            } else {
                (
                    3,
                    vec![(len >> 20) as u8, (len >> 12) as u8, (len >> 4) as u8],
                )
            };
            self.out.push(kind << 6 | extra << 4 | low);
            if kind == 0b01 {
                self.out.push(value);
            }
            self.out.extend_from_slice(&bytes);
        }
        self.prev = value;
    }

    /// Pad with black to `total` pixels and add the checksum.
    pub fn finish(mut self, total: u64) -> Vec<u8> {
        let rest = total.saturating_sub(self.cursor);
        self.push(0, rest);
        self.flush();
        let sum = self.out[1..].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        self.out.push(!sum);
        self.out
    }
}

impl RunSink for GooEncoder {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        let at = u64::from(y) * self.width + u64::from(x);
        if at > self.cursor {
            self.push(0, at - self.cursor);
        }
        self.push(value, u64::from(len));
        self.cursor = at + u64::from(len);
    }
}

/// Decode one layer into `sink`, row by row.
pub fn decode(data: &[u8], width: u32, height: u32, sink: &mut dyn RunSink) -> Result<()> {
    if data.len() <= 3 {
        return Ok(());
    }
    if data[0] != 0x55 {
        bail!("the layer does not start with 0x55");
    }
    let body = &data[1..data.len() - 1];
    let sum = body.iter().fold(0u8, |s, b| s.wrapping_add(*b));
    if !sum != data[data.len() - 1] {
        bail!("the layer checksum does not match");
    }
    let total = u64::from(width) * u64::from(height);
    let mut out = RowSplitter { sink, width };
    let mut at = 0u64;
    let mut prev = 0u8;
    let mut i = 0;
    let byte = |i: usize| -> Result<u8> {
        body.get(i)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("the layer ends inside a chunk"))
    };
    while i < body.len() {
        let b0 = body[i];
        i += 1;
        let (value, len) = if b0 >> 6 == 0b10 {
            let d = b0 & 0xF;
            let value = if b0 & 0x20 != 0 {
                prev.wrapping_sub(d)
            } else {
                prev.wrapping_add(d)
            };
            let len = if b0 & 0x10 != 0 {
                i += 1;
                u64::from(byte(i - 1)?)
            } else {
                1
            };
            (value, len)
        } else {
            let value = match b0 >> 6 {
                0b00 => 0,
                0b11 => 255,
                _ => {
                    i += 1;
                    byte(i - 1)?
                }
            };
            let mut len = u64::from(b0 & 0xF);
            let extra = usize::from((b0 >> 4) & 0b11);
            let mut high = 0u64;
            for _ in 0..extra {
                high = high << 8 | u64::from(byte(i)?);
                i += 1;
            }
            len |= high << 4;
            (value, len)
        };
        let len = len.min(total.saturating_sub(at));
        out.linear(at, len, value);
        at += len;
        prev = value;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slicecraft_domain::resin::Runs;

    fn round_trip(runs: &[(u32, u32, u32, u8)], w: u32, h: u32) -> Runs {
        let mut enc = GooEncoder::new(w);
        for &(y, x, len, v) in runs {
            enc.run(y, x, len, v);
        }
        let data = enc.finish(u64::from(w) * u64::from(h));
        let mut back = Runs::default();
        decode(&data, w, h, &mut back).unwrap();
        back
    }

    #[test]
    fn runs_survive_every_chunk_kind() {
        let runs = vec![
            (0, 3, 5, 255),
            (0, 8, 1, 200),
            (0, 9, 3, 190),  // diff -10, 3 pixels
            (0, 12, 1, 195), // diff +5, 1 pixel
            (1, 0, 4000, 255),
            (2, 0, 20, 7),
            (5, 100, 70_000, 128), // crosses rows
        ];
        let back = round_trip(&runs, 5000, 40);
        let expected: Vec<_> = vec![
            (0, 3, 5, 255),
            (0, 8, 1, 200),
            (0, 9, 3, 190),
            (0, 12, 1, 195),
            (1, 0, 4000, 255),
            (2, 0, 20, 7),
            (5, 100, 4900, 128),
            (6, 0, 5000, 128),
            (7, 0, 5000, 128),
        ];
        assert_eq!(&back.0[..expected.len()], &expected[..]);
        let total: u32 = back.0.iter().filter(|r| r.3 == 128).map(|r| r.2).sum();
        assert_eq!(total, 70_000);
    }

    #[test]
    fn an_empty_layer_is_short_and_dark() {
        let data = GooEncoder::new(15120).finish(15120 * 6230);
        assert!(data.len() < 8, "{data:?}");
        let mut back = Runs::default();
        decode(&data, 15120, 6230, &mut back).unwrap();
        assert!(back.0.is_empty());
    }

    #[test]
    fn a_bad_checksum_is_refused() {
        let mut data = GooEncoder::new(10).finish(100);
        let n = data.len();
        data[n - 1] ^= 1;
        assert!(decode(&data, 10, 10, &mut Runs::default()).is_err());
    }
}
