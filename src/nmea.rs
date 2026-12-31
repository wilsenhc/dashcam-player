use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    pub time: String,
    pub date: String,
    pub lat: f64,
    pub lon: f64,
    pub speed_kmh: f64,
    pub heading_deg: f64,
    pub altitude_m: Option<f64>,
    pub satellites: Option<u32>,
    pub hdop: Option<f64>,
    pub fix_quality: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct FixJson {
    pub time: String,
    pub date: String,
    pub lat: f64,
    pub lon: f64,
    pub speed_kmh: f64,
    pub heading_deg: f64,
    pub altitude_m: Option<f64>,
    pub satellites: Option<u32>,
    pub hdop: Option<f64>,
    pub fix_quality: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct NmeaOutput {
    pub fixes: Vec<FixJson>,
}

fn round_to(x: f64, decimals: i32) -> f64 {
    let p = 10f64.powi(decimals);
    let r = (x * p).round() / p;
    if r == 0.0 { 0.0 } else { r }
}

impl Fix {
    pub fn to_json(&self) -> FixJson {
        FixJson {
            time: self.time.clone(),
            date: self.date.clone(),
            lat: round_to(self.lat, 6),
            lon: round_to(self.lon, 6),
            speed_kmh: round_to(self.speed_kmh, 2),
            heading_deg: round_to(self.heading_deg, 2),
            altitude_m: self.altitude_m.map(|v| round_to(v, 1)),
            satellites: self.satellites,
            hdop: self.hdop.map(|v| round_to(v, 2)),
            fix_quality: self.fix_quality,
        }
    }
}

/// Pelsee firmware writes nonstandard checksums on every RMC/GGA sentence (while GSA/GSV/VTG
/// match). Checksum validation stays strict when the file has at least one valid RMC/GGA
/// checksum, and is relaxed only when none of them match.
fn rmc_gga_checksums_valid(text: &str) -> bool {
    let mut valid = 0usize;
    let mut invalid = 0usize;
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix('$') else {
            continue;
        };
        let Some((body, tail)) = rest.rsplit_once('*') else {
            continue;
        };
        let Some(id) = body.split(',').next() else {
            continue;
        };
        if id.len() != 5 || !matches!(&id[2..], "RMC" | "GGA") {
            continue;
        }
        let Some(expected) = tail.get(..2).and_then(|h| u8::from_str_radix(h, 16).ok()) else {
            invalid += 1;
            continue;
        };
        let computed = body.bytes().fold(0u8, |acc, b| acc ^ b);
        if computed == expected {
            valid += 1;
        } else {
            invalid += 1;
        }
    }
    !(valid == 0 && invalid > 0)
}

/// Validates the `$...*HH` checksum when present and returns the body without `$` and `*HH`.
fn sentence_body(line: &str, strict: bool) -> Option<&str> {
    let line = line.trim();
    let rest = line.strip_prefix('$')?;
    if rest.is_empty() {
        return None;
    }
    let Some((body, tail)) = rest.rsplit_once('*') else {
        return Some(rest);
    };
    let checksum = tail.get(..2)?;
    let expected = u8::from_str_radix(checksum, 16).ok()?;
    let computed = body.bytes().fold(0u8, |acc, b| acc ^ b);
    if computed != expected && strict {
        return None;
    }
    Some(body)
}

fn normalize_time(raw: &str) -> Option<String> {
    let digits = raw.get(..6)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hh: u32 = digits[0..2].parse().ok()?;
    let mm: u32 = digits[2..4].parse().ok()?;
    let ss: u32 = digits[4..6].parse().ok()?;
    if hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    Some(format!("{hh:02}:{mm:02}:{ss:02}"))
}

fn normalize_date(raw: &str) -> Option<String> {
    let digits = raw.get(..6)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u32 = digits[0..2].parse().ok()?;
    let month: u32 = digits[2..4].parse().ok()?;
    let year: u32 = digits[4..6].parse().ok()?;
    if month == 0 || month > 12 || day == 0 || day > 31 {
        return None;
    }
    Some(format!("20{year:02}-{month:02}-{day:02}"))
}

