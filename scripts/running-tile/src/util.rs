use anyhow::{anyhow, Result};
use chrono::{DateTime, FixedOffset};

/// Apple writes dates like `2020-11-20 18:51:42 +0100`.
pub fn parse_apple_date(s: &str) -> Result<DateTime<FixedOffset>> {
    DateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S %z")
        .map_err(|e| anyhow!("unparseable Apple date {s:?}: {e}"))
}

/// Elevation values in metadata look like `"15828 cm"` (sometimes meters).
/// Returns meters.
pub fn parse_elevation_meters(value: &str) -> Option<f64> {
    let mut parts = value.split_whitespace();
    let num: f64 = parts.next()?.parse().ok()?;
    let unit = parts.next().unwrap_or("m").to_ascii_lowercase();
    match unit.as_str() {
        "cm" => Some(num / 100.0),
        "m" => Some(num),
        "km" => Some(num * 1000.0),
        "ft" | "feet" => Some(num * 0.3048),
        _ => None,
    }
}
