use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Clone, Default)]
struct ClipEntry {
    time: String,
    ch1: bool,
    ch2: bool,
    nmea_ch1: bool,
    nmea_ch2: bool,
}

#[derive(Debug, Clone, Default)]
struct PhotoEntry {
    time: String,
    ch1: bool,
    ch2: bool,
}

#[derive(Debug, Serialize)]
pub struct ScanResult {
    pub videos: Vec<DateGroup>,
    pub photos: Vec<PhotoGroup>,
}

#[derive(Debug, Serialize)]
pub struct DateGroup {
    pub date: String,
    pub clips: Vec<Clip>,
}

#[derive(Debug, Serialize)]
pub struct Clip {
    pub name: String,
    pub folder: String,
    pub time: String,
    pub channels: Vec<String>,
    pub nmea: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PhotoGroup {
    pub date: String,
    pub photos: Vec<Photo>,
}

#[derive(Debug, Serialize)]
pub struct Photo {
    pub name: String,
    pub time: String,
    pub channels: Vec<String>,
}

/// Splits `REC-YYYYMMDD-HHMMSS[suffix]` or `IMG-YYYYMMDD-HHMMSS` into (name, date, time).
fn parse_stem(stem: &str, prefix: &str) -> Option<(String, String, String)> {
    let rest = stem.strip_prefix(prefix)?;
    let bytes = rest.as_bytes();
    if bytes.len() < 15 || bytes[8] != b'-' {
        return None;
    }
    let date = &rest[..8];
    let time = &rest[9..15];
    if !date.bytes().all(|b| b.is_ascii_digit()) || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month: u32 = date[4..6].parse().ok()?;
    let day: u32 = date[6..8].parse().ok()?;
    let hour: u32 = time[0..2].parse().ok()?;
    let minute: u32 = time[2..4].parse().ok()?;
    let second: u32 = time[4..6].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let suffix = &rest[15..];
    if !suffix.is_empty() && !suffix.starts_with('[') {
        return None;
    }
    Some((
        stem.to_string(),
        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..8]),
        format!("{}:{}:{}", &time[0..2], &time[2..4], &time[4..6]),
    ))
}

fn has_ext(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn collect_video_dir(
    dir: &Path,
    folder: &'static str,
    ch1: bool,
    clips: &mut BTreeMap<(String, String, String), ClipEntry>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || !has_ext(&path, "TS") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((name, date, time)) = parse_stem(stem, "REC-") else {
            continue;
        };
        let nmea = dir.join(format!("{stem}.NMEA"));
        let e = clips
            .entry((date, folder.to_string(), name))
            .or_insert_with(|| ClipEntry {
                time,
                ..ClipEntry::default()
            });
        if ch1 {
            e.ch1 = true;
            if nmea.is_file() {
                e.nmea_ch1 = true;
            }
        } else {
            e.ch2 = true;
            if nmea.is_file() {
                e.nmea_ch2 = true;
            }
        }
    }
}

fn collect_photo_dir(dir: &Path, ch1: bool, photos: &mut BTreeMap<(String, String), PhotoEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || (!has_ext(&path, "jpg") && !has_ext(&path, "jpeg")) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((name, date, time)) = parse_stem(stem, "IMG-") else {
            continue;
        };
        let e = photos.entry((date, name)).or_insert_with(|| PhotoEntry {
            time,
            ..PhotoEntry::default()
        });
        if ch1 {
            e.ch1 = true;
        } else {
            e.ch2 = true;
        }
    }
}

pub fn channel_index(channel: &str) -> Option<u8> {
    match channel {
        "ch1" => Some(1),
        "ch2" => Some(2),
        _ => None,
    }
}

