use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    Mkv,
    Wmv,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 3] = [Self::Mp4, Self::Mkv, Self::Wmv];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
            Self::Wmv => "WMV",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Wmv => "wmv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportResolution {
    Original,
    P1440,
    P1080,
    P720,
    P480,
}

impl ExportResolution {
    pub const ALL: [ExportResolution; 5] = [
        Self::Original,
        Self::P1440,
        Self::P1080,
        Self::P720,
        Self::P480,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::P1440 => "1440p",
            Self::P1080 => "1080p",
            Self::P720 => "720p",
            Self::P480 => "480p",
        }
    }

    pub fn height(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::P1440 => Some(1440),
            Self::P1080 => Some(1080),
            Self::P720 => Some(720),
            Self::P480 => Some(480),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl BlurRect {
    /// Normalized selection covering the lower-left area where dashcam coordinates usually sit.
    pub const DEFAULT: Self = Self {
        x: 0.04,
        y: 0.78,
        w: 0.55,
        h: 0.18,
    };

    pub fn clamped(self, min_size: f32) -> Self {
        let min_size = min_size.clamp(0.001, 1.0);
        let w = self.w.clamp(min_size, 1.0);
        let h = self.h.clamp(min_size, 1.0);
        let x = self.x.clamp(0.0, 1.0 - w);
        let y = self.y.clamp(0.0, 1.0 - h);
        Self { x, y, w, h }
    }
}

pub struct ExportRequest<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub start: f64,
    pub end: f64,
    pub format: ExportFormat,
    pub resolution: ExportResolution,
    pub blur: Option<BlurRect>,
    pub blur_strength: f32,
}

pub fn ffmpeg_args(req: &ExportRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-n",
        "-progress",
        "pipe:1",
        "-nostats",
        "-ss",
    ]
    .map(OsString::from)
    .into();
    args.push(format!("{:.3}", req.start.max(0.0)).into());
    args.push("-i".into());
    args.push(req.input.as_os_str().to_os_string());
    args.push("-t".into());
    args.push(format!("{:.3}", (req.end - req.start).max(0.0)).into());
    if let Some(blur) = req.blur
        && req.blur_strength > 0.0
    {
        let rect = blur.clamped(0.01);
        let strength = (req.blur_strength / 100.0).clamp(0.0, 1.0);
        let rx = format!("{:.4}", rect.x);
        let ry = format!("{:.4}", rect.y);
        let rw = format!("{:.4}", rect.w);
        let rh = format!("{:.4}", rect.h);
        let radius = strength * 0.20;
        let prep = match req.resolution.height() {
            Some(height) => format!("[0:v:0]scale=-2:{height},split=2[base][reg];"),
            None => "[0:v:0]split=2[base][reg];".to_string(),
        };
        let graph = format!(
            "{prep}[reg]crop=w=iw*{rw}:h=ih*{rh}:x=iw*{rx}:y=ih*{ry},boxblur=luma_radius=max(1\\,min(h\\,w)*{radius:.4}):luma_power=2[blur];[base][blur]overlay=x=W*{rx}:y=H*{ry}:shortest=1[v]"
        );
        args.push("-filter_complex".into());
        args.push(graph.into());
        args.extend(["-map", "[v]", "-map", "0:a:0?"].map(OsString::from));
    } else {
        args.extend(["-map", "0:v:0", "-map", "0:a:0?"].map(OsString::from));
        if let Some(height) = req.resolution.height() {
            args.push("-vf".into());
            args.push(format!("scale=-2:{height}").into());
        }
    }
    args.extend(["-map_metadata", "-1"].map(OsString::from));
    match req.format {
        ExportFormat::Mp4 => args.extend(
            [
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "20",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "192k",
                "-movflags",
                "+faststart",
            ]
            .map(OsString::from),
        ),
        ExportFormat::Mkv => args.extend(
            [
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-b:a", "192k",
            ]
            .map(OsString::from),
        ),
        ExportFormat::Wmv => args.extend(
            [
                "-c:v", "wmv2", "-q:v", "5", "-pix_fmt", "yuv420p", "-c:a", "wmav2", "-b:a", "192k",
            ]
            .map(OsString::from),
        ),
    }
    args.push(req.output.as_os_str().to_os_string());
    args
}

