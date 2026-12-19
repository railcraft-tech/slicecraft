//! Lengths, times, and speeds as people type them.

/// Millimetres from `0.05`, `0.05mm`, `50um`, `50µm`, or `2cm`.
pub fn parse_mm(text: &str) -> Result<f64, String> {
    let t = text.trim();
    let (number, factor) = if let Some(n) = t.strip_suffix("mm") {
        (n, 1.0)
    } else if let Some(n) = t.strip_suffix("um").or_else(|| t.strip_suffix("µm")) {
        (n, 0.001)
    } else if let Some(n) = t.strip_suffix("cm") {
        (n, 10.0)
    } else {
        (t, 1.0)
    };
    number
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v * factor)
        .ok_or_else(|| format!("'{text}' is not a length, for example 0.05mm or 50um"))
}

/// Three numbers `X,Y,Z` (commas or `x` between them).
pub fn parse_vec3(text: &str) -> Result<[f64; 3], String> {
    let parts: Vec<&str> = text
        .split([',', 'x', ' '])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 3 {
        return Err(format!("'{text}' is not three numbers X,Y,Z"));
    }
    let mut out = [0.0; 3];
    for (slot, part) in out.iter_mut().zip(parts) {
        *slot = parse_mm(part)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_take_units() {
        assert_eq!(parse_mm("0.05").unwrap(), 0.05);
        assert_eq!(parse_mm("50um").unwrap(), 0.05);
        assert_eq!(parse_mm("2cm").unwrap(), 20.0);
        assert!(parse_mm("abc").is_err());
        assert_eq!(parse_vec3("1,2,3").unwrap(), [1.0, 2.0, 3.0]);
        assert_eq!(parse_vec3("10x20x5mm").unwrap(), [10.0, 20.0, 5.0]);
    }
}