fn parse_coord(raw: &str, hemisphere: &str, is_lat: bool) -> Option<f64> {
    let value: f64 = raw.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let degrees = (value / 100.0).floor();
    let minutes = value - degrees * 100.0;
    if !(0.0..60.0).contains(&minutes) {
        return None;
    }
    let max = if is_lat { 90.0 } else { 180.0 };
    if degrees > max {
        return None;
    }
    let mag = degrees + minutes / 60.0;
    match hemisphere {
        "N" | "E" => Some(mag),
        "S" | "W" => Some(-mag),
        _ => None,
    }
}

struct Gga {
    altitude_m: Option<f64>,
    satellites: Option<u32>,
    hdop: Option<f64>,
    fix_quality: Option<u32>,
}

fn parse_gga(parts: &[&str], gga: &mut HashMap<String, Gga>) {
    let Some(time) = parts.get(1).and_then(|t| normalize_time(t)) else {
        return;
    };
    let opt_f64 = |i: usize| {
        parts
            .get(i)
            .and_then(|s| {
                if s.is_empty() {
                    None
                } else {
                    s.parse::<f64>().ok()
                }
            })
            .filter(|v| v.is_finite())
    };
    let opt_u32 = |i: usize| {
        parts.get(i).and_then(|s| {
            if s.is_empty() {
                None
            } else {
                s.parse::<u32>().ok()
            }
        })
    };
    gga.insert(
        time,
        Gga {
            altitude_m: opt_f64(9),
            satellites: opt_u32(7),
            hdop: opt_f64(8),
            fix_quality: opt_u32(6),
        },
    );
}

/// Parses NMEA text into valid RMC fixes (status A), enriched with matching GGA fields.
pub fn parse_text(text: &str) -> Vec<Fix> {
    let strict_checksums = rmc_gga_checksums_valid(text);
    let mut raw_fixes: Vec<Fix> = Vec::new();
    let mut gga: HashMap<String, Gga> = HashMap::new();
    for line in text.lines() {
        let Some(body) = sentence_body(line, strict_checksums) else {
            continue;
        };
        let parts: Vec<&str> = body.split(',').collect();
        let Some(id) = parts.first() else {
            continue;
        };
        if id.len() != 5 {
            continue;
        }
        match &id[2..] {
            "GGA" => parse_gga(&parts, &mut gga),
            "RMC" => {
                if parts.len() < 10 || parts[2] != "A" {
                    continue;
                }
                let (Some(time), Some(date)) = (normalize_time(parts[1]), normalize_date(parts[9]))
                else {
                    continue;
                };
                let (Some(lat), Some(lon)) = (
                    parse_coord(parts[3], parts[4], true),
                    parse_coord(parts[5], parts[6], false),
                ) else {
                    continue;
                };
                let knots: f64 = if parts[7].is_empty() {
                    0.0
                } else {
                    match parts[7].parse::<f64>() {
                        Ok(v) if v.is_finite() && v >= 0.0 => v,
                        _ => continue,
                    }
                };
                let heading: f64 = if parts[8].is_empty() {
                    0.0
                } else {
                    match parts[8].parse::<f64>() {
                        Ok(v) if v.is_finite() => v,
                        _ => continue,
                    }
                };
                raw_fixes.push(Fix {
                    time,
                    date,
                    lat,
                    lon,
                    speed_kmh: knots * 1.852,
                    heading_deg: heading,
                    altitude_m: None,
                    satellites: None,
                    hdop: None,
                    fix_quality: None,
                });
            }
            _ => {}
        }
    }
    for fix in &mut raw_fixes {
        if let Some(g) = gga.get(&fix.time) {
            fix.altitude_m = g.altitude_m;
            fix.satellites = g.satellites;
            fix.hdop = g.hdop;
            fix.fix_quality = g.fix_quality;
        }
    }
    raw_fixes
}

/// Reads and parses an `.NMEA` file; a file without any valid fix is an error.
pub fn parse_file(path: &Path) -> Result<Vec<Fix>, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let fixes = parse_text(&text);
    if fixes.is_empty() {
        return Err(format!("no valid GPS fixes in {}", path.display()));
    }
    Ok(fixes)
}

