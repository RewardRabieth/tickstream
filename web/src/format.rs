#![allow(dead_code)] // some helpers are only used by the desktop app's copy
//! Turning numbers into text for the screen.

/// 47586.59 → "47,586.59", 1441.5 → "1,441.50", 2.31 → "2.3100", 0.00000412 → "0.000004120"
pub fn price(p: f64) -> String {
    let decimals = if p >= 1000.0 {
        2
    } else if p >= 10.0 {
        3
    } else if p >= 0.1 || p <= 0.0 {
        4
    } else {
        // Tiny prices (PEPE): keep about 4 significant digits
        (3 - p.log10().floor() as i32).clamp(4, 10) as usize
    };
    let text = format!("{p:.decimals$}");
    let (int_part, frac_part) = text.split_once('.').unwrap_or((&text, ""));
    let with_commas = thousands(int_part);
    if frac_part.is_empty() {
        with_commas
    } else {
        format!("{with_commas}.{frac_part}")
    }
}

/// "47586" → "47,586"
fn thousands(digits: &str) -> String {
    let (sign, digits) = match digits.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", digits),
    };
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{sign}{out}")
}

/// 0.1234 → "+0.12%"
pub fn percent(p: f64) -> String {
    format!("{p:+.2}%")
}

/// Difference between two prices: "+3.69" / "-0.95"
pub fn diff(d: f64) -> String {
    format!("{d:+.2}")
}

pub fn volume(v: f64) -> String {
    if v >= 1000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if v >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    }
}

/// How long ago, in words: "live", "12s ago", "3m ago"
pub fn age(secs: f64) -> String {
    if secs < 3.0 {
        "live".to_string()
    } else if secs < 60.0 {
        format!("{secs:.0}s ago")
    } else {
        format!("{:.0}m ago", secs / 60.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_prices() {
        assert_eq!(price(47586.594), "47,586.59");
        assert_eq!(price(1441.5), "1,441.50");
        assert_eq!(price(59.53), "59.530");
        assert_eq!(price(2.31), "2.3100");
        assert_eq!(price(1234567.0), "1,234,567.00");
        assert_eq!(price(0.0541), "0.05410");
        assert_eq!(price(0.00000412), "0.000004120");
    }

    #[test]
    fn formats_percent_and_age() {
        assert_eq!(percent(0.1234), "+0.12%");
        assert_eq!(percent(-1.5), "-1.50%");
        assert_eq!(age(1.0), "live");
        assert_eq!(age(12.4), "12s ago");
    }
}
