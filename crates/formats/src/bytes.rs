//! Packed binary fields in either byte order. Formats here have no
//! alignment padding, so fields are written one by one, never cast.

use anyhow::{bail, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Little,
    Big,
}

/// A growing buffer of packed fields.
pub struct Out {
    pub data: Vec<u8>,
    order: Order,
}

impl Out {
    pub fn new(order: Order) -> Self {
        Self {
            data: Vec::new(),
            order,
        }
    }

    pub fn with_capacity(order: Order, n: usize) -> Self {
        Self {
            data: Vec::with_capacity(n),
            order,
        }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.data.push(v);
        self
    }

    pub fn u16(&mut self, v: u16) -> &mut Self {
        let b = match self.order {
            Order::Little => v.to_le_bytes(),
            Order::Big => v.to_be_bytes(),
        };
        self.data.extend_from_slice(&b);
        self
    }

    pub fn u32(&mut self, v: u32) -> &mut Self {
        let b = match self.order {
            Order::Little => v.to_le_bytes(),
            Order::Big => v.to_be_bytes(),
        };
        self.data.extend_from_slice(&b);
        self
    }

    pub fn u64(&mut self, v: u64) -> &mut Self {
        let b = match self.order {
            Order::Little => v.to_le_bytes(),
            Order::Big => v.to_be_bytes(),
        };
        self.data.extend_from_slice(&b);
        self
    }

    pub fn f32(&mut self, v: f64) -> &mut Self {
        self.u32((v as f32).to_bits())
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.data.extend_from_slice(b);
        self
    }

    /// `text` in a field of `n` bytes, NUL-padded and cut to fit.
    pub fn fixed(&mut self, text: &str, n: usize) -> &mut Self {
        let b = text.as_bytes();
        let take = b.len().min(n.saturating_sub(1));
        self.data.extend_from_slice(&b[..take]);
        self.data.resize(self.data.len() + n - take, 0);
        self
    }

    pub fn zeros(&mut self, n: usize) -> &mut Self {
        self.data.resize(self.data.len() + n, 0);
        self
    }
}

/// Reads packed fields from a slice.
pub struct In<'a> {
    data: &'a [u8],
    pub at: usize,
    order: Order,
}

impl<'a> In<'a> {
    pub fn new(data: &'a [u8], order: Order) -> Self {
        Self { data, at: 0, order }
    }

    pub fn at(data: &'a [u8], at: usize, order: Order) -> Self {
        Self { data, at, order }
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.at + n > self.data.len() {
            bail!(
                "the file ends at byte {}; a field needs {} bytes at {}",
                self.data.len(),
                n,
                self.at
            );
        }
        let s = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(drop)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        let b: [u8; 2] = self.take(2)?.try_into().unwrap();
        Ok(match self.order {
            Order::Little => u16::from_le_bytes(b),
            Order::Big => u16::from_be_bytes(b),
        })
    }

    pub fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(match self.order {
            Order::Little => u32::from_le_bytes(b),
            Order::Big => u32::from_be_bytes(b),
        })
    }

    pub fn u64(&mut self) -> Result<u64> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(match self.order {
            Order::Little => u64::from_le_bytes(b),
            Order::Big => u64::from_be_bytes(b),
        })
    }

    /// An `f32` widened, rounded to 6 significant digits so 0.05 reads as 0.05.
    pub fn f32(&mut self) -> Result<f64> {
        let v = f32::from_bits(self.u32()?);
        Ok(tidy(v))
    }

    /// A NUL-terminated string in a field of `n` bytes.
    pub fn fixed(&mut self, n: usize) -> Result<String> {
        let b = self.take(n)?;
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        Ok(String::from_utf8_lossy(&b[..end]).into_owned())
    }
}

/// An `f32` as the `f64` a person typed: 0.05f32 is 0.0500000007.
pub fn tidy(v: f32) -> f64 {
    let text = format!("{v}");
    text.parse().unwrap_or(f64::from(v))
}

/// `yyyy-MM-dd HH:mm:ss` in UTC, now.
pub fn timestamp() -> String {
    let [y, m, d, h, mi, sec] = now_utc();
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{sec:02}")
}

/// Now in UTC as year, month, day, hour, minute, second.
pub fn now_utc() -> [u32; 6] {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    [
        y as u32,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        (rem % 3600 / 60) as u32,
        (rem % 60) as u32,
    ]
}

/// Minutes since 1970, as CTB stores modification times.
pub fn minutes_now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 60) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_round_trip_in_both_orders() {
        for order in [Order::Little, Order::Big] {
            let mut o = Out::new(order);
            o.u8(1)
                .u16(0x0203)
                .u32(0x0405_0607)
                .f32(0.05)
                .fixed("DLP", 8);
            assert_eq!(o.len(), 1 + 2 + 4 + 4 + 8);
            let mut i = In::new(&o.data, order);
            assert_eq!(i.u8().unwrap(), 1);
            assert_eq!(i.u16().unwrap(), 0x0203);
            assert_eq!(i.u32().unwrap(), 0x0405_0607);
            assert_eq!(i.f32().unwrap(), 0.05);
            assert_eq!(i.fixed(8).unwrap(), "DLP");
            assert!(i.u8().is_err());
        }
        assert_eq!(timestamp().len(), 19);
    }
}