/// Telemetry at playback time `t` of a clip with duration `duration`:
/// fraction of duration -> interpolated fix index, with linear interpolation.
pub fn position_at(fixes: &[Fix], t: f64, duration: f64) -> Option<Fix> {
    if fixes.is_empty() || !t.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let n = fixes.len();
    if n == 1 {
        return Some(fixes[0].clone());
    }
    let fraction = (t / duration).clamp(0.0, 1.0);
    let idxf = fraction * (n - 1) as f64;
    let i = (idxf.floor() as usize).min(n - 1);
    let j = (i + 1).min(n - 1);
    let w = idxf - i as f64;
    let a = &fixes[i];
    let b = &fixes[j];
    let nearest = if w < 0.5 { a } else { b };
    let lerp = |x: f64, y: f64| x + (y - x) * w;
    Some(Fix {
        time: nearest.time.clone(),
        date: nearest.date.clone(),
        lat: lerp(a.lat, b.lat),
        lon: lerp(a.lon, b.lon),
        speed_kmh: lerp(a.speed_kmh, b.speed_kmh),
        heading_deg: lerp(a.heading_deg, b.heading_deg),
        altitude_m: nearest.altitude_m,
        satellites: nearest.satellites,
        hdop: nearest.hdop,
        fix_quality: nearest.fix_quality,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("spec/cases/card/Normal/CH1/REC-20261218-101053.NMEA");
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn parses_three_fixes_and_skips_bad_lines() {
        let fixes = parse_text(&fixture());
        assert_eq!(fixes.len(), 3);
        assert_eq!(fixes[0].time, "14:10:57");
        assert_eq!(fixes[0].date, "2026-12-18");
        assert!((fixes[0].lat - 10.0).abs() < 1e-12);
        assert!((fixes[0].lon + 67.0).abs() < 1e-12);
        assert!((fixes[0].speed_kmh - 18.52).abs() < 1e-9);
        assert_eq!(fixes[0].satellites, Some(8));
        assert_eq!(fixes[0].fix_quality, Some(1));
        assert_eq!(fixes[1].satellites, Some(9));
        assert_eq!(fixes[2].altitude_m, Some(300.4));
    }

    #[test]
    fn rejects_bad_checksum_and_non_fix_sentences_when_checksums_are_valid() {
        let text = "$GPRMC,141057.00,A,1000.00000,N,06700.00000,W,10.00,90.00,181226,,,A*4C\n\
                    $GPRMC,141057.50,A,1100.00000,N,06800.00000,W,99.00,45.00,181226,,,A*00\n\
                    $GPRMC,141057.00,V,1000.00000,N,06700.00000,W,10.00,90.00,181226,,,A\n\
                    $GNGSA,A,3,03,10,16,26,27,28,29,31,,,,,0.9,0.9,0.9,1\n";
        let fixes = parse_text(text);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].lat, 10.0);
    }

    #[test]
    fn accepts_pelsee_nonstandard_rmc_gga_checksums_when_none_match() {
        let text = "$GPRMC,141057.00,A,1000.00000,N,06700.00000,W,10.00,90.00,181226,,,A*00\n\
                    $GPGGA,141057.00,1000.00000,N,06700.00000,W,1,08,0.9,100.4,M,0.0,M,,*00\n";
        let fixes = parse_text(text);
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].time, "14:10:57");
        assert_eq!(fixes[0].altitude_m, Some(100.4));
    }

    #[test]
    fn position_interpolates_and_clamps() {
        let fixes = parse_text(&fixture());
        let mid = position_at(&fixes, 15.0, 60.0).unwrap();
        assert!((mid.lat - 10.008_333_333_333_333).abs() < 1e-9);
        assert_eq!(mid.time, "14:10:58");
        let end = position_at(&fixes, 90.0, 60.0).unwrap();
        assert_eq!(end.time, "14:10:59");
        assert!((end.lat - (10.0 + 2.0 / 60.0)).abs() < 1e-9);
        assert!(position_at(&fixes, 1.0, 0.0).is_none());
    }

    #[test]
    fn rounds_json_values() {
        let fixes = parse_text(&fixture());
        let j = fixes[1].to_json();
        assert_eq!(j.lat, 10.016667);
        assert_eq!(j.lon, -67.016667);
        assert_eq!(j.speed_kmh, 37.04);
    }
}