/// Scans a Pelsee card root. `channel` is None for all, or Some(1|2) to filter.
pub fn scan_root(root: &Path, channel: Option<u8>) -> Result<ScanResult, String> {
    let meta = fs::metadata(root).map_err(|e| format!("cannot read {}: {e}", root.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "cannot read {}: Not a directory (os error 20)",
            root.display()
        ));
    }

    let mut clips: BTreeMap<(String, String, String), ClipEntry> = BTreeMap::new();
    let mut photos: BTreeMap<(String, String), PhotoEntry> = BTreeMap::new();

    for (folder_name, folder_key) in [("Normal", "normal"), ("Event", "event")] {
        let base = root.join(folder_name);
        collect_video_dir(&base.join("CH1"), folder_key, true, &mut clips);
        collect_video_dir(&base.join("CH2"), folder_key, false, &mut clips);
    }
    let photo_base = root.join("Photo");
    collect_photo_dir(&photo_base.join("CH1"), true, &mut photos);
    collect_photo_dir(&photo_base.join("CH2"), false, &mut photos);

    let mut dates: BTreeMap<String, Vec<Clip>> = BTreeMap::new();
    for ((date, folder, name), e) in clips {
        let wanted = match channel {
            Some(1) => e.ch1,
            Some(2) => e.ch2,
            _ => true,
        };
        if !wanted {
            continue;
        }
        let mut channels = Vec::new();
        let mut nmea = Vec::new();
        if e.ch1 {
            channels.push("ch1".to_string());
            if e.nmea_ch1 {
                nmea.push("ch1".to_string());
            }
        }
        if e.ch2 {
            channels.push("ch2".to_string());
            if e.nmea_ch2 {
                nmea.push("ch2".to_string());
            }
        }
        dates.entry(date).or_default().push(Clip {
            name,
            folder,
            time: e.time,
            channels,
            nmea,
        });
    }

    let mut photo_dates: BTreeMap<String, Vec<Photo>> = BTreeMap::new();
    for ((date, name), e) in photos {
        let wanted = match channel {
            Some(1) => e.ch1,
            Some(2) => e.ch2,
            _ => true,
        };
        if !wanted {
            continue;
        }
        let mut channels = Vec::new();
        if e.ch1 {
            channels.push("ch1".to_string());
        }
        if e.ch2 {
            channels.push("ch2".to_string());
        }
        photo_dates.entry(date).or_default().push(Photo {
            name,
            time: e.time,
            channels,
        });
    }

    let mut videos: Vec<DateGroup> = dates
        .into_iter()
        .map(|(date, mut clips)| {
            clips.sort_by(|a, b| {
                a.time
                    .cmp(&b.time)
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| a.folder.cmp(&b.folder))
            });
            DateGroup { date, clips }
        })
        .collect();
    videos.reverse();

    let mut photo_groups: Vec<PhotoGroup> = photo_dates
        .into_iter()
        .map(|(date, mut photos)| {
            photos.sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.name.cmp(&b.name)));
            PhotoGroup { date, photos }
        })
        .collect();
    photo_groups.reverse();

    if videos.is_empty() && photo_groups.is_empty() {
        return Err(format!("no Pelsee media found in {}", root.display()));
    }

    Ok(ScanResult {
        videos,
        photos: photo_groups,
    })
}

/// Resolves a clip's `.TS` and `.NMEA` paths on disk for playback.
pub fn clip_paths(
    root: &Path,
    folder: &str,
    channel: &str,
    name: &str,
) -> (PathBuf, Option<PathBuf>) {
    let folder_dir = match folder {
        "event" => "Event",
        _ => "Normal",
    };
    let ch = match channel {
        "ch2" => "CH2",
        _ => "CH1",
    };
    let dir = root.join(folder_dir).join(ch);
    let video = dir.join(format!("{name}.TS"));
    let nmea = dir.join(format!("{name}.NMEA"));
    (video, nmea.is_file().then_some(nmea))
}

pub fn photo_path(root: &Path, channel: &str, name: &str) -> PathBuf {
    let ch = match channel {
        "ch2" => "CH2",
        _ => "CH1",
    };
    root.join("Photo").join(ch).join(format!("{name}.jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("spec")
            .join("cases")
            .join("card")
    }

    #[test]
    fn parse_stem_accepts_tlp_suffix_and_rejects_bad_names() {
        assert_eq!(
            parse_stem("REC-20261218-110116[TLP]", "REC-"),
            Some((
                "REC-20261218-110116[TLP]".to_string(),
                "2026-12-18".to_string(),
                "11:01:16".to_string()
            ))
        );
        assert!(parse_stem("REC-20261340-256199", "REC-").is_none());
        assert!(parse_stem("REC-20261218-110116junk", "REC-").is_none());
        assert!(parse_stem("IMG-20261115-181611", "IMG-").is_some());
    }

    #[test]
    fn scan_fixture_card_groups_and_pairs_clips() {
        let result = scan_root(&fixture_root(), None).unwrap();
        let dates: Vec<&str> = result.videos.iter().map(|g| g.date.as_str()).collect();
        assert_eq!(
            dates,
            ["2026-12-21", "2026-12-20", "2026-12-19", "2026-12-18"]
        );
        let dec18 = &result.videos[3].clips;
        assert_eq!(dec18.len(), 2);
        assert_eq!(dec18[0].channels, ["ch1", "ch2"]);
        assert_eq!(dec18[0].nmea, ["ch1", "ch2"]);
        let dec19 = &result.videos[2].clips[0];
        assert!(dec19.nmea.is_empty());
        let ch1_only = &result.videos[0].clips[0];
        assert_eq!(ch1_only.channels, ["ch1"]);
        assert_eq!(result.photos.len(), 2);
    }

    #[test]
    fn scan_channel_filter_drops_unavailable_items() {
        let result = scan_root(&fixture_root(), Some(2)).unwrap();
        let names: Vec<&str> = result
            .videos
            .iter()
            .flat_map(|g| g.clips.iter().map(|c| c.name.as_str()))
            .collect();
        assert!(!names.contains(&"REC-20261221-080000"));
        assert_eq!(names.len(), 4);
    }
}