pub fn export_filename(name: &str, format: ExportFormat) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter an export file name.".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("That file name is not valid.".to_string());
    }
    if trimmed.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err("File name cannot contain / \\ : * ? \" < > | characters.".to_string());
    }
    let extension = format.extension();
    let suffix = format!(".{extension}");
    let lower = trimmed.to_ascii_lowercase();
    let stem = if lower.ends_with(&suffix) {
        &trimmed[..trimmed.len() - suffix.len()]
    } else {
        trimmed
    };
    if stem.trim_end_matches('.').is_empty() {
        return Err("Enter an export file name.".to_string());
    }
    Ok(format!("{stem}{suffix}"))
}

pub fn export_path(folder: &Path, name: &str, format: ExportFormat) -> Result<PathBuf, String> {
    if !folder.is_dir() {
        return Err(format!(
            "Export folder does not exist: {}",
            folder.display()
        ));
    }
    let filename = export_filename(name, format)?;
    let path = folder.join(filename);
    if path.exists() {
        return Err(format!("File already exists: {}", path.display()));
    }
    Ok(path)
}

#[derive(Debug, Clone)]
pub enum ExportStatus {
    Running(f64),
    Done,
    Failed(String),
}

pub struct ExportJob {
    pub output: PathBuf,
    status: Mutex<ExportStatus>,
}

impl ExportJob {
    pub fn status(&self) -> ExportStatus {
        self.status
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| ExportStatus::Failed("Export thread stopped.".to_string()))
    }

    fn set_status(&self, status: ExportStatus) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = status;
        }
    }
}

pub fn spawn_export(args: Vec<OsString>, output: PathBuf, duration: f64) -> Arc<ExportJob> {
    let job = Arc::new(ExportJob {
        output: output.clone(),
        status: Mutex::new(ExportStatus::Running(0.0)),
    });
    let worker = Arc::clone(&job);
    thread::spawn(move || {
        if let Err(err) = run_ffmpeg(&args, duration, &worker) {
            let _ = fs::remove_file(&output);
            worker.set_status(ExportStatus::Failed(err));
        } else {
            worker.set_status(ExportStatus::Done);
        }
    });
    job
}

