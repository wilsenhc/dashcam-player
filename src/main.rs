use std::path::Path;

use dashcam_player::devices::{self, DevicesOutput};
use dashcam_player::nmea::{self, Fix, NmeaOutput};
use dashcam_player::scan::{self, ScanResult};

struct CliError {
    code: i32,
    message: String,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: 2,
            message: message.into(),
        }
    }
    fn runtime(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }
}

fn main() {
    dashcam_player::tune_allocator();
    #[cfg(target_os = "windows")]
    windows_installer::run();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || (args[0].starts_with('-') && args[0] != "--help") {
        // Rune's headless flags (--snap, --tree, --script, ...) also start the GUI runtime.
        let settings = dashcam_player::settings::load();
        dashcam_player::gst::configure_ranks(settings.hardware_hevc);
        dashcam_player::settings::install(settings);
        dashcam_player::ui::run();
        return;
    }
    if let Err(err) = dispatch(&args) {
        eprintln!("dashcam-player: {}", err.message);
        std::process::exit(err.code);
    }
}

#[cfg(target_os = "windows")]
mod windows_installer {
    use rune_update::win_install::{ProductSpec, run_if_asked_with_product};

    pub fn run() {
        run_if_asked_with_product(
            || {
                Some(
                    ProductSpec::new(
                        "Dashcam Player",
                        dashcam_player::ui::APP_ID,
                        "dashcam-player.exe",
                        env!("CARGO_PKG_VERSION"),
                    )
                    .with_folder("Dashcam Player")
                    .with_publisher("Wilsen Hernández")
                    .with_homepage("https://github.com/wilsenhc/dashcam-player"),
                )
            },
            || None,
        );
    }
}

fn dispatch(args: &[String]) -> Result<(), CliError> {
    match args[0].as_str() {
        "scan" => cmd_scan(&args[1..]),
        "nmea" => cmd_nmea(&args[1..]),
        "position" => cmd_position(&args[1..]),
        "devices" => cmd_devices(&args[1..]),
        other => Err(CliError::usage(format!("unknown command '{other}'"))),
    }
}

fn print_json<T: serde::Serialize>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(err) => {
            eprintln!("dashcam-player: cannot serialize output: {err}");
            std::process::exit(1);
        }
    }
}

fn cmd_scan(args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut channel: Option<u8> = None;
    let mut root: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--json" {
            json = true;
        } else if arg == "--channel" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| CliError::usage("--channel requires a value"))?;
            channel = Some(scan::channel_index(value).ok_or_else(|| {
                CliError::usage(format!("invalid channel '{value}' (expected ch1 or ch2)"))
            })?);
            i += 1;
        } else if let Some(value) = arg.strip_prefix("--channel=") {
            channel = Some(scan::channel_index(value).ok_or_else(|| {
                CliError::usage(format!("invalid channel '{value}' (expected ch1 or ch2)"))
            })?);
        } else if arg.starts_with('-') {
            return Err(CliError::usage(format!("unknown option '{arg}'")));
        } else if root.is_none() {
            root = Some(arg.clone());
        } else {
            return Err(CliError::usage(format!("unexpected argument '{arg}'")));
        }
        i += 1;
    }
    let root = root.ok_or_else(|| CliError::usage("scan requires <root>"))?;
    let result = scan::scan_root(Path::new(&root), channel).map_err(CliError::runtime)?;
    if json {
        print_json(&result);
    } else {
        print_scan_text(&result);
    }
    Ok(())
}

fn print_scan_text(result: &ScanResult) {
    for group in &result.videos {
        println!("{}", group.date);
        for clip in &group.clips {
            let channels = clip.channels.join("+");
            let nmea = if clip.nmea.is_empty() { "" } else { " +NMEA" };
            println!(
                "  {} {}  {} [{}]{}",
                clip.time, clip.name, clip.folder, channels, nmea
            );
        }
    }
    if !result.photos.is_empty() {
        println!("Photos");
        for group in &result.photos {
            for photo in &group.photos {
                println!(
                    "  {} {}  [{}]",
                    group.date,
                    photo.name,
                    photo.channels.join("+")
                );
            }
        }
    }
}

