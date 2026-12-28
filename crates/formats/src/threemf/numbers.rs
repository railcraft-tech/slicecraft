//! Numbers as mesh XML text, fast: written without `fmt`, and read without
//! the general attribute machinery.

use std::io::Write;

/// `v` as Rust's `{}` prints an `f32`: the shortest digits that read back
/// as `v`, never an exponent, and `1` rather than `1.0`.
pub(super) fn push_f32(out: &mut Vec<u8>, v: f32) {
    if !v.is_finite() {
        let _ = write!(out, "{v}");
        return;
    }
    let mut buf = ryu::Buffer::new();
    let s = buf.format_finite(v).as_bytes();
    // ryu writes `1.0`, `0.25`, `1e-7`, `-1.5e20`.
    let (negative, s) = match s.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (mantissa, exp) = match s.iter().position(|&b| b == b'e') {
        Some(e) => (&s[..e], parse_exp(&s[e + 1..])),
        None => (s, 0),
    };
    // The significant digits, and the decimal point after `point` of them.
    let mut digits = [0u8; 24];
    let mut len = 0;
    let mut point = exp;
    let mut seen_point = false;
    for &b in mantissa {
        if b == b'.' {
            seen_point = true;
            continue;
        }
        if !seen_point {
            point += 1;
        }
        if len == 0 && b == b'0' {
            point -= 1;
            continue;
        }
        digits[len] = b;
        len += 1;
    }
    while len > 0 && digits[len - 1] == b'0' {
        len -= 1;
    }
    if negative {
        out.push(b'-');
    }
    if len == 0 {
        out.push(b'0');
        return;
    }
    if halfway_above(v, &digits[..len], point) {
        // On a tie between two shortest forms Rust takes the one further
        // from zero, ryu the even one.
        let mut i = len;
        loop {
            if i == 0 {
                digits.copy_within(0..len, 1);
                digits[0] = b'1';
                len += 1;
                point += 1;
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
        while len > 0 && digits[len - 1] == b'0' {
            len -= 1;
        }
    }
    let digits = &digits[..len];
    if point <= 0 {
        out.extend_from_slice(b"0.");
        out.extend(std::iter::repeat_n(b'0', (-point) as usize));
        out.extend_from_slice(digits);
    } else if point as usize >= digits.len() {
        out.extend_from_slice(digits);
        out.extend(std::iter::repeat_n(b'0', point as usize - digits.len()));
    } else {
        let (int, frac) = digits.split_at(point as usize);
        out.extend_from_slice(int);
        out.push(b'.');
        out.extend_from_slice(frac);
    }
}

fn parse_exp(s: &[u8]) -> i32 {
    let (negative, s) = match s.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let n = s.iter().fold(0i32, |n, &d| n * 10 + i32::from(d - b'0'));
    if negative {
        -n
    } else {
        n
    }
}

/// Whether `|v|` lies exactly halfway between `digits` (with the decimal
/// point after `point` of them) and the next number as long, above them.
fn halfway_above(v: f32, digits: &[u8], point: i32) -> bool {
    let bits = v.to_bits() & 0x7fff_ffff;
    let (exp_bits, frac) = ((bits >> 23) as i32, bits & 0x7f_ffff);
    let (mut m, mut e) = if exp_bits == 0 {
        (u64::from(frac), -149)
    } else {
        (u64::from(frac | 0x80_0000), exp_bits - 150)
    };
    if m == 0 {
        return false;
    }
    let tz = m.trailing_zeros();
    m >>= tz;
    e += tz as i32;
    // |v| = m 2^e with m odd, and the digits are an integer times 10^-j.
    // Halfway means 2 |v| 10^j is an odd integer, m 5^j 2^(e+j+1): so
    // e + j + 1 = 0, and for j < 0 the 5s must divide m.
    let j = digits.len() as i32 - point;
    if e + j + 1 != 0 {
        return false;
    }
    let twice = if j >= 0 {
        match 5u64.checked_pow(j as u32).and_then(|p| m.checked_mul(p)) {
            Some(t) => t,
            None => return false,
        }
    } else {
        match 5u64.checked_pow((-j) as u32) {
            Some(p) if m % p == 0 => m / p,
            _ => return false,
        }
    };
    let shown = digits.iter().try_fold(0u64, |n, &d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    });
    shown.is_some_and(|shown| twice > 2 * shown)
}

pub(super) fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(itoa::Buffer::new().format(v).as_bytes());
}

/// A `u32` attribute value: plain digits fast, anything else as `str::parse`
/// takes it after trimming.
pub(super) fn parse_u32(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if !b.is_empty() && b.len() <= 9 && b.iter().all(u8::is_ascii_digit) {
        return Some(b.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0')));
    }
    s.trim().parse().ok()
}

/// An `f32` attribute value, as `str::parse` takes it after trimming.
pub(super) fn parse_f32(s: &str) -> Option<f32> {
    s.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(v: f32) -> String {
        let mut out = Vec::new();
        push_f32(&mut out, v);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn floats_print_as_display_does() {
        let edges = [
            0.0f32,
            -0.0,
            1.0,
            -1.0,
            0.1,
            0.5,
            1e-5,
            1.5e-7,
            123_456.79,
            1e7,
            1.234_567_8e8,
            1e20,
            -3.4e38,
            f32::MAX,
            f32::MIN,
            f32::MIN_POSITIVE,
            f32::EPSILON,
            1e-45,
            -1e-45,
            16_777_216.0,
            16_777_217.0,
            0.3,
            2.5e-3,
            100.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        for v in edges {
            assert_eq!(text(v), format!("{v}"), "{v:e}");
        }
        // Random bit patterns over the whole range, and mesh-like values.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        for i in 0..400_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = if i % 2 == 0 {
                f32::from_bits(x as u32)
            } else {
                ((x >> 11) as f64 / (1u64 << 53) as f64 * 400.0 - 200.0) as f32
            };
            assert_eq!(text(v), format!("{v}"), "{:#x}", v.to_bits());
            if v.is_finite() {
                assert_eq!(parse_f32(&text(v)).unwrap().to_bits(), v.to_bits());
            }
        }
    }

    /// Every f32 there is; minutes in release:
    /// `cargo test --release -p slicecraft-formats every_f32 -- --ignored`.
    #[test]
    #[ignore]
    fn every_f32_prints_as_display_does() {
        let threads = slicecraft_application::parallel::threads() as u64;
        let span = (1u64 << 32) / threads + 1;
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    let (mut out, mut expect) = (Vec::new(), Vec::new());
                    for bits in t * span..((t + 1) * span).min(1 << 32) {
                        let v = f32::from_bits(bits as u32);
                        out.clear();
                        expect.clear();
                        push_f32(&mut out, v);
                        write!(expect, "{v}").unwrap();
                        assert_eq!(out, expect, "{bits:#x}");
                    }
                });
            }
        });
    }

    #[test]
    fn integers_parse_as_str_parse_does() {
        for s in [
            "0",
            "7",
            "123456789",
            "1234567890",
            "4294967295",
            "4294967296",
            "+5",
            " 5 ",
            "-1",
            "",
            "1e3",
            "x",
            "00012",
        ] {
            assert_eq!(parse_u32(s), s.trim().parse::<u32>().ok(), "{s:?}");
        }
        let mut out = Vec::new();
        push_u32(&mut out, 4_294_967_295);
        assert_eq!(out, b"4294967295");
    }
}