fn run_ffmpeg(args: &[OsString], duration: f64, job: &ExportJob) -> Result<(), String> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                "ffmpeg is not installed or not on PATH. Install it with: sudo apt install ffmpeg"
                    .to_string()
            } else {
                format!("Could not start ffmpeg: {err}")
            }
        })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stderr_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    if let Some(out) = stdout {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(raw) = line.strip_prefix("out_time_us=")
                && let Ok(micros) = raw.trim().parse::<i64>()
                && duration > 0.0
            {
                let progress = (micros as f64 / 1_000_000.0 / duration).clamp(0.0, 1.0);
                job.set_status(ExportStatus::Running(progress));
            }
        }
    }
    let status = child
        .wait()
        .map_err(|err| format!("Could not wait for ffmpeg: {err}"))?;
    let stderr_bytes = stderr_thread.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&stderr_bytes);
    let combined: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let tail = combined
        .iter()
        .rev()
        .take(4)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(" | ");
    if tail.is_empty() {
        Err(format!("ffmpeg exited with {status}"))
    } else {
        Err(tail.chars().take(320).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_strings(request: &ExportRequest) -> Vec<String> {
        ffmpeg_args(request)
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn builds_mp4_720_args_with_trim_and_scale() {
        let req = ExportRequest {
            input: Path::new("/card/clip.TS"),
            output: Path::new("/out/clip.mp4"),
            start: 5.25,
            end: 12.75,
            format: ExportFormat::Mp4,
            resolution: ExportResolution::P720,
            blur: None,
            blur_strength: 0.0,
        };
        let args = args_strings(&req);
        assert!(args.windows(2).any(|pair| pair == ["-ss", "5.250"]));
        assert!(args.windows(2).any(|pair| pair == ["-t", "7.500"]));
        assert!(args.windows(2).any(|pair| pair == ["-vf", "scale=-2:720"]));
        assert!(args.windows(2).any(|pair| pair == ["-c:v", "libx264"]));
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "aac"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-movflags", "+faststart"])
        );
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:v:0"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:a:0?"]));
        assert_eq!(args.last().map(String::as_str), Some("/out/clip.mp4"));
    }

    #[test]
    fn original_resolution_omits_scale_and_formats_pick_codecs() {
        let mkv = args_strings(&ExportRequest {
            input: Path::new("/in.ts"),
            output: Path::new("/out.mkv"),
            start: 0.0,
            end: 2.0,
            format: ExportFormat::Mkv,
            resolution: ExportResolution::Original,
            blur: None,
            blur_strength: 0.0,
        });
        assert!(!mkv.iter().any(|arg| arg == "-vf"));
        assert!(!mkv.iter().any(|arg| arg == "+faststart"));

        let wmv = args_strings(&ExportRequest {
            input: Path::new("/in.ts"),
            output: Path::new("/out.wmv"),
            start: 1.0,
            end: 2.0,
            format: ExportFormat::Wmv,
            resolution: ExportResolution::P1080,
            blur: None,
            blur_strength: 0.0,
        });
        assert!(wmv.windows(2).any(|pair| pair == ["-c:v", "wmv2"]));
        assert!(wmv.windows(2).any(|pair| pair == ["-c:a", "wmav2"]));
        assert!(wmv.windows(2).any(|pair| pair == ["-vf", "scale=-2:1080"]));
    }

    #[test]
    fn blur_filter_uses_normalized_rect_and_strength() {
        let args = args_strings(&ExportRequest {
            input: Path::new("/in.TS"),
            output: Path::new("/out.mp4"),
            start: 2.0,
            end: 6.0,
            format: ExportFormat::Mp4,
            resolution: ExportResolution::P720,
            blur: Some(BlurRect {
                x: 0.1,
                y: 0.8,
                w: 0.3,
                h: 0.15,
            }),
            blur_strength: 50.0,
        });
        let filter = args
            .windows(2)
            .find(|pair| pair[0] == "-filter_complex")
            .map(|pair| pair[1].clone())
            .expect("filter_complex");
        assert!(filter.contains("scale=-2:720,split=2[base][reg]"));
        assert!(filter.contains("crop=w=iw*0.3000:h=ih*0.1500:x=iw*0.1000:y=ih*0.8000"));
        assert!(filter.contains("boxblur=luma_radius=max(1\\,min(h\\,w)*0.1000):luma_power=2"));
        assert!(filter.contains("overlay=x=W*0.1000:y=H*0.8000:shortest=1[v]"));
        assert!(args.windows(2).any(|pair| pair == ["-map", "[v]"]));
        assert!(!args.windows(2).any(|pair| pair == ["-map", "0:v:0"]));
        assert!(!args.iter().any(|arg| arg == "-vf"));
    }

    #[test]
    fn blur_rect_clamps_inside_frame() {
        let rect = BlurRect {
            x: 0.95,
            y: -0.2,
            w: 0.5,
            h: 0.001,
        }
        .clamped(0.04);
        assert_eq!(rect.w, 0.5);
        assert_eq!(rect.h, 0.04);
        assert!((rect.x - 0.5).abs() < 1e-6);
        assert_eq!(rect.y, 0.0);
    }

    #[test]
    fn validates_and_normalizes_export_file_names() {
        assert_eq!(
            export_filename("  clip 1 ", ExportFormat::Mp4).unwrap(),
            "clip 1.mp4"
        );
        assert_eq!(
            export_filename("clip.mkv", ExportFormat::Mkv).unwrap(),
            "clip.mkv"
        );
        assert_eq!(
            export_filename("clip.MP4", ExportFormat::Mp4).unwrap(),
            "clip.mp4"
        );
        assert!(export_filename("", ExportFormat::Mp4).is_err());
        assert!(export_filename("../clip", ExportFormat::Mp4).is_err());
        assert!(export_filename("bad/name", ExportFormat::Mp4).is_err());
        assert!(export_filename("clip.txt", ExportFormat::Wmv).unwrap() == "clip.txt.wmv");
    }

    #[test]
    fn export_path_rejects_missing_folder_and_existing_file() {
        let dir = std::env::temp_dir().join(format!("dashcam-export-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = export_path(&dir, "clip", ExportFormat::Mp4).unwrap();
        assert_eq!(path, dir.join("clip.mp4"));
        fs::write(&path, b"x").unwrap();
        assert!(export_path(&dir, "clip", ExportFormat::Mp4).is_err());
        assert!(export_path(&dir.join("missing"), "clip", ExportFormat::Mp4).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