fn cmd_nmea(args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut file: Option<String> = None;
    for arg in args {
        if arg == "--json" {
            json = true;
        } else if arg.starts_with('-') {
            return Err(CliError::usage(format!("unknown option '{arg}'")));
        } else if file.is_none() {
            file = Some(arg.clone());
        } else {
            return Err(CliError::usage(format!("unexpected argument '{arg}'")));
        }
    }
    let file = file.ok_or_else(|| CliError::usage("nmea requires <file>"))?;
    let fixes = nmea::parse_file(Path::new(&file)).map_err(CliError::runtime)?;
    if json {
        let out = NmeaOutput {
            fixes: fixes.iter().map(Fix::to_json).collect(),
        };
        print_json(&out);
    } else {
        for fix in &fixes {
            print_fix_text(&fix.to_json());
        }
    }
    Ok(())
}

fn print_fix_text(fix: &nmea::FixJson) {
    let alt = fix
        .altitude_m
        .map(|v| format!(" alt {v:.1}m"))
        .unwrap_or_default();
    let sats = fix
        .satellites
        .map(|v| format!(" sats {v}"))
        .unwrap_or_default();
    let hdop = fix
        .hdop
        .map(|v| format!(" hdop {v:.2}"))
        .unwrap_or_default();
    let quality = fix
        .fix_quality
        .map(|v| format!(" q{v}"))
        .unwrap_or_default();
    println!(
        "{} {} {:.6},{:.6} {:.2} km/h {:.2}°{alt}{sats}{hdop}{quality}",
        fix.time, fix.date, fix.lat, fix.lon, fix.speed_kmh, fix.heading_deg
    );
}

fn format_num(arg: &str, value: &str) -> Result<f64, CliError> {
    let parsed: f64 = value
        .parse()
        .map_err(|_| CliError::usage(format!("invalid {arg} '{value}'")))?;
    if !parsed.is_finite() {
        return Err(CliError::usage(format!("invalid {arg} '{value}'")));
    }
    Ok(parsed)
}

fn cmd_position(args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    let mut file: Option<String> = None;
    let mut t: Option<f64> = None;
    let mut duration: Option<f64> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--json" {
            json = true;
        } else if arg == "--t" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| CliError::usage("--t requires a value"))?;
            t = Some(format_num("--t", value)?);
            i += 1;
        } else if arg == "--duration" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| CliError::usage("--duration requires a value"))?;
            duration = Some(format_num("--duration", value)?);
            i += 1;
        } else if arg.starts_with('-') {
            return Err(CliError::usage(format!("unknown option '{arg}'")));
        } else if file.is_none() {
            file = Some(arg.clone());
        } else {
            return Err(CliError::usage(format!("unexpected argument '{arg}'")));
        }
        i += 1;
    }
    let file = file.ok_or_else(|| CliError::usage("position requires <nmea>"))?;
    let (Some(t), Some(duration)) = (t, duration) else {
        return Err(CliError::usage(
            "position requires --t <sec> and --duration <sec>",
        ));
    };
    if duration <= 0.0 {
        return Err(CliError::usage("--duration must be greater than 0"));
    }
    let fixes = nmea::parse_file(Path::new(&file)).map_err(CliError::runtime)?;
    let fix = nmea::position_at(&fixes, t, duration)
        .ok_or_else(|| CliError::runtime(format!("no valid GPS fixes in {file}")))?;
    let out = fix.to_json();
    if json {
        print_json(&out);
    } else {
        print_fix_text(&out);
    }
    Ok(())
}

fn cmd_devices(args: &[String]) -> Result<(), CliError> {
    let mut json = false;
    for arg in args {
        if arg == "--json" {
            json = true;
        } else {
            return Err(CliError::usage(format!("unknown option '{arg}'")));
        }
    }
    let devices = devices::system_removable().map_err(CliError::runtime)?;
    if json {
        print_json(&DevicesOutput { devices });
    } else {
        for device in &devices {
            println!("{}\t{}", device.mount, device.source);
        }
    }
    Ok(())
}
