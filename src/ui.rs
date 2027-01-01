use std::borrow::Cow;
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rune::tok::{self, Theme, type_};
use rune::{
    AppSpec, Color, Cursor, Cx, Drag, El, FileDialogOptions, GrowthSpec, Image, ImageCache, Key,
    KeyEvent, Phase, Pixels, Player, PlayerState, ScrollSpec, SharedWindowSpec, SurfaceFit,
    TextEdit, TextStyle, Tx, Waker, col, el, row, text, text_input,
};

use crate::devices::{self, Device};
use crate::export_clip::{self, ExportFormat, ExportJob, ExportResolution, ExportStatus};
use crate::map::{self, MAX_ZOOM, MIN_ZOOM, MapShared, MapView};
use crate::nmea::{self, Fix};
use crate::scan::{self, ScanResult};

const MAP_W: f32 = 384.0;
const MAP_H: f32 = 288.0;
const MAP_PIX_W: u32 = 384;
const MAP_PIX_H: u32 = 288;
const FS_BAR_H: f32 = 58.0;
const ROW_H: f32 = 30.0;
const MIN_VIDEO_H: f32 = 240.0;
const SIDEBAR_W: f32 = 300.0;
const RIGHT_W: f32 = 404.0;
const BODY_PAD: f32 = 12.0;
const BODY_GAP: f32 = 12.0;
const FS_CONTROLS_TIMEOUT: f64 = 3.0;
const PLAYBACK_POLL: Duration = Duration::from_millis(33);
pub const APP_ID: &str = "io.github.wilsenhc.dashcam-player";
const ABOUT_WINDOW_KEY: &str = "about";
const SETTINGS_WINDOW_KEY: &str = "settings";
const EXPORT_CLIP_WINDOW_KEY: &str = "export-clip";
const MIN_EXPORT_SEC: f64 = 0.2;
const REPO_URL: &str = "https://github.com/wilsenhc/dashcam-player";
const CONTRIBUTORS_URL: &str = "https://github.com/wilsenhc/dashcam-player/graphs/contributors";
const ISSUES_URL: &str = "https://github.com/wilsenhc/dashcam-player/issues";
const LICENSE_URL: &str = "https://github.com/wilsenhc/dashcam-player/blob/main/LICENSE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Ch1,
    Ch2,
}

impl Channel {
    fn key(self) -> &'static str {
        match self {
            Channel::Ch1 => "ch1",
            Channel::Ch2 => "ch2",
        }
    }
    fn short(self) -> &'static str {
        match self {
            Channel::Ch1 => "Front",
            Channel::Ch2 => "Back",
        }
    }
    fn button_label(self) -> &'static str {
        match self {
            Channel::Ch1 => "Front · CH1",
            Channel::Ch2 => "Back · CH2",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Videos,
    Photos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TlpFilter {
    All,
    Hide,
    Only,
}

impl TlpFilter {
    fn label(self) -> &'static str {
        match self {
            TlpFilter::All => "All",
            TlpFilter::Hide => "Hide TLP",
            TlpFilter::Only => "TLP only",
        }
    }
}

fn clip_matches_event_tlp(clip: &scan::Clip, event_only: bool, tlp_filter: TlpFilter) -> bool {
    let event_ok = !event_only || clip.folder == "event";
    let is_tlp = clip.name.contains("[TLP]");
    let tlp_ok = match tlp_filter {
        TlpFilter::All => true,
        TlpFilter::Hide => !is_tlp,
        TlpFilter::Only => is_tlp,
    };
    event_ok && tlp_ok
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewQuality {
    Substream,
    Main,
}

impl PreviewQuality {
    fn uses_substream(self) -> bool {
        self == PreviewQuality::Substream
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportDragKind {
    Start,
    End,
    Playhead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlurDragKind {
    Move,
    Nw,
    Ne,
    Sw,
    Se,
}

#[derive(Clone)]
struct ClipRef {
    name: String,
    folder: String,
    time: String,
}

#[derive(Clone)]
enum ListRow {
    Date {
        label: String,
        count: usize,
    },
    Clip {
        name: String,
        folder: String,
        time: String,
        event: bool,
        ch1_only: bool,
    },
    Photo {
        name: String,
        time: String,
    },
}

impl ListRow {
    fn key(&self, index: usize) -> String {
        match self {
            ListRow::Date { label, .. } => format!("date-{label}-{index}"),
            ListRow::Clip { name, folder, .. } => format!("clip-{folder}-{name}"),
            ListRow::Photo { name, .. } => format!("photo-{name}"),
        }
    }
}

fn embedded_icon_pixels() -> Pixels {
    match image::load_from_memory(include_bytes!("../assets/icon-128.png")) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            Pixels::from_rgba(w, h, rgba.into_raw())
        }
        Err(_) => Pixels::new(),
    }
}

pub struct State {
    waker: Option<Waker>,
    image_cache: Option<ImageCache>,

    root: Option<PathBuf>,
    scan: Option<ScanResult>,
    channel: Channel,
    tab: Tab,
    rows: Vec<ListRow>,

    date_filter: Option<String>,
    date_picker_open: bool,
    date_options: Vec<(String, usize)>,
    event_only: bool,
    tlp_filter: TlpFilter,
    visible_count: usize,
    channel_total: usize,

    selected_video: Option<ClipRef>,
    preview_quality: PreviewQuality,
    selected_photo: Option<String>,
    selected_photo_time: Option<String>,

    player: Option<Player>,
    fixes: Vec<Fix>,
    telemetry: Option<Fix>,
    last_duration: Option<f64>,
    last_time: f64,
    last_state: u8,
    last_playing: bool,
    last_seeking: bool,

    notice: Option<String>,
    usb_panel: bool,
    devices: Vec<Device>,
    about_open: bool,
    settings_open: bool,
    settings: crate::settings::Settings,

    export_open: bool,
    export_source: Option<PathBuf>,
    export_title: String,
    export_player: Option<Player>,
    export_duration: Option<f64>,
    export_time: f64,
    export_playing: bool,
    export_state_key: u8,
    export_start: f64,
    export_end: f64,
    export_drag: Option<ExportDragKind>,
    export_loop_guard: bool,
    export_name: TextEdit,
    export_format: ExportFormat,
    export_resolution: ExportResolution,
    export_folder: Option<PathBuf>,
    export_job: Option<Arc<ExportJob>>,
    export_progress: f64,
    export_notice: Option<String>,
    export_notice_is_error: bool,
    export_blur_enabled: bool,
    export_blur_strength: f32,
    export_blur_rect: export_clip::BlurRect,
    export_blur_drag: Option<BlurDragKind>,
    export_blur_grab: (f32, f32),

    map_shared: Arc<MapShared>,
    map_pixels: Pixels,
    map_zoom: u8,
    map_center: (f64, f64),
    map_follow: bool,
    map_dirty: bool,
    map_offline: bool,
    map_drag_last: Option<(f32, f32)>,

    photo_image: Option<Image>,
    photo_ready: bool,
    photo_error: Option<String>,
    app_icon: Pixels,

    /// `None` keeps the video area at 16:9 of its laid-out width; `Some(h)` is a manual drag height.
    video_height: Option<f32>,
    resize_start_height: Option<f32>,
    window_w: Cell<f32>,
    window_h: Cell<f32>,

    trim_at: Option<f64>,
    trim_request: bool,

    fullscreen_live: Cell<bool>,
    fs_controls_visible: bool,
    fs_deadline: Option<f64>,
    fs_touch_pending: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            waker: None,
            image_cache: None,
            root: None,
            scan: None,
            channel: Channel::Ch1,
            tab: Tab::Videos,
            rows: Vec::new(),
            date_filter: None,
            date_picker_open: false,
            date_options: Vec::new(),
            event_only: false,
            tlp_filter: TlpFilter::All,
            visible_count: 0,
            channel_total: 0,
            selected_video: None,
            preview_quality: PreviewQuality::Substream,
            selected_photo: None,
            selected_photo_time: None,
            player: None,
            fixes: Vec::new(),
            telemetry: None,
            last_duration: None,
            last_time: 0.0,
            last_state: 255,
            last_playing: false,
            last_seeking: false,
            notice: None,
            usb_panel: false,
            devices: Vec::new(),
            about_open: false,
            settings_open: false,
            settings: crate::settings::current(),
            export_open: false,
            export_source: None,
            export_title: String::new(),
            export_player: None,
            export_duration: None,
            export_time: 0.0,
            export_playing: false,
            export_state_key: 255,
            export_start: 0.0,
            export_end: 0.0,
            export_drag: None,
            export_loop_guard: false,
            export_name: TextEdit::new(""),
            export_format: ExportFormat::Mp4,
            export_resolution: ExportResolution::Original,
            export_folder: None,
            export_job: None,
            export_progress: 0.0,
            export_notice: None,
            export_notice_is_error: false,
            export_blur_enabled: false,
            export_blur_strength: 50.0,
            export_blur_rect: export_clip::BlurRect::DEFAULT,
            export_blur_drag: None,
            export_blur_grab: (0.0, 0.0),
            map_shared: MapShared::new(),
            map_pixels: Pixels::new(),
            map_zoom: 16,
            map_center: (20.0, 0.0),
            map_follow: true,
            map_dirty: false,
            map_offline: false,
            map_drag_last: None,
            photo_image: None,
            photo_ready: false,
            photo_error: None,
            app_icon: embedded_icon_pixels(),
            video_height: None,
            resize_start_height: None,
            window_w: Cell::new(1400.0),
            window_h: Cell::new(900.0),
            trim_at: None,
            trim_request: false,
            fullscreen_live: Cell::new(false),
            fs_controls_visible: true,
            fs_deadline: None,
            fs_touch_pending: false,
        }
    }
}

fn date_label(date: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    if date.len() == 10
        && let (Ok(month), Ok(day)) = (date[5..7].parse::<usize>(), date[6..8].parse::<usize>())
        && (1..=12).contains(&month)
    {
        return format!("{} {}, {}", MONTHS[month - 1], day, &date[0..4]);
    }
    date.to_string()
}

fn format_clock(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}

fn format_clock_precise(seconds: f64) -> String {
    let total = seconds.max(0.0);
    let m = (total / 60.0).floor() as u64;
    let s = total - m as f64 * 60.0;
    format!("{m}:{s:04.1}")
}

fn default_export_folder() -> PathBuf {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return PathBuf::from(".");
    };
    let home = PathBuf::from(home);
    let videos = home.join("Videos");
    if videos.is_dir() {
        videos
    } else if home.is_dir() {
        home
    } else {
        PathBuf::from(".")
    }
}

fn format_int_with_commas(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl State {
    fn root_path(&self) -> Option<&PathBuf> {
        self.root.as_ref()
    }

    fn current_duration(&self) -> f64 {
        self.player
            .as_ref()
            .and_then(|p| p.duration())
            .filter(|d| *d > 0.0)
            .or(self.last_duration)
            .unwrap_or(0.0)
    }

    fn clip_has_channel(&self, name: &str, folder: &str, channel: Channel) -> bool {
        self.scan.as_ref().is_some_and(|scan| {
            scan.videos.iter().any(|group| {
                group.clips.iter().any(|clip| {
                    clip.name == name
                        && clip.folder == folder
                        && clip.channels.iter().any(|c| c == channel.key())
                })
            })
        })
    }

    fn photo_has_channel(&self, name: &str, channel: Channel) -> bool {
        self.scan.as_ref().is_some_and(|scan| {
            scan.photos.iter().any(|group| {
                group.photos.iter().any(|photo| {
                    photo.name == name && photo.channels.iter().any(|c| c == channel.key())
                })
            })
        })
    }

    fn first_clip_for_channel(&self, channel: Channel) -> Option<(String, String, String)> {
        let scan = self.scan.as_ref()?;
        for group in &scan.videos {
            for clip in &group.clips {
                if clip.channels.iter().any(|c| c == channel.key()) {
                    return Some((clip.name.clone(), clip.folder.clone(), clip.time.clone()));
                }
            }
        }
        None
    }

    fn first_photo_for_channel(&self, channel: Channel) -> Option<(String, String)> {
        let scan = self.scan.as_ref()?;
        for group in &scan.photos {
            for photo in &group.photos {
                if photo.channels.iter().any(|c| c == channel.key()) {
                    return Some((photo.name.clone(), photo.time.clone()));
                }
            }
        }
        None
    }

    fn channel_total_for_tab(&self) -> usize {
        let Some(scan) = &self.scan else {
            return 0;
        };
        let ch = self.channel.key();
        match self.tab {
            Tab::Videos => scan
                .videos
                .iter()
                .flat_map(|g| g.clips.iter())
                .filter(|clip| clip.channels.iter().any(|c| c == ch))
                .count(),
            Tab::Photos => scan
                .photos
                .iter()
                .flat_map(|g| g.photos.iter())
                .filter(|photo| photo.channels.iter().any(|c| c == ch))
                .count(),
        }
    }

    fn available_dates(&self) -> Vec<(String, usize)> {
        let Some(scan) = &self.scan else {
            return Vec::new();
        };
        let ch = self.channel.key();
        let mut out = Vec::new();
        match self.tab {
            Tab::Videos => {
                for group in &scan.videos {
                    let count = group
                        .clips
                        .iter()
                        .filter(|clip| {
                            clip.channels.iter().any(|c| c == ch)
                                && clip_matches_event_tlp(clip, self.event_only, self.tlp_filter)
                        })
                        .count();
                    if count > 0 {
                        out.push((group.date.clone(), count));
                    }
                }
            }
            Tab::Photos => {
                for group in &scan.photos {
                    let count = group
                        .photos
                        .iter()
                        .filter(|photo| photo.channels.iter().any(|c| c == ch))
                        .count();
                    if count > 0 {
                        out.push((group.date.clone(), count));
                    }
                }
            }
        }
        out
    }

    fn filters_active(&self) -> bool {
        match self.tab {
            Tab::Videos => {
                self.date_filter.is_some() || self.event_only || self.tlp_filter != TlpFilter::All
            }
            Tab::Photos => self.date_filter.is_some(),
        }
    }

    fn set_date_filter(&mut self, date: Option<String>) {
        self.date_filter = date;
        self.date_picker_open = false;
        self.rebuild_rows();
    }

    fn set_event_only(&mut self, on: bool) {
        self.event_only = on;
        self.date_picker_open = false;
        self.rebuild_rows();
    }

    fn set_tlp_filter(&mut self, filter: TlpFilter) {
        self.tlp_filter = filter;
        self.date_picker_open = false;
        self.rebuild_rows();
    }

    fn clear_filters(&mut self) {
        self.date_filter = None;
        self.event_only = false;
        self.tlp_filter = TlpFilter::All;
        self.date_picker_open = false;
        self.rebuild_rows();
    }

    fn open_root(&mut self, root: PathBuf) {
        match scan::scan_root(&root, None) {
            Ok(scan) => {
                self.root = Some(root);
                self.scan = Some(scan);
                self.notice = None;
                self.selected_video = None;
                self.selected_photo = None;
                self.selected_photo_time = None;
                self.player = None;
                self.fixes.clear();
                self.telemetry = None;
                self.last_duration = None;
                self.last_time = 0.0;
                self.last_state = 255;
                self.last_playing = false;
                self.last_seeking = false;
                self.photo_image = None;
                self.photo_ready = false;
                self.photo_error = None;
                self.map_follow = true;
                self.map_zoom = 16;
                self.tab = Tab::Videos;
                self.date_filter = None;
                self.date_picker_open = false;
                self.date_options.clear();
                self.event_only = false;
                self.tlp_filter = TlpFilter::All;
                self.visible_count = 0;
                self.channel_total = 0;
                self.resize_start_height = None;
                self.auto_select();
            }
            Err(err) => {
                self.notice = Some(err);
            }
        }
    }

    fn auto_select(&mut self) {
        if let Some((name, folder, time)) = self.first_clip_for_channel(self.channel) {
            self.tab = Tab::Videos;
            self.rebuild_rows();
            self.select_clip(name, folder, time);
        } else if let Some((name, time)) = self.first_photo_for_channel(self.channel) {
            self.tab = Tab::Photos;
            self.rebuild_rows();
            self.select_photo(name, time);
        } else {
            self.rebuild_rows();
        }
    }

    fn rebuild_rows(&mut self) {
        let available = self.available_dates();
        if let Some(selected) = &self.date_filter
            && !available.iter().any(|(date, _)| date == selected)
        {
            self.date_filter = None;
        }
        self.date_options = available;
        let total = self.channel_total_for_tab();
        let event_only = self.event_only;
        let tlp_filter = self.tlp_filter;
        let date_filter = self.date_filter.clone();
        let Some(scan) = &self.scan else {
            self.rows.clear();
            self.date_options.clear();
            self.visible_count = 0;
            self.channel_total = 0;
            return;
        };
        let ch = self.channel.key();
        let mut rows = Vec::new();
        let mut visible = 0usize;
        match self.tab {
            Tab::Videos => {
                for group in &scan.videos {
                    if date_filter
                        .as_deref()
                        .is_some_and(|date| date != group.date)
                    {
                        continue;
                    }
                    let clips: Vec<&scan::Clip> = group
                        .clips
                        .iter()
                        .filter(|clip| {
                            clip.channels.iter().any(|c| c == ch)
                                && clip_matches_event_tlp(clip, event_only, tlp_filter)
                        })
                        .collect();
                    if clips.is_empty() {
                        continue;
                    }
                    visible += clips.len();
                    rows.push(ListRow::Date {
                        label: date_label(&group.date),
                        count: clips.len(),
                    });
                    for clip in clips {
                        rows.push(ListRow::Clip {
                            name: clip.name.clone(),
                            folder: clip.folder.clone(),
                            time: clip.time.clone(),
                            event: clip.folder == "event",
                            ch1_only: clip.channels.len() == 1,
                        });
                    }
                }
            }
            Tab::Photos => {
                for group in &scan.photos {
                    if date_filter
                        .as_deref()
                        .is_some_and(|date| date != group.date)
                    {
                        continue;
                    }
                    let photos: Vec<&scan::Photo> = group
                        .photos
                        .iter()
                        .filter(|photo| photo.channels.iter().any(|c| c == ch))
                        .collect();
                    if photos.is_empty() {
                        continue;
                    }
                    visible += photos.len();
                    rows.push(ListRow::Date {
                        label: date_label(&group.date),
                        count: photos.len(),
                    });
                    for photo in photos {
                        rows.push(ListRow::Photo {
                            name: photo.name.clone(),
                            time: photo.time.clone(),
                        });
                    }
                }
            }
        }
        self.rows = rows;
        self.visible_count = visible;
        self.channel_total = total;
    }

    fn select_clip(&mut self, name: String, folder: String, time: String) {
        let channel = self.channel;
        self.selected_photo = None;
        if self.load_clip(&name, &folder, &time, channel, 0.0, false, None) {
            self.tab = Tab::Videos;
        }
    }

    fn navigate_to_clip(&mut self, clip: ClipRef) {
        let should_play = self.player.as_ref().is_some_and(|p| p.is_playing());
        self.selected_photo = None;
        self.fs_show_controls();
        if self.load_clip(
            &clip.name,
            &clip.folder,
            &clip.time,
            self.channel,
            0.0,
            should_play,
            None,
        ) {
            self.tab = Tab::Videos;
        }
    }

    fn prev_next_clips(&self) -> (Option<ClipRef>, Option<ClipRef>) {
        let clips: Vec<ClipRef> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                ListRow::Clip {
                    name, folder, time, ..
                } => Some(ClipRef {
                    name: name.clone(),
                    folder: folder.clone(),
                    time: time.clone(),
                }),
                _ => None,
            })
            .collect();
        if clips.is_empty() {
            return (None, None);
        }
        let position = self.selected_video.as_ref().and_then(|selected| {
            clips
                .iter()
                .position(|clip| clip.name == selected.name && clip.folder == selected.folder)
        });
        match position {
            Some(i) => (
                i.checked_sub(1).map(|j| clips[j].clone()),
                if i + 1 < clips.len() {
                    Some(clips[i + 1].clone())
                } else {
                    None
                },
            ),
            None => (clips.last().cloned(), clips.first().cloned()),
        }
    }

    fn max_video_height(&self) -> f32 {
        (self.window_h.get() - 310.0).max(MIN_VIDEO_H)
    }

    /// Width of the center column: window minus body padding, sidebar, right pane and both gaps.
    fn center_width(&self) -> f32 {
        (self.window_w.get() - 2.0 * BODY_PAD - SIDEBAR_W - 2.0 * BODY_GAP - RIGHT_W).max(0.0)
    }

    /// Default video height that keeps the container at 16:9 (no letterbox bars).
    fn auto_video_height(&self) -> f32 {
        (self.center_width() * 9.0 / 16.0).clamp(MIN_VIDEO_H, self.max_video_height())
    }

    fn effective_video_height(&self) -> f32 {
        match self.video_height {
            Some(height) => height.clamp(MIN_VIDEO_H, self.max_video_height()),
            None => self.auto_video_height(),
        }
    }

    fn set_video_height_clamped(&mut self, height: f32) {
        self.video_height = Some(height.clamp(MIN_VIDEO_H, self.max_video_height()));
    }

    fn reset_video_height(&mut self) {
        self.resize_start_height = None;
        self.video_height = None;
    }

    fn fs_show_controls(&mut self) {
        self.fs_controls_visible = true;
        self.fs_deadline = None;
        self.fs_touch_pending = true;
    }

    fn enter_fullscreen(&mut self, tx: &mut Tx) {
        self.fs_controls_visible = true;
        self.fs_deadline = None;
        self.fs_touch_pending = false;
        tx.set_full_screen(true);
    }

    fn exit_fullscreen(&mut self, tx: &mut Tx) {
        self.fs_controls_visible = true;
        self.fs_deadline = None;
        self.fs_touch_pending = false;
        tx.set_full_screen(false);
    }

    /// Loads a clip on `channel`, keeping `start_time` and play state when switching channels.
    #[allow(clippy::too_many_arguments)]
    fn load_clip(
        &mut self,
        name: &str,
        folder: &str,
        time: &str,
        channel: Channel,
        start_time: f64,
        should_play: bool,
        initial_duration: Option<f64>,
    ) -> bool {
        let Some(root) = self.root.clone() else {
            return false;
        };
        let (video_path, nmea_path) = scan::clip_paths(&root, folder, channel.key(), name);
        if !video_path.is_file() {
            self.notice = Some(format!(
                "{name} is not available on the {} camera ({}).",
                channel.short(),
                channel.key().to_uppercase()
            ));
            return false;
        }
        let player = Player::new(crate::mpegts::playback_source(
            &video_path,
            self.preview_quality.uses_substream(),
        ));
        player.set_muted(false);
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        if start_time > 0.0 {
            player.seek(start_time);
        }
        if should_play {
            player.play();
        }
        self.fixes = match &nmea_path {
            Some(path) => nmea::parse_file(path).unwrap_or_default(),
            None => Vec::new(),
        };
        self.photo_image = None;
        self.photo_ready = false;
        self.photo_error = None;
        self.selected_photo = None;
        self.player = Some(player);
        self.selected_video = Some(ClipRef {
            name: name.to_string(),
            folder: folder.to_string(),
            time: time.to_string(),
        });
        self.notice = None;
        self.last_duration = None;
        self.last_time = start_time;
        self.last_state = 255;
        self.last_playing = should_play;
        self.last_seeking = false;
        self.telemetry = match initial_duration {
            Some(dur) if !self.fixes.is_empty() => nmea::position_at(&self.fixes, start_time, dur),
            _ if !self.fixes.is_empty() => self.fixes.first().cloned(),
            _ => None,
        };
        self.map_follow = true;
        self.map_zoom = 16;
        if let Some(fix) = &self.telemetry {
            self.map_center = (fix.lat, fix.lon);
        } else if let Some(first) = self.fixes.first() {
            self.map_center = (first.lat, first.lon);
        }
        self.map_dirty = true;
        self.trim_request = true;
        true
    }

    fn select_photo(&mut self, name: String, time: String) {
        self.selected_photo_time = Some(time);
        let _ = self.load_photo(&name);
    }

    fn load_photo(&mut self, name: &str) -> bool {
        let Some(root) = self.root.clone() else {
            return false;
        };
        if !self.photo_has_channel(name, self.channel) {
            self.notice = Some(format!(
                "{name} is not available on the {} camera ({}).",
                self.channel.short(),
                self.channel.key().to_uppercase()
            ));
            return false;
        }
        let path = scan::photo_path(&root, self.channel.key(), name);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.notice = Some(format!("cannot read {}: {err}", path.display()));
                return false;
            }
        };
        let Some(cache) = &self.image_cache else {
            self.notice = Some("Image viewer is not ready yet.".to_string());
            return false;
        };
        // Photos are shown in the center pane; decoding straight to a display-sized raster
        // avoids keeping a full 2560x1440 RGBA buffer plus its mip chain in memory.
        let image = cache.load_scaled(bytes, 1280.0, 1.0);
        self.photo_image = Some(image);
        self.photo_ready = false;
        self.photo_error = None;
        self.selected_photo = Some(name.to_string());
        self.notice = None;
        true
    }

    fn set_channel(&mut self, channel: Channel) {
        if channel == self.channel {
            return;
        }
        self.fs_show_controls();
        if self.tab == Tab::Videos {
            if let Some(clip) = self.selected_video.clone() {
                if !self.clip_has_channel(&clip.name, &clip.folder, channel) {
                    self.notice = Some(format!(
                        "{} is not available on the {} camera ({}).",
                        clip.name,
                        channel.short(),
                        channel.key().to_uppercase()
                    ));
                    return;
                }
                let (was_playing, time, duration) = match &self.player {
                    Some(player) => (
                        player.is_playing(),
                        player.time(),
                        player
                            .duration()
                            .filter(|d| *d > 0.0)
                            .or(self.last_duration),
                    ),
                    None => (false, 0.0, self.last_duration),
                };
                if self.load_clip(
                    &clip.name,
                    &clip.folder,
                    &clip.time,
                    channel,
                    time,
                    was_playing,
                    duration,
                ) {
                    self.channel = channel;
                    self.rebuild_rows();
                }
            } else {
                self.channel = channel;
                self.rebuild_rows();
            }
        } else if let Some(name) = self.selected_photo.clone() {
            if !self.photo_has_channel(&name, channel) {
                self.notice = Some(format!(
                    "{name} is not available on the {} camera ({}).",
                    channel.short(),
                    channel.key().to_uppercase()
                ));
                return;
            }
            self.channel = channel;
            self.rebuild_rows();
            let _ = self.load_photo(&name);
        } else {
            self.channel = channel;
            self.rebuild_rows();
        }
    }

    fn reload_players(&mut self) {
        if self.tab == Tab::Videos
            && self.player.is_some()
            && let Some(clip) = self.selected_video.clone()
        {
            let (was_playing, time, duration) = match &self.player {
                Some(player) => (
                    player.is_playing(),
                    player.time(),
                    player
                        .duration()
                        .filter(|d| *d > 0.0)
                        .or(self.last_duration),
                ),
                None => (false, self.last_time, self.last_duration),
            };
            let _ = self.load_clip(
                &clip.name,
                &clip.folder,
                &clip.time,
                self.channel,
                time,
                was_playing,
                duration,
            );
        }
        if self.export_open
            && let Some(source) = self.export_source.clone()
            && self.export_player.is_some()
        {
            let (was_playing, time) = match &self.export_player {
                Some(player) => (player.is_playing(), player.time()),
                None => (false, self.export_time),
            };
            let time = if time > 0.0 { time } else { self.export_time };
            let player = Player::new(crate::mpegts::playback_source(
                &source,
                self.preview_quality.uses_substream(),
            ));
            player.set_muted(false);
            if let Some(waker) = &self.waker {
                player.set_waker(waker.clone());
            }
            if time > 0.0 {
                player.seek(time);
            }
            if was_playing {
                player.play();
            }
            self.export_player = Some(player);
            self.export_time = time;
            self.export_playing = was_playing;
            self.export_state_key = 255;
            self.export_loop_guard = false;
        }
    }

    fn set_preview_quality(&mut self, quality: PreviewQuality) {
        if quality == self.preview_quality {
            return;
        }
        self.preview_quality = quality;
        self.reload_players();
    }

    fn toggle_hardware_hevc(&mut self) {
        self.settings.hardware_hevc = !self.settings.hardware_hevc;
        let _ = crate::settings::save(&self.settings);
        crate::gst::set_hardware_hevc(self.settings.hardware_hevc);
        if self.preview_quality == PreviewQuality::Main {
            self.reload_players();
        }
    }

    fn open_settings(&mut self, tx: &mut Tx) {
        if self.settings_open {
            tx.focus_window(SETTINGS_WINDOW_KEY);
            return;
        }
        self.settings_open = true;
        let spec = SharedWindowSpec::new(
            SETTINGS_WINDOW_KEY,
            "Settings",
            (480.0, 240.0),
            settings_view,
        )
        .min_size((420.0, 220.0))
        .on_key(settings_on_key)
        .on_close(|s: &mut State, _: &mut Tx| s.settings_open = false);
        let _ = tx.open_shared_window(spec);
    }

    fn switch_tab(&mut self, tab: Tab) {
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        self.notice = None;
        self.date_picker_open = false;
        if tab == Tab::Photos {
            if let Some(player) = &self.player {
                player.pause();
            }
            if let Some(name) = self.selected_photo.clone() {
                if self.photo_image.is_none() {
                    let _ = self.load_photo(&name);
                }
            } else if let Some((name, time)) = self.first_photo_for_channel(self.channel) {
                self.selected_photo_time = Some(time);
                let _ = self.load_photo(&name);
            }
        } else {
            self.photo_image = None;
            self.photo_ready = false;
            self.photo_error = None;
        }
        self.rebuild_rows();
    }

    fn toggle_usb_panel(&mut self) {
        self.usb_panel = !self.usb_panel;
        if self.usb_panel {
            match devices::system_removable() {
                Ok(found) => self.devices = found,
                Err(err) => {
                    self.devices.clear();
                    self.notice = Some(err);
                }
            }
        }
    }

    fn open_about(&mut self, tx: &mut Tx) {
        if self.about_open {
            tx.focus_window(ABOUT_WINDOW_KEY);
            return;
        }
        self.about_open = true;
        let spec = SharedWindowSpec::new(
            ABOUT_WINDOW_KEY,
            "About Dashcam Player",
            (420.0, 560.0),
            about_view,
        )
        .min_size((400.0, 560.0))
        .on_key(about_on_key)
        .on_close(|s: &mut State, _: &mut Tx| s.about_open = false);
        let _ = tx.open_shared_window(spec);
    }

    fn open_export_window(&mut self, tx: &mut Tx) {
        if self.export_open {
            tx.focus_window(EXPORT_CLIP_WINDOW_KEY);
            return;
        }
        let Some(root) = self.root.clone() else {
            self.notice = Some("Choose a Pelsee card folder first.".to_string());
            return;
        };
        let Some(clip) = self.selected_video.clone() else {
            self.notice = Some("Select a video clip first.".to_string());
            return;
        };
        let (video_path, _) = scan::clip_paths(&root, &clip.folder, self.channel.key(), &clip.name);
        if !video_path.is_file() {
            self.notice = Some(format!("Cannot clip {}: video file not found.", clip.name));
            return;
        }
        if let Some(player) = &self.player {
            player.pause();
        }
        let player = Player::new(crate::mpegts::playback_source(
            &video_path,
            self.preview_quality.uses_substream(),
        ));
        player.set_muted(false);
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        self.export_open = true;
        self.export_source = Some(video_path);
        self.export_title = clip.name.clone();
        self.export_player = Some(player);
        self.export_duration = None;
        self.export_time = 0.0;
        self.export_playing = false;
        self.export_state_key = 255;
        self.export_start = 0.0;
        self.export_end = 0.0;
        self.export_drag = None;
        self.export_loop_guard = false;
        self.export_name = TextEdit::new(format!("{}-clip", clip.name));
        self.export_format = ExportFormat::Mp4;
        self.export_resolution = ExportResolution::Original;
        self.export_folder = Some(default_export_folder());
        self.export_job = None;
        self.export_progress = 0.0;
        self.export_notice = None;
        self.export_notice_is_error = false;
        self.export_blur_enabled = false;
        self.export_blur_strength = 50.0;
        self.export_blur_rect = export_clip::BlurRect::DEFAULT;
        self.export_blur_drag = None;
        self.export_blur_grab = (0.0, 0.0);
        let title = format!("Export clip — {}", clip.name);
        let spec =
            SharedWindowSpec::new(EXPORT_CLIP_WINDOW_KEY, title, (1120.0, 760.0), export_view)
                .min_size((980.0, 700.0))
                .poll(export_poll)
                .on_key(export_on_key)
                .on_close(|s: &mut State, _: &mut Tx| s.close_export_window());
        let _ = tx.open_shared_window(spec);
    }

    fn close_export_window(&mut self) {
        self.export_open = false;
        self.export_player = None;
        self.export_drag = None;
        self.export_blur_drag = None;
        self.export_job = None;
        self.export_progress = 0.0;
    }

    fn export_pick_folder(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose export folder".to_string(),
            directory: self.export_folder.clone(),
            confirm_label: Some("Select".to_string()),
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => s.export_folder = Some(path),
            Ok(None) => {}
            Err(err) => {
                s.export_notice = Some(format!("Could not open the folder dialog: {err}"));
                s.export_notice_is_error = true;
            }
        });
    }

    fn export_toggle_play(&mut self, tx: &mut Tx) {
        let Some(player) = self.export_player.clone() else {
            return;
        };
        if player.is_playing() {
            player.pause();
        } else {
            let duration = self.export_duration.unwrap_or(0.0);
            let end = if self.export_end > self.export_start + 0.05 {
                self.export_end
            } else {
                duration
            };
            if end > self.export_start + 0.05
                && (self.export_time < self.export_start || self.export_time >= end - 0.02)
            {
                player.seek(self.export_start);
                self.export_time = self.export_start;
            }
            self.export_loop_guard = false;
            player.play();
        }
        tx.wake_after(Duration::from_millis(33));
    }

    fn export_seek_by(&mut self, delta: f64, tx: &mut Tx) {
        let Some(player) = self.export_player.clone() else {
            return;
        };
        let duration = self.export_duration.unwrap_or(0.0);
        if duration <= 0.0 {
            return;
        }
        let target = (self.export_time + delta).clamp(0.0, duration);
        player.seek(target);
        self.export_time = target;
        self.export_loop_guard = false;
        tx.wake_after(Duration::from_millis(33));
    }

    fn export_set_start_here(&mut self) {
        let duration = self.export_duration.unwrap_or(0.0);
        if duration <= 0.0 {
            return;
        }
        let end = if self.export_end > 0.0 {
            self.export_end
        } else {
            duration
        };
        self.export_start = self.export_time.clamp(0.0, (end - MIN_EXPORT_SEC).max(0.0));
    }

    fn export_set_end_here(&mut self) {
        let duration = self.export_duration.unwrap_or(0.0);
        if duration <= 0.0 {
            return;
        }
        let min_end = (self.export_start + MIN_EXPORT_SEC).min(duration);
        self.export_end = self.export_time.clamp(min_end, duration);
    }

    fn export_reset_range(&mut self) {
        if let Some(duration) = self.export_duration {
            self.export_start = 0.0;
            self.export_end = duration;
            self.export_loop_guard = false;
        }
    }

    fn export_fail(&mut self, message: impl Into<String>) {
        self.export_notice = Some(message.into());
        self.export_notice_is_error = true;
    }

    fn start_export(&mut self, tx: &mut Tx) {
        if self.export_job.is_some() {
            return;
        }
        let Some(source) = self.export_source.clone() else {
            self.export_fail("No video source.");
            return;
        };
        let Some(duration) = self.export_duration.filter(|d| *d > 0.0) else {
            self.export_fail("Video is still loading.");
            return;
        };
        let Some(folder) = self.export_folder.clone() else {
            self.export_fail("Choose an export folder.");
            return;
        };
        if self.export_end <= self.export_start + 0.05 {
            self.export_fail("The clip range is too short.");
            return;
        }
        let format = self.export_format;
        let resolution = self.export_resolution;
        let output = match export_clip::export_path(&folder, &self.export_name.text, format) {
            Ok(path) => path,
            Err(err) => {
                self.export_fail(err);
                return;
            }
        };
        let end = self.export_end.min(duration);
        let blur = self
            .export_blur_enabled
            .then(|| self.export_blur_rect.clamped(0.01));
        let request = export_clip::ExportRequest {
            input: &source,
            output: &output,
            start: self.export_start,
            end,
            format,
            resolution,
            blur,
            blur_strength: self.export_blur_strength,
        };
        let args = export_clip::ffmpeg_args(&request);
        let job = export_clip::spawn_export(args, output, end - self.export_start);
        self.export_job = Some(job);
        self.export_progress = 0.0;
        self.export_notice = None;
        self.export_notice_is_error = false;
        tx.wake_after(Duration::from_millis(100));
    }

    fn pick_folder(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Choose a Pelsee dashcam folder".to_string(),
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut State, result, _tx| match result {
            Ok(Some(path)) => s.open_root(path),
            Ok(None) => {}
            Err(err) => s.notice = Some(format!("Could not open the folder dialog: {err}")),
        });
    }

    fn toggle_play(&mut self) {
        self.fs_show_controls();
        if let Some(player) = &self.player {
            if player.is_playing() {
                player.pause();
            } else {
                player.play();
            }
        }
    }

    fn preview_time(&mut self, time: f64) {
        self.fs_show_controls();
        self.last_time = time;
        let duration = self.current_duration();
        if duration > 0.0 && !self.fixes.is_empty() {
            self.telemetry = nmea::position_at(&self.fixes, time, duration);
            if self.map_follow
                && let Some(fix) = &self.telemetry
            {
                self.map_center = (fix.lat, fix.lon);
            }
            self.map_dirty = true;
        }
    }

    fn zoom_map(&mut self, delta: i8) {
        let next = (i16::from(self.map_zoom) + i16::from(delta))
            .clamp(i16::from(MIN_ZOOM), i16::from(MAX_ZOOM));
        self.map_zoom = next as u8;
        self.map_dirty = true;
    }

    fn center_map(&mut self) {
        self.map_follow = true;
        if let Some(fix) = &self.telemetry {
            self.map_center = (fix.lat, fix.lon);
        } else if let Some(first) = self.fixes.first() {
            self.map_center = (first.lat, first.lon);
        }
        self.map_dirty = true;
    }

    fn pan_map(&mut self, dx: f32, dy: f32) {
        if self.fixes.is_empty() {
            return;
        }
        let zoom = self.map_zoom;
        let (cx, cy) = map::latlon_to_world(self.map_center.0, self.map_center.1, zoom);
        let (lat, lon) = map::world_to_latlon(cx - f64::from(dx), cy - f64::from(dy), zoom);
        self.map_center = (lat.clamp(-85.0, 85.0), lon.clamp(-180.0, 180.0));
        self.map_follow = false;
        self.map_dirty = true;
    }

    fn render_map(&mut self) {
        self.map_dirty = false;
        if self.fixes.is_empty() {
            return;
        }
        let track: Vec<(f64, f64)> = self.fixes.iter().map(|f| (f.lat, f.lon)).collect();
        let current = self.telemetry.as_ref().map(|f| (f.lat, f.lon));
        let view = MapView {
            width: MAP_PIX_W,
            height: MAP_PIX_H,
            zoom: self.map_zoom,
            center_lat: self.map_center.0,
            center_lon: self.map_center.1,
            track: &track,
            current,
        };
        let buf = map::render_map(&self.map_shared, self.waker.clone(), &view);
        self.map_pixels.set(MAP_PIX_W, MAP_PIX_H, buf);
    }

    fn init_runtime(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.image_cache = Some(ImageCache::new(waker.clone()));
        if let Some(player) = &self.player {
            player.set_waker(waker.clone());
        }
    }
}

fn setup(s: &mut State, waker: Waker) {
    s.init_runtime(waker);
}

fn fixes_differ(a: Option<&Fix>, b: Option<&Fix>) -> bool {
    match (a, b) {
        (None, None) => false,
        (Some(x), Some(y)) => x != y,
        _ => true,
    }
}

fn poll(s: &mut State, t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut wake_more = false;
    if let Some(player) = s.player.clone() {
        let state = player.state();
        let state_key = match &state {
            PlayerState::Loading => 0u8,
            PlayerState::Ready => 1,
            PlayerState::Playing => 2,
            PlayerState::Ended => 3,
            PlayerState::Failed(_) => 4,
            _ => 5,
        };
        let playing = player.is_playing();
        let seeking = player.is_seeking();
        let time = player.time();
        let duration = player.duration().filter(|d| *d > 0.0);
        let mut duration_changed = false;
        if let Some(d) = duration
            && s.last_duration.is_none_or(|old| (old - d).abs() > 1e-6)
        {
            s.last_duration = Some(d);
            duration_changed = true;
            changed = true;
        }
        let state_changed = state_key != s.last_state;
        let play_changed = playing != s.last_playing || seeking != s.last_seeking;
        let time_changed = (time - s.last_time).abs() > 1e-4;
        if state_changed || play_changed || time_changed || duration_changed {
            s.last_state = state_key;
            s.last_playing = playing;
            s.last_seeking = seeking;
            s.last_time = time;
            changed = true;
            if (state_changed || time_changed || duration_changed || play_changed)
                && !s.fixes.is_empty()
                && let Some(d) = s.last_duration
            {
                let new_tele = nmea::position_at(&s.fixes, time, d);
                if fixes_differ(s.telemetry.as_ref(), new_tele.as_ref()) {
                    if s.map_follow
                        && let Some(fix) = &new_tele
                    {
                        s.map_center = (fix.lat, fix.lon);
                    }
                    s.telemetry = new_tele;
                    s.map_dirty = true;
                }
            }
        }
        if playing || seeking || state_key == 0 {
            wake_more = true;
        }
    }
    if wake_more {
        tx.wake_after(PLAYBACK_POLL);
    }
    if !s.fullscreen_live.get() {
        let was_overlay = !s.fs_controls_visible || s.fs_deadline.is_some();
        s.fs_touch_pending = false;
        s.fs_controls_visible = true;
        s.fs_deadline = None;
        if was_overlay {
            changed = true;
        }
    } else {
        let playing = s.player.as_ref().is_some_and(|p| p.is_playing());
        if s.fs_touch_pending {
            s.fs_touch_pending = false;
            s.fs_controls_visible = true;
            s.fs_deadline = None;
            changed = true;
        }
        if !playing {
            if !s.fs_controls_visible || s.fs_deadline.is_some() {
                s.fs_controls_visible = true;
                s.fs_deadline = None;
                changed = true;
            }
        } else if s.fs_controls_visible {
            match s.fs_deadline {
                None => s.fs_deadline = Some(t + FS_CONTROLS_TIMEOUT),
                Some(deadline) if t >= deadline => {
                    s.fs_controls_visible = false;
                    s.fs_deadline = None;
                    changed = true;
                }
                _ => {}
            }
        }
    }
    if let Some(image) = &s.photo_image {
        let ready = image.is_ready();
        if ready != s.photo_ready {
            s.photo_ready = ready;
            changed = true;
            if ready {
                s.photo_error = image
                    .error()
                    .map(|err| format!("Could not decode photo: {err:?}"));
            }
        }
    }
    if s.map_shared.take_dirty() {
        s.map_dirty = true;
        changed = true;
    }
    let offline = s.map_shared.is_offline();
    if offline != s.map_offline {
        s.map_offline = offline;
        changed = true;
    }
    if s.map_dirty {
        s.render_map();
        changed = true;
    }
    if s.trim_request {
        s.trim_request = false;
        let playing = s.player.as_ref().is_some_and(|p| p.is_playing());
        if !playing {
            s.trim_at = Some(t + 3.6);
            tx.wake_after(Duration::from_millis(3600));
        }
    }
    if let Some(at) = s.trim_at
        && t >= at
    {
        s.trim_at = None;
        crate::trim_allocator();
    }
    changed
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let fullscreen = s.fullscreen_live.get();
    match &event.key {
        Key::Function(11) => {
            if fullscreen {
                s.exit_fullscreen(tx);
            } else {
                s.enter_fullscreen(tx);
            }
            return true;
        }
        Key::Escape if fullscreen => {
            s.exit_fullscreen(tx);
            return true;
        }
        _ => {}
    }
    let Some(player) = s.player.clone() else {
        return false;
    };
    match &event.key {
        Key::Text(t) if t == " " => {
            s.toggle_play();
            tx.wake_after(Duration::from_millis(33));
            true
        }
        Key::Left => {
            let target = (player.time() - 5.0).max(0.0);
            player.seek(target);
            s.preview_time(target);
            tx.wake_after(Duration::from_millis(33));
            true
        }
        Key::Right => {
            let duration = s.current_duration();
            if duration <= 0.0 {
                return false;
            }
            let target = (player.time() + 5.0).min(duration);
            player.seek(target);
            s.preview_time(target);
            tx.wake_after(Duration::from_millis(33));
            true
        }
        Key::Text(t) if t == "m" => {
            player.set_muted(!player.muted());
            true
        }
        Key::Text(t) if t == "1" => {
            s.set_channel(Channel::Ch1);
            true
        }
        Key::Text(t) if t == "2" => {
            s.set_channel(Channel::Ch2);
            true
        }
        _ => false,
    }
}

// ---------- view helpers ----------

fn button(
    key: impl Into<String>,
    label: impl Into<String>,
    active: bool,
    t: &Theme,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let key: String = key.into();
    let label = label.into();
    let fill = if active {
        tok::accent(0, true)
    } else {
        t.control_track
    };
    let hover = if active {
        tok::accent(0, true)
    } else {
        t.control_off
    };
    el().key(key)
        .role("button")
        .label(label.clone())
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(fill)
        .hover_fill(hover)
        .on_press(on_press)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if active { Color::WHITE } else { t.text }),
        )
}

fn small_button(
    key: impl Into<String>,
    label: impl Into<String>,
    t: &Theme,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let key: String = key.into();
    let label = label.into();
    el().key(key)
        .role("button")
        .label(label.clone())
        .px(8.0)
        .py(3.0)
        .radius(5.0)
        .fill(t.control_track)
        .hover_fill(t.control_off)
        .on_press(on_press)
        .child(text(label).font(type_::LABEL).color(t.text))
}

fn toggle_switch(
    key: impl Into<String>,
    label: &'static str,
    on: bool,
    t: &Theme,
    on_toggle: impl Fn(&mut State) + 'static,
) -> El {
    let key: String = key.into();
    let knob = el()
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(t.knob)
        .absolute(if on { 20.0 } else { 2.0 }, 2.0);
    el().key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(40.0, 22.0)
        .radius(11.0)
        .fill(if on {
            tok::accent(0, true)
        } else {
            t.control_off
        })
        .hover_fill(if on { tok::accent(0, true) } else { t.hover })
        .on_press(move |s: &mut State, _tx: &mut Tx| on_toggle(s))
        .child(knob)
}

fn toolbar(s: &State, t: &Theme) -> El {
    let mut path_el = row().gap(8.0).center_y();
    if let Some(root) = s.root_path() {
        path_el = path_el
            .child(text("Source:").font(type_::LABEL).color(t.text_secondary))
            .child(
                text(root.display().to_string())
                    .font(type_::LABEL)
                    .color(t.text_secondary)
                    .max_lines(1)
                    .truncate()
                    .max_w(340.0),
            );
    } else {
        path_el = path_el.child(
            text("No source selected")
                .font(type_::LABEL)
                .color(t.text_secondary),
        );
    }
    row()
        .key("toolbar")
        .w_full()
        .h(48.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .fill(t.card)
        .child(
            el().key("app-icon")
                .size(28.0, 28.0)
                .pixels_fit(&s.app_icon, SurfaceFit::Fit),
        )
        .child(text("Dashcam Player").font(type_::TITLE).color(t.text))
        .child(path_el)
        .child(el().grow(1.0))
        .child(button(
            "toolbar-usb",
            "USB device",
            s.usb_panel,
            t,
            |s, _| s.toggle_usb_panel(),
        ))
        .child(button("toolbar-folder", "Folder…", false, t, |s, tx| {
            s.pick_folder(tx)
        }))
        .child(button(
            "tab-videos",
            "Videos",
            s.tab == Tab::Videos,
            t,
            |s, _| s.switch_tab(Tab::Videos),
        ))
        .child(button(
            "tab-photos",
            "Photos",
            s.tab == Tab::Photos,
            t,
            |s, _| s.switch_tab(Tab::Photos),
        ))
        .child(button("toolbar-settings", "Settings", false, t, |s, tx| {
            s.open_settings(tx)
        }))
        .child(button("toolbar-about", "About", false, t, |s, tx| {
            s.open_about(tx)
        }))
}

fn usb_bar(s: &State, t: &Theme) -> El {
    let mut bar = row()
        .key("usb-bar")
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(t.bg)
        .child(
            text("Mounted removable drives:")
                .font(type_::LABEL)
                .color(t.text_secondary),
        );
    if s.devices.is_empty() {
        bar = bar.child(
            text("No USB drive found")
                .font(type_::LABEL)
                .color(t.text_secondary),
        );
    } else {
        for device in &s.devices {
            let label = format!("{}  ({})", device.mount, device.source);
            let mount = device.mount.clone();
            bar = bar.child(button(
                format!("usb-{}", device.mount),
                label,
                false,
                t,
                move |s, _| s.open_root(PathBuf::from(mount.clone())),
            ));
        }
    }
    bar
}

fn notice_bar(s: &State, t: &Theme) -> El {
    let Some(notice) = &s.notice else {
        return el();
    };
    row()
        .key("notice-bar")
        .w_full()
        .px(14.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .fill(t.card)
        .child(
            text(notice.clone())
                .font(type_::LABEL)
                .color(tok::accent(3, true))
                .grow(1.0)
                .max_lines(2),
        )
        .child(small_button("notice-dismiss", "Dismiss", t, |s, _| {
            s.notice = None;
        }))
}

fn empty_state(s: &State, t: &Theme) -> El {
    let mut card = col()
        .key("empty-state")
        .grow(1.0)
        .w_full()
        .center()
        .gap(14.0)
        .child(
            text("Select a dashcam source")
                .font(type_::TITLE)
                .color(t.text),
        )
        .child(
            text(
                "Choose a mounted USB drive or pick a folder containing Normal/ and Event/ clips.",
            )
            .font(type_::BODY)
            .color(t.text_secondary),
        )
        .child(
            row()
                .gap(10.0)
                .child(button("empty-usb", "USB device", s.usb_panel, t, |s, _| {
                    s.toggle_usb_panel()
                }))
                .child(button("empty-folder", "Folder…", false, t, |s, tx| {
                    s.pick_folder(tx)
                })),
        );
    if s.usb_panel {
        if s.devices.is_empty() {
            card = card.child(
                text("No USB drive found")
                    .font(type_::LABEL)
                    .color(t.text_secondary),
            );
        } else {
            let mut list = col().gap(6.0).items_center();
            for device in &s.devices {
                let mount = device.mount.clone();
                list = list.child(button(
                    format!("empty-usb-{}", device.mount),
                    format!("{}  ({})", device.mount, device.source),
                    false,
                    t,
                    move |s, _| s.open_root(PathBuf::from(mount.clone())),
                ));
            }
            card = card.child(list);
        }
    }
    card
}

fn list_row(s: &State, index: usize) -> El {
    let t = tok::theme(true);
    let t = &t;
    let Some(row_data) = s.rows.get(index) else {
        return el();
    };
    match row_data {
        ListRow::Date { label, count } => row()
            .h(ROW_H)
            .w_full()
            .px(8.0)
            .gap(6.0)
            .center_y()
            .fill(t.card)
            .radius(6.0)
            .child(
                text(label.clone())
                    .font(type_::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                text(format!("({})", format_int_with_commas(*count)))
                    .font(type_::SECTION)
                    .color(t.text_secondary),
            ),
        ListRow::Clip {
            name,
            folder,
            time,
            event,
            ch1_only,
        } => {
            let selected = s
                .selected_video
                .as_ref()
                .is_some_and(|clip| clip.name == *name && clip.folder == *folder);
            let (name2, folder2, time2) = (name.clone(), folder.clone(), time.clone());
            let mut item = row()
                .h(ROW_H)
                .w_full()
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(if selected {
                    tok::accent(0, true).alpha(0.25)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(t.hover)
                .on_press(move |s: &mut State| {
                    s.select_clip(name2.clone(), folder2.clone(), time2.clone())
                })
                .child(
                    text(time.clone())
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                )
                .child(
                    text(name.clone())
                        .font(type_::LABEL)
                        .color(t.text)
                        .grow(1.0)
                        .max_lines(1)
                        .truncate(),
                );
            if *event {
                item = item.child(
                    text("EVENT")
                        .font(type_::SECTION)
                        .color(tok::accent(3, true)),
                );
            }
            if *ch1_only {
                item = item.child(
                    text("FRONT ONLY")
                        .font(type_::SECTION)
                        .color(t.text_secondary),
                );
            }
            item
        }
        ListRow::Photo { name, time } => {
            let selected = s.selected_photo.as_deref() == Some(name.as_str());
            let (name2, time2) = (name.clone(), time.clone());
            row()
                .h(ROW_H)
                .w_full()
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(if selected {
                    tok::accent(0, true).alpha(0.25)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(t.hover)
                .on_press(move |s: &mut State| s.select_photo(name2.clone(), time2.clone()))
                .child(
                    text(time.clone())
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                )
                .child(
                    text(name.clone())
                        .font(type_::LABEL)
                        .color(t.text)
                        .grow(1.0)
                        .max_lines(1)
                        .truncate(),
                )
        }
    }
}

fn channel_switch(s: &State, t: &Theme, prefix: &'static str) -> El {
    row()
        .gap(4.0)
        .child(button(
            format!("{prefix}-ch1"),
            Channel::Ch1.button_label(),
            s.channel == Channel::Ch1,
            t,
            |s, _| s.set_channel(Channel::Ch1),
        ))
        .child(button(
            format!("{prefix}-ch2"),
            Channel::Ch2.button_label(),
            s.channel == Channel::Ch2,
            t,
            |s, _| s.set_channel(Channel::Ch2),
        ))
}

fn preview_quality_switch(s: &State, t: &Theme, prefix: &'static str) -> El {
    row()
        .key(format!("{prefix}-quality"))
        .gap(4.0)
        .center_y()
        .child(
            text("Preview:")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
        .child(segment_button(
            format!("{prefix}-540p"),
            "540p (fast)",
            s.preview_quality == PreviewQuality::Substream,
            t,
            |s, _| s.set_preview_quality(PreviewQuality::Substream),
        ))
        .child(segment_button(
            format!("{prefix}-full"),
            "Full",
            s.preview_quality == PreviewQuality::Main,
            t,
            |s, _| s.set_preview_quality(PreviewQuality::Main),
        ))
}

fn segment_button(
    key: String,
    label: &'static str,
    active: bool,
    t: &Theme,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .px(8.0)
        .py(4.0)
        .radius(5.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            t.control_track
        })
        .hover_fill(if active {
            tok::accent(0, true)
        } else {
            t.control_off
        })
        .on_press(on_press)
        .child(
            text(label)
                .font(type_::LABEL)
                .color(if active { Color::WHITE } else { t.text }),
        )
}

fn filter_option(
    key: String,
    label: String,
    count: usize,
    selected: bool,
    t: &Theme,
    on_press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(format!("{label} ({count})"))
        .w_full()
        .px(8.0)
        .py(5.0)
        .radius(5.0)
        .fill(if selected {
            tok::accent(0, true).alpha(0.25)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(t.hover)
        .on_press(on_press)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text(label).font(type_::LABEL).color(t.text))
                .child(
                    text(count.to_string())
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                ),
        )
}

fn date_selector(s: &State, t: &Theme) -> El {
    let label = match &s.date_filter {
        Some(date) => format!("Date: {}", date_label(date)),
        None => "All dates".to_string(),
    };
    let active = s.date_filter.is_some();
    let mut box_el = col().key("date-selector").w_full().gap(4.0).child(
        el().key("date-toggle")
            .role("button")
            .label(label.clone())
            .w_full()
            .px(10.0)
            .py(6.0)
            .radius(6.0)
            .fill(if active {
                tok::accent(0, true).alpha(0.25)
            } else {
                t.control_track
            })
            .hover_fill(t.control_off)
            .on_press(|s: &mut State| {
                s.date_picker_open = !s.date_picker_open;
            })
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(text(label).font(type_::LABEL).color(t.text))
                    .child(
                        text(if s.date_picker_open { "▴" } else { "▾" })
                            .font(type_::SECTION)
                            .color(t.text_secondary),
                    ),
            ),
    );
    if s.date_picker_open {
        let options = s.date_options.clone();
        let all_count: usize = options.iter().map(|(_, count)| *count).sum();
        let mut panel = col()
            .key("date-options")
            .w_full()
            .max_h(190.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .gap(2.0)
            .px(4.0)
            .py(4.0)
            .radius(6.0)
            .fill(t.bg)
            .border(1.0, t.card_border)
            .child(filter_option(
                "date-option-all".to_string(),
                "All dates".to_string(),
                all_count,
                s.date_filter.is_none(),
                t,
                |s, _| s.set_date_filter(None),
            ));
        for (date, count) in options {
            let selected = s.date_filter.as_deref() == Some(date.as_str());
            let picked = date.clone();
            panel = panel.child(filter_option(
                format!("date-option-{date}"),
                date_label(&date),
                count,
                selected,
                t,
                move |s, _| s.set_date_filter(Some(picked.clone())),
            ));
        }
        box_el = box_el.child(panel);
    }
    box_el
}

fn sidebar(s: &State, t: &Theme) -> El {
    let (title, count) = match s.tab {
        Tab::Videos => (
            "Videos",
            format!(
                "{} of {} clips",
                format_int_with_commas(s.visible_count),
                format_int_with_commas(s.channel_total)
            ),
        ),
        Tab::Photos => (
            "Photos",
            format!(
                "{} of {} photos",
                format_int_with_commas(s.visible_count),
                format_int_with_commas(s.channel_total)
            ),
        ),
    };

    let mut filters = col()
        .key("filters")
        .w_full()
        .gap(6.0)
        .child(date_selector(s, t));
    if s.tab == Tab::Videos {
        filters = filters.child(
            el().key("filter-event")
                .role("button")
                .label("Event (Saved) only")
                .w_full()
                .px(10.0)
                .py(6.0)
                .radius(6.0)
                .fill(if s.event_only {
                    tok::accent(0, true).alpha(0.25)
                } else {
                    t.control_track
                })
                .hover_fill(t.control_off)
                .on_press(|s: &mut State| {
                    let next = !s.event_only;
                    s.set_event_only(next);
                })
                .child(
                    text("Event (Saved) only")
                        .font(type_::LABEL)
                        .color(if s.event_only { Color::WHITE } else { t.text }),
                ),
        );
        filters = filters.child(
            row()
                .key("tlp-filter")
                .w_full()
                .gap(4.0)
                .center_y()
                .child(text("TLP:").font(type_::SECTION).color(t.text_secondary))
                .child(segment_button(
                    "tlp-all".to_string(),
                    TlpFilter::All.label(),
                    s.tlp_filter == TlpFilter::All,
                    t,
                    |s, _| s.set_tlp_filter(TlpFilter::All),
                ))
                .child(segment_button(
                    "tlp-hide".to_string(),
                    TlpFilter::Hide.label(),
                    s.tlp_filter == TlpFilter::Hide,
                    t,
                    |s, _| s.set_tlp_filter(TlpFilter::Hide),
                ))
                .child(segment_button(
                    "tlp-only".to_string(),
                    TlpFilter::Only.label(),
                    s.tlp_filter == TlpFilter::Only,
                    t,
                    |s, _| s.set_tlp_filter(TlpFilter::Only),
                )),
        );
    }
    if s.filters_active() {
        filters = filters.child(row().w_full().justify_end().child(small_button(
            "clear-filters",
            "Clear filters",
            t,
            |s, _| s.clear_filters(),
        )));
    }

    let row_count = s.rows.len();
    let list = col()
        .key("list-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            row_count,
            ROW_H,
            |s: &State, i| Cow::Owned(s.rows.get(i).map(|r| r.key(i)).unwrap_or_default()),
            |s: &State, i| list_row(s, i),
        );

    let list_area: El = if s.rows.is_empty() {
        let message = match (s.tab, s.filters_active()) {
            (Tab::Videos, true) => "No videos match these filters.",
            (Tab::Videos, false) => "No videos on this camera.",
            (Tab::Photos, true) => "No photos match these filters.",
            (Tab::Photos, false) => "No photos on this camera.",
        };
        let mut empty = col()
            .key("empty-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .gap(8.0)
            .child(
                text(message)
                    .font(type_::BODY)
                    .color(t.text_secondary)
                    .max_lines(2),
            );
        if s.filters_active() {
            empty = empty.child(small_button(
                "clear-filters-empty",
                "Clear filters",
                t,
                |s, _| s.clear_filters(),
            ));
        }
        empty
    } else {
        col()
            .key("sidebar-scroll")
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(list)
    };

    col()
        .key("sidebar")
        .w(SIDEBAR_W)
        .h_full()
        .min_h(0.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text(title).font(type_::SECTION).color(t.text_secondary))
                .child(text(count).font(type_::SECTION).color(t.text_secondary)),
        )
        .child(filters)
        .child(list_area)
        .child(
            text(format!(
                "{} · {}",
                s.channel.key().to_uppercase(),
                s.channel.short()
            ))
            .font(type_::SECTION)
            .color(t.text_secondary),
        )
}

fn video_placeholder(message: impl Into<String>, t: &Theme) -> El {
    el().key("video-box")
        .w_full()
        .h(380.0)
        .radius(8.0)
        .fill(Color::srgb(0x080a0f))
        .border(1.0, t.separator)
        .center()
        .child(
            text(message.into())
                .font(type_::BODY)
                .color(t.text_secondary),
        )
}

fn player_state_text(player: &Player) -> String {
    match player.state() {
        PlayerState::Loading => "Loading".to_string(),
        PlayerState::Ready => "Paused".to_string(),
        PlayerState::Playing => "Playing".to_string(),
        PlayerState::Ended => "Ended".to_string(),
        PlayerState::Failed(_) => "Error".to_string(),
        _ => "Unknown".to_string(),
    }
}

/// Turns GStreamer/Rune's long failure strings into one short, readable message.
fn player_error_text(err: &str) -> String {
    if err.contains("MPEG-2 Transport Stream")
        || err.contains("demuxer")
        || err.contains("install GStreamer")
    {
        "Cannot play MPEG-TS video: the GStreamer MPEG-TS demuxer is missing.\nInstall it with: sudo apt install gstreamer1.0-plugins-bad".to_string()
    } else if err.contains("Could not determine type of stream") {
        "This file is not playable video (could not determine stream type).".to_string()
    } else {
        let short: String = err.chars().take(160).collect();
        format!("Video error: {short}")
    }
}

fn seek_bar_with(s: &State, t: &Theme, key: &'static str) -> El {
    let duration = s.current_duration();
    let time = if duration > 0.0 {
        s.last_time.clamp(0.0, duration)
    } else {
        0.0
    };
    let progress = if duration > 0.0 {
        (time / duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    el().key(key)
        .role("slider")
        .label("Playback position")
        .h(22.0)
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            let duration = s.current_duration();
            if duration <= 0.0 || d.w <= 0.0 {
                return;
            }
            let fraction = (d.x / d.w).clamp(0.0, 1.0);
            let target = (f64::from(fraction) * duration).clamp(0.0, duration);
            let Some(player) = &s.player else {
                return;
            };
            match d.phase {
                Phase::Down | Phase::Move => {
                    player.seek_fast(target);
                    s.preview_time(target);
                }
                Phase::Up => {
                    player.seek(target);
                    s.preview_time(target);
                }
            }
            tx.wake_after(Duration::from_millis(33));
        })
        .child(
            el().w_full()
                .h(4.0)
                .absolute(0.0, 9.0)
                .radius(2.0)
                .fill(t.control_track),
        )
        .child(
            row()
                .w_full()
                .h(4.0)
                .absolute(0.0, 9.0)
                .child(
                    el().grow(progress)
                        .h(4.0)
                        .radius(2.0)
                        .fill(tok::accent(0, true)),
                )
                .child(el().grow(1.0 - progress).h(4.0).fill(Color::TRANSPARENT)),
        )
        .child(
            row()
                .w_full()
                .h(12.0)
                .absolute(0.0, 5.0)
                .child(el().grow(progress))
                .child(el().w(12.0).h(12.0).radius(6.0).fill(t.knob))
                .child(el().grow(1.0 - progress)),
        )
}

fn seek_bar(s: &State, t: &Theme) -> El {
    seek_bar_with(s, t, "seek")
}

fn nav_button(key: String, label: &'static str, target: Option<ClipRef>, t: &Theme) -> El {
    let enabled = target.is_some();
    let mut button = el()
        .key(key)
        .role("button")
        .label(label)
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(if enabled {
            t.control_track
        } else {
            t.control_track.alpha(0.45)
        });
    if let Some(clip) = target {
        button = button
            .hover_fill(t.control_off)
            .on_press(move |s: &mut State| s.navigate_to_clip(clip.clone()));
    } else {
        button = button.aria_disabled(true);
    }
    button.child(text(label).font(type_::LABEL).color(if enabled {
        t.text
    } else {
        t.text_secondary.alpha(0.5)
    }))
}

fn video_resize_handle(_s: &State, t: &Theme) -> El {
    el().key("video-resize")
        .role("separator")
        .label("Resize video area")
        .w_full()
        .h(12.0)
        .cursor(Cursor::ResizeRow)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {
                s.resize_start_height = Some(s.effective_video_height());
            }
            Phase::Move => {
                if let Some(start) = s.resize_start_height {
                    s.set_video_height_clamped(start + d.dy);
                    tx.instant();
                }
            }
            Phase::Up => {
                s.resize_start_height = None;
            }
        })
        .on_double_press(|s: &mut State| s.reset_video_height())
        .center()
        .child(el().w(56.0).h(4.0).radius(2.0).fill(t.control_track))
}

fn center_videos(s: &State, t: &Theme) -> El {
    let title = match &s.selected_video {
        Some(clip) => format!("{}  ·  {}", clip.name, clip.folder.to_uppercase()),
        None => "Select a clip".to_string(),
    };
    let state = s
        .player
        .as_ref()
        .map(player_state_text)
        .unwrap_or_else(|| "No clip loaded".to_string());
    let col_el = col()
        .key("center-videos")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text(title)
                        .font(type_::TITLE)
                        .color(t.text)
                        .max_lines(1)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    text(state)
                        .font(type_::LABEL)
                        .color(t.text_secondary)
                        .max_lines(1)
                        .truncate()
                        .max_w(120.0),
                ),
        );

    let video_h = s.effective_video_height();
    let video_area = match &s.player {
        Some(player) => {
            // Keep the video surface mounted in every state: playback starts when it draws.
            let mut area = el()
                .key("video")
                .w_full()
                .h(video_h)
                .radius(8.0)
                .fill(Color::BLACK)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.toggle_play();
                    tx.wake_after(Duration::from_millis(33));
                })
                .video(player, SurfaceFit::Fit);
            match player.state() {
                PlayerState::Loading => {
                    area = area.child(
                        el().absolute(0.0, (video_h / 2.0 - 10.0).max(0.0))
                            .w_full()
                            .center()
                            .child(
                                text("Loading video…")
                                    .font(type_::BODY)
                                    .color(t.text_secondary),
                            ),
                    );
                }
                PlayerState::Failed(err) => {
                    area = area.child(
                        el().absolute(0.0, (video_h / 2.0 - 30.0).max(0.0))
                            .w_full()
                            .px(32.0)
                            .center()
                            .child(
                                text(player_error_text(&err))
                                    .font(type_::BODY)
                                    .color(tok::accent(3, true))
                                    .max_w(520.0)
                                    .max_lines(4),
                            ),
                    );
                }
                _ => {}
            }
            area
        }
        None => video_placeholder("Select a clip to play", t).h(video_h),
    };

    let (prev, next) = s.prev_next_clips();
    let actions = row()
        .key("video-actions")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(nav_button("prev-video".to_string(), "Previous", prev, t))
        .child(el().grow(1.0))
        .child(channel_switch(s, t, "channel"))
        .child(preview_quality_switch(s, t, "preview"))
        .child(el().grow(1.0))
        .child(nav_button("next-video".to_string(), "Next", next, t));

    let (duration, time, playing, muted, volume) = match &s.player {
        Some(player) => (
            s.current_duration(),
            s.last_time.clamp(0.0, s.current_duration().max(0.0)),
            player.is_playing(),
            player.muted(),
            player.volume(),
        ),
        None => (0.0, 0.0, false, false, 1.0),
    };

    let controls = row()
        .key("player-controls")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(button(
            "play-toggle",
            if playing { "Pause" } else { "Play" },
            playing,
            t,
            |s, tx| {
                s.toggle_play();
                tx.wake_after(Duration::from_millis(33));
            },
        ))
        .child(
            text(format!(
                "{} / {}",
                format_clock(time),
                format_clock(duration)
            ))
            .font(type_::MONO_CAPTION)
            .color(t.text_secondary),
        )
        .child(el().grow(1.0))
        .child(button(
            "mute-toggle",
            if muted { "Unmute" } else { "Mute" },
            muted,
            t,
            |s, _| {
                if let Some(player) = &s.player {
                    player.set_muted(!player.muted());
                }
            },
        ))
        .child(small_button("vol-down", "−", t, |s, _| {
            if let Some(player) = &s.player {
                player.set_volume((player.volume() - 0.1).clamp(0.0, 1.0));
            }
        }))
        .child(
            text(format!("{:.0}%", volume * 100.0))
                .font(type_::MONO_CAPTION)
                .color(t.text_secondary),
        )
        .child(small_button("vol-up", "+", t, |s, _| {
            if let Some(player) = &s.player {
                player.set_volume((player.volume() + 0.1).clamp(0.0, 1.0));
            }
        }))
        .child(button("export-clip", "Export clip", true, t, |s, tx| {
            s.open_export_window(tx)
        }))
        .child(button(
            "fullscreen-toggle",
            "Full screen",
            false,
            t,
            |s, tx| s.enter_fullscreen(tx),
        ));

    col_el
        .child(video_area)
        .child(video_resize_handle(s, t))
        .child(actions)
        .child(seek_bar(s, t).w_full())
        .child(controls)
        .child(
            text("Space: play/pause  ·  ←/→: seek 5 s  ·  M: mute  ·  1/2: Front/Back  ·  F11: full screen")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
}

fn fullscreen_bar(s: &State, t: &Theme) -> El {
    let (prev, next) = s.prev_next_clips();
    let duration = s.current_duration();
    let time = if duration > 0.0 {
        s.last_time.clamp(0.0, duration)
    } else {
        0.0
    };
    let playing = s.player.as_ref().is_some_and(|p| p.is_playing());
    row()
        .key("fs-bar")
        .w_full()
        .h(FS_BAR_H)
        .px(20.0)
        .gap(8.0)
        .center_y()
        .fill(Color::srgb(0x0e1116).alpha(0.88))
        .on_pointer_move_local(|s: &mut State, _p, _tx| s.fs_show_controls())
        .child(button(
            "fs-play",
            if playing { "Pause" } else { "Play" },
            playing,
            t,
            |s, tx| {
                s.toggle_play();
                tx.wake_after(Duration::from_millis(33));
            },
        ))
        .child(
            text(format!(
                "{} / {}",
                format_clock(time),
                format_clock(duration)
            ))
            .font(type_::MONO_CAPTION)
            .color(t.text_secondary),
        )
        .child(seek_bar_with(s, t, "fs-seek").grow(1.0).min_w(160.0))
        .child(nav_button("fs-prev".to_string(), "Previous", prev, t))
        .child(nav_button("fs-next".to_string(), "Next", next, t))
        .child(channel_switch(s, t, "fs-channel"))
        .child(preview_quality_switch(s, t, "fs-preview"))
        .child(button("fs-exit", "Exit fullscreen", false, t, |s, tx| {
            s.exit_fullscreen(tx)
        }))
}

fn fullscreen_view(s: &State, window_h: f32, t: &Theme) -> El {
    let mut root = el()
        .key("fullscreen-root")
        .w_full()
        .h_full()
        .fill(Color::BLACK);
    let video = match &s.player {
        Some(player) => {
            let mut area = el()
                .key("video")
                .w_full()
                .h_full()
                .fill(Color::BLACK)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.toggle_play();
                    tx.wake_after(Duration::from_millis(33));
                })
                .on_pointer_move_local(|s: &mut State, _p, _tx| s.fs_show_controls())
                .video(player, SurfaceFit::Fit);
            match player.state() {
                PlayerState::Loading => {
                    area = area.child(
                        el().absolute(0.0, (window_h / 2.0 - 10.0).max(0.0))
                            .w_full()
                            .center()
                            .child(
                                text("Loading video…")
                                    .font(type_::BODY)
                                    .color(t.text_secondary),
                            ),
                    );
                }
                PlayerState::Failed(err) => {
                    area = area.child(
                        el().absolute(0.0, (window_h / 2.0 - 30.0).max(0.0))
                            .w_full()
                            .px(32.0)
                            .center()
                            .child(
                                text(player_error_text(&err))
                                    .font(type_::BODY)
                                    .color(tok::accent(3, true))
                                    .max_w(620.0)
                                    .max_lines(4),
                            ),
                    );
                }
                _ => {}
            }
            area
        }
        None => el().key("fs-empty").w_full().h_full().center().child(
            text("No clip loaded")
                .font(type_::BODY)
                .color(t.text_secondary),
        ),
    };
    root = root.child(video);
    if s.fs_controls_visible {
        let bar_y = (window_h - FS_BAR_H).max(0.0);
        root = root.child(fullscreen_bar(s, t).absolute(0.0, bar_y));
    }
    root
}

fn center_photos(s: &State, t: &Theme) -> El {
    let title = match &s.selected_photo {
        Some(name) => match &s.selected_photo_time {
            Some(time) => format!("{name}  ·  {time}"),
            None => name.clone(),
        },
        None => "Select a photo".to_string(),
    };
    let mut col_el = col()
        .key("center-photos")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(title)
                        .font(type_::TITLE)
                        .color(t.text)
                        .max_lines(1)
                        .truncate()
                        .grow(1.0),
                )
                .child(channel_switch(s, t, "photo-channel")),
        );
    let body = if let Some(err) = &s.photo_error {
        video_placeholder(err.clone(), t)
    } else if let Some(image) = &s.photo_image {
        if s.photo_ready && image.error().is_none() {
            el().key("photo")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .fill(Color::BLACK)
                .pixels_fit(image.pixels(), SurfaceFit::Fit)
        } else {
            video_placeholder("Loading photo…", t)
        }
    } else {
        video_placeholder("Select a photo from the list", t)
    };
    col_el = col_el.child(body);
    col_el
}

fn stat_row(label: &'static str, value: String, t: &Theme) -> El {
    row()
        .w_full()
        .justify_between()
        .child(text(label).font(type_::LABEL).color(t.text_secondary))
        .child(text(value).font(type_::LABEL).color(t.text))
}

fn telemetry_card(s: &State, t: &Theme) -> El {
    let mut card = col()
        .key("telemetry")
        .w_full()
        .gap(6.0)
        .px(10.0)
        .py(10.0)
        .radius(8.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("Telemetry").font(type_::TITLE).color(t.text))
                .child(
                    text(format!("NMEA · {}", s.channel.key().to_uppercase()))
                        .font(type_::SECTION)
                        .color(t.text_secondary),
                ),
        );
    if s.fixes.is_empty() {
        card = card.child(
            text("No GPS data")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
        return card;
    }
    let Some(fix) = &s.telemetry else {
        card = card.child(
            text("No GPS data")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
        return card;
    };
    let altitude = fix
        .altitude_m
        .map(|v| format!("{v:.1} m"))
        .unwrap_or_else(|| "—".to_string());
    let satellites = fix
        .satellites
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".to_string());
    let fix_line = match (fix.fix_quality, fix.hdop) {
        (Some(q), Some(h)) => format!("quality {q} · HDOP {h:.2}"),
        (None, Some(h)) => format!("HDOP {h:.2}"),
        (Some(q), None) => format!("quality {q}"),
        (None, None) => "—".to_string(),
    };
    card.child(stat_row(
        "Time (UTC)",
        format!("{} {}", fix.date, fix.time),
        t,
    ))
    .child(stat_row("Speed", format!("{:.1} km/h", fix.speed_kmh), t))
    .child(stat_row("Heading", format!("{:.0}°", fix.heading_deg), t))
    .child(stat_row(
        "Position",
        format!("{:.6}, {:.6}", fix.lat, fix.lon),
        t,
    ))
    .child(stat_row("Altitude", altitude, t))
    .child(stat_row("Satellites", satellites, t))
    .child(stat_row("Fix", fix_line, t))
}

fn map_card(s: &State, t: &Theme) -> El {
    let mut card = col()
        .key("map-card")
        .w_full()
        .gap(6.0)
        .px(10.0)
        .py(10.0)
        .radius(8.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("Map").font(type_::TITLE).color(t.text))
                .child(
                    row()
                        .gap(4.0)
                        .child(small_button("zoom-out", "−", t, |s, _| s.zoom_map(-1)))
                        .child(small_button("zoom-in", "+", t, |s, _| s.zoom_map(1)))
                        .child(small_button("map-center", "Center", t, |s, _| {
                            s.center_map()
                        })),
                ),
        );
    if s.fixes.is_empty() {
        card = card.child(
            el().key("map-empty")
                .w(MAP_W)
                .h(MAP_H)
                .radius(8.0)
                .fill(Color::srgb(0x14181f))
                .center()
                .child(
                    text("No GPS data")
                        .font(type_::BODY)
                        .color(t.text_secondary),
                ),
        );
    } else {
        card = card.child(
            el().key("map")
                .w(MAP_W)
                .h(MAP_H)
                .radius(8.0)
                .fill(Color::srgb(0x14181f))
                .pixels(&s.map_pixels)
                .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| match d.phase {
                    Phase::Down => {
                        s.map_drag_last = Some((d.x, d.y));
                        s.map_follow = false;
                    }
                    Phase::Move => {
                        if let Some((last_x, last_y)) = s.map_drag_last {
                            let dx = d.x - last_x;
                            let dy = d.y - last_y;
                            s.map_drag_last = Some((d.x, d.y));
                            s.pan_map(dx, dy);
                            tx.instant();
                        }
                    }
                    Phase::Up => {
                        s.map_drag_last = None;
                    }
                }),
        );
    }
    card = card.child(
        row()
            .w_full()
            .justify_between()
            .center_y()
            .child(
                text("© OpenStreetMap contributors")
                    .font(type_::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                text(if s.map_offline {
                    "Tiles offline — cached tiles only"
                } else {
                    "tile.openstreetmap.org"
                })
                .font(type_::SECTION)
                .color(if s.map_offline {
                    tok::accent(3, true)
                } else {
                    t.text_secondary
                }),
            ),
    );
    card
}

fn right_pane(s: &State, t: &Theme) -> El {
    let mut pane = col()
        .key("right-pane")
        .w(RIGHT_W)
        .h_full()
        .min_h(0.0)
        .gap(12.0);
    if s.tab == Tab::Photos {
        let mut info = col()
            .key("photo-info")
            .w_full()
            .gap(8.0)
            .px(10.0)
            .py(10.0)
            .radius(8.0)
            .fill(t.card)
            .border(1.0, t.card_border)
            .child(text("Photo").font(type_::TITLE).color(t.text))
            .child(
                text("Photos have no telemetry or map data.")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            );
        if let Some(name) = &s.selected_photo {
            info = info.child(stat_row("File", format!("{name}.jpg"), t));
        }
        info = info.child(stat_row(
            "Camera",
            format!("{} ({})", s.channel.short(), s.channel.key().to_uppercase()),
            t,
        ));
        if let Some(time) = &s.selected_photo_time {
            info = info.child(stat_row("Time", time.clone(), t));
        }
        pane = pane.child(info);
    } else {
        pane = pane.child(telemetry_card(s, t)).child(map_card(s, t));
    }
    pane
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let (window_w, window_h) = cx.window_size();
    s.window_w.set(window_w);
    s.window_h.set(window_h);
    let fullscreen = cx.is_full_screen();
    s.fullscreen_live.set(fullscreen);
    if fullscreen {
        return fullscreen_view(s, window_h, &t);
    }
    let mut root = col().w_full().h_full().fill(t.bg);
    root = root.child(toolbar(s, &t));
    if s.usb_panel {
        root = root.child(usb_bar(s, &t));
    }
    if s.notice.is_some() {
        root = root.child(notice_bar(s, &t));
    }
    if s.scan.is_none() {
        return root.child(empty_state(s, &t));
    }
    let body = row()
        .key("body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(BODY_GAP)
        .px(BODY_PAD)
        .py(BODY_PAD)
        .child(sidebar(s, &t))
        .child(
            col()
                .key("center-pane")
                .grow(1.0)
                .shrink()
                .h_full()
                .min_w(0.0)
                .min_h(0.0)
                .child(match s.tab {
                    Tab::Videos => center_videos(s, &t),
                    Tab::Photos => center_photos(s, &t),
                }),
        )
        .child(right_pane(s, &t));
    root.child(body)
}

fn about_link_row(
    key: &'static str,
    label: &'static str,
    value: &'static str,
    url: &'static str,
    t: &Theme,
) -> El {
    el().key(key)
        .w_full()
        .px(10.0)
        .py(9.0)
        .radius(6.0)
        .hover_fill(t.hover)
        .href(url)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text(label).font(type_::LABEL).color(t.text))
                .child(text(value).font(type_::LABEL).color(tok::accent(0, true))),
        )
}

fn about_on_key(_s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(event.key, Key::Escape) {
        tx.close_window();
        return true;
    }
    false
}

fn about_view(s: &State, _cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let name_style = TextStyle::new(24.0, 700.0);
    let links = col()
        .key("about-links")
        .w_full()
        .gap(2.0)
        .px(6.0)
        .py(6.0)
        .radius(12.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(about_link_row(
            "about-repo",
            "GitHub",
            "wilsenhc/dashcam-player",
            REPO_URL,
            &t,
        ))
        .child(about_link_row(
            "about-contributors",
            "Contributors",
            "View on GitHub",
            CONTRIBUTORS_URL,
            &t,
        ))
        .child(about_link_row(
            "about-issues",
            "Report an issue",
            "Open issues",
            ISSUES_URL,
            &t,
        ))
        .child(about_link_row(
            "about-license",
            "License",
            "MIT",
            LICENSE_URL,
            &t,
        ));
    col()
        .key("about-root")
        .w_full()
        .h_full()
        .px(30.0)
        .py(26.0)
        .gap(6.0)
        .items_center()
        .fill(t.bg)
        .child(
            el().key("about-icon")
                .size(128.0, 128.0)
                .pixels_fit(&s.app_icon, SurfaceFit::Fit),
        )
        .child(el().h(8.0))
        .child(text("Dashcam Player").font(name_style).color(t.text))
        .child(
            text(env!("DASHCAM_ABOUT_VERSION"))
                .font(type_::LABEL)
                .color(t.text_secondary),
        )
        .child(el().h(10.0))
        .child(
            text("Review footage from Pelsee dashcams.")
                .font(type_::BODY)
                .color(t.text_secondary),
        )
        .child(
            text("Browse clips and photos by date, switch Front/Back,")
                .font(type_::BODY)
                .color(t.text_secondary),
        )
        .child(
            text("and follow telemetry and map position.")
                .font(type_::BODY)
                .color(t.text_secondary),
        )
        .child(el().h(12.0))
        .child(links)
        .child(el().grow(1.0))
        .child(
            text("Built with Rust and Rune")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
}

fn settings_on_key(_s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if matches!(event.key, Key::Escape) {
        tx.close_window();
        return true;
    }
    false
}

fn settings_view(s: &State, _cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let enabled = s.settings.hardware_hevc;
    col()
        .key("settings-root")
        .w_full()
        .h_full()
        .px(24.0)
        .py(20.0)
        .gap(14.0)
        .fill(t.bg)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("Settings").font(type_::TITLE).color(t.text))
                .child(small_button("settings-close", "Close", &t, |_, tx| {
                    tx.close_window()
                })),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .gap(12.0)
                .child(
                    col()
                        .grow(1.0)
                        .gap(4.0)
                        .child(
                            text("Hardware HEVC decoding")
                                .font(type_::LABEL)
                                .color(t.text),
                        )
                        .child(
                            text("Uses VA-API hardware decoding for the Full-quality HEVC preview. Turn off if Full preview fails to start.")
                                .font(type_::SECTION)
                                .color(t.text_secondary)
                                .max_lines(4),
                        ),
                )
                .child(
                    el().key("settings-hardware-hevc")
                        .role("button")
                        .label(format!(
                            "Hardware HEVC decoding: {}",
                            if enabled { "On" } else { "Off" }
                        ))
                        .px(12.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(if enabled {
                            tok::accent(0, true)
                        } else {
                            t.control_track
                        })
                        .hover_fill(if enabled {
                            tok::accent(0, true)
                        } else {
                            t.control_off
                        })
                        .on_press(|s: &mut State, _tx: &mut Tx| s.toggle_hardware_hevc())
                        .child(
                            text(if enabled { "On" } else { "Off" })
                                .font(type_::LABEL)
                                .color(if enabled { Color::WHITE } else { t.text }),
                        ),
                ),
        )
        .child(
            text("Changes apply immediately to the current preview.")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
}

fn export_poll(s: &mut State, _t: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut wake = false;
    if let Some(player) = s.export_player.clone() {
        let state = player.state();
        let state_key = match &state {
            PlayerState::Loading => 0u8,
            PlayerState::Ready => 1,
            PlayerState::Playing => 2,
            PlayerState::Ended => 3,
            PlayerState::Failed(_) => 4,
            _ => 5,
        };
        let playing = player.is_playing();
        let time = player.time();
        if s.export_duration.is_none()
            && let Some(duration) = player.duration().filter(|d| *d > 0.0)
        {
            s.export_duration = Some(duration);
            s.export_end = duration;
            s.export_start = s.export_start.clamp(0.0, duration);
            changed = true;
        }
        if state_key != s.export_state_key
            || (time - s.export_time).abs() > 1e-4
            || playing != s.export_playing
        {
            s.export_state_key = state_key;
            s.export_time = time;
            s.export_playing = playing;
            changed = true;
        }
        if playing {
            if s.export_end > s.export_start + 0.05
                && time >= s.export_end - 0.02
                && !s.export_loop_guard
            {
                player.seek(s.export_start);
                s.export_time = s.export_start;
                s.export_loop_guard = true;
                changed = true;
            }
            if s.export_loop_guard && time < s.export_end - 0.1 {
                s.export_loop_guard = false;
            }
            wake = true;
        }
        if player.is_seeking() || state_key == 0 {
            wake = true;
        }
    }
    if let Some(job) = s.export_job.clone() {
        match job.status() {
            ExportStatus::Running(progress) => {
                if (progress - s.export_progress).abs() >= 0.005 {
                    s.export_progress = progress;
                    changed = true;
                }
                wake = true;
            }
            ExportStatus::Done => {
                s.export_job = None;
                s.export_progress = 1.0;
                s.export_notice = Some(format!("Exported to {}", job.output.display()));
                s.export_notice_is_error = false;
                changed = true;
            }
            ExportStatus::Failed(err) => {
                s.export_job = None;
                s.export_progress = 0.0;
                s.export_notice = Some(format!("Export failed: {err}"));
                s.export_notice_is_error = true;
                changed = true;
            }
        }
    }
    if wake {
        tx.wake_after(PLAYBACK_POLL);
    }
    changed
}

fn export_on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    match &event.key {
        Key::Escape => {
            tx.close_window();
            true
        }
        Key::Text(t) if t == " " => {
            s.export_toggle_play(tx);
            true
        }
        Key::Left => {
            s.export_seek_by(-1.0, tx);
            true
        }
        Key::Right => {
            s.export_seek_by(1.0, tx);
            true
        }
        _ => false,
    }
}

fn apply_export_drag(
    s: &mut State,
    mode: ExportDragKind,
    time: f64,
    duration: f64,
    player: &Player,
    fast: bool,
) {
    let target = match mode {
        ExportDragKind::Start => {
            let max = (s.export_end - MIN_EXPORT_SEC).clamp(0.0, duration);
            let value = time.clamp(0.0, max);
            s.export_start = value;
            value
        }
        ExportDragKind::End => {
            let min = (s.export_start + MIN_EXPORT_SEC).clamp(0.0, duration);
            let value = time.clamp(min, duration);
            s.export_end = value;
            (value - 0.04).max(s.export_start)
        }
        ExportDragKind::Playhead => time.clamp(0.0, duration),
    };
    if fast {
        player.seek_fast(target);
    } else {
        player.seek(target);
    }
    s.export_time = target;
    s.export_loop_guard = false;
}

fn export_timeline(s: &State, t: &Theme) -> El {
    let duration = s.export_duration.unwrap_or(0.0).max(0.0);
    let fraction = |value: f64| -> f32 {
        if duration > 0.0 {
            (value / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    };
    let start = fraction(s.export_start);
    let end = fraction(s.export_end);
    let selected = (end - start).max(0.0);
    let playhead = fraction(s.export_time);
    el().key("export-timeline")
        .role("slider")
        .label("Clip range")
        .w_full()
        .h(44.0)
        .cursor(Cursor::ResizeColumn)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            let Some(duration) = s.export_duration.filter(|d| *d > 0.0) else {
                return;
            };
            if d.w <= 0.0 {
                return;
            }
            let Some(player) = s.export_player.clone() else {
                return;
            };
            let time = f64::from((d.x / d.w).clamp(0.0, 1.0)) * duration;
            match d.phase {
                Phase::Down => {
                    let grab = duration * 14.0 / f64::from(d.w);
                    let mode = if (time - s.export_start).abs() <= grab {
                        ExportDragKind::Start
                    } else if (time - s.export_end).abs() <= grab {
                        ExportDragKind::End
                    } else {
                        ExportDragKind::Playhead
                    };
                    s.export_drag = Some(mode);
                    player.pause();
                    if mode == ExportDragKind::Playhead {
                        apply_export_drag(s, mode, time, duration, &player, true);
                    }
                }
                Phase::Move => {
                    if let Some(mode) = s.export_drag {
                        apply_export_drag(s, mode, time, duration, &player, true);
                    }
                }
                Phase::Up => {
                    if let Some(mode) = s.export_drag.take() {
                        match mode {
                            ExportDragKind::Start => {
                                player.seek(s.export_start);
                                s.export_time = s.export_start;
                            }
                            ExportDragKind::End => {
                                let target = (s.export_end - 0.04).max(s.export_start);
                                player.seek(target);
                                s.export_time = target;
                            }
                            ExportDragKind::Playhead => {
                                apply_export_drag(s, mode, time, duration, &player, false);
                            }
                        }
                        s.export_loop_guard = false;
                    }
                }
            }
            tx.wake_after(Duration::from_millis(33));
        })
        .child(
            el().w_full()
                .h(10.0)
                .absolute(0.0, 17.0)
                .radius(5.0)
                .fill(t.control_track),
        )
        .child(
            row()
                .w_full()
                .h(14.0)
                .absolute(0.0, 15.0)
                .child(el().grow(start).h(14.0))
                .child(
                    el().grow(selected)
                        .h(14.0)
                        .radius(3.0)
                        .fill(tok::accent(0, true).alpha(0.45)),
                )
                .child(el().grow((1.0 - end).max(0.0)).h(14.0)),
        )
        .child(
            row()
                .w_full()
                .h(28.0)
                .absolute(0.0, 8.0)
                .child(el().grow(start).h(28.0))
                .child(
                    el().w(12.0)
                        .h(28.0)
                        .radius(5.0)
                        .fill(t.knob)
                        .border(2.0, tok::accent(0, true)),
                )
                .child(el().grow((1.0 - start).max(0.0)).h(28.0)),
        )
        .child(
            row()
                .w_full()
                .h(28.0)
                .absolute(0.0, 8.0)
                .child(el().grow(end).h(28.0))
                .child(
                    el().w(12.0)
                        .h(28.0)
                        .radius(5.0)
                        .fill(t.knob)
                        .border(2.0, tok::accent(0, true)),
                )
                .child(el().grow((1.0 - end).max(0.0)).h(28.0)),
        )
        .child(
            row()
                .w_full()
                .h(34.0)
                .absolute(0.0, 5.0)
                .child(el().grow(playhead).h(34.0))
                .child(el().w(2.0).h(34.0).fill(Color::WHITE))
                .child(el().grow((1.0 - playhead).max(0.0)).h(34.0)),
        )
}

fn apply_blur_drag(s: &mut State, mode: BlurDragKind, px: f32, py: f32) {
    const MIN: f32 = 0.04;
    let r = s.export_blur_rect;
    let next = match mode {
        BlurDragKind::Move => export_clip::BlurRect {
            x: (px - s.export_blur_grab.0).clamp(0.0, 1.0 - r.w),
            y: (py - s.export_blur_grab.1).clamp(0.0, 1.0 - r.h),
            w: r.w,
            h: r.h,
        },
        BlurDragKind::Nw => {
            let right = r.x + r.w;
            let bottom = r.y + r.h;
            let x = px.clamp(0.0, right - MIN);
            let y = py.clamp(0.0, bottom - MIN);
            export_clip::BlurRect {
                x,
                y,
                w: right - x,
                h: bottom - y,
            }
        }
        BlurDragKind::Ne => {
            let left = r.x;
            let bottom = r.y + r.h;
            let x = px.clamp(left + MIN, 1.0);
            let y = py.clamp(0.0, bottom - MIN);
            export_clip::BlurRect {
                x: left,
                y,
                w: x - left,
                h: bottom - y,
            }
        }
        BlurDragKind::Sw => {
            let right = r.x + r.w;
            let top = r.y;
            let x = px.clamp(0.0, right - MIN);
            let y = py.clamp(top + MIN, 1.0);
            export_clip::BlurRect {
                x,
                y: top,
                w: right - x,
                h: y - top,
            }
        }
        BlurDragKind::Se => {
            let left = r.x;
            let top = r.y;
            let x = px.clamp(left + MIN, 1.0);
            let y = py.clamp(top + MIN, 1.0);
            export_clip::BlurRect {
                x: left,
                y: top,
                w: x - left,
                h: y - top,
            }
        }
    };
    s.export_blur_rect = next.clamped(MIN);
}

fn export_blur_overlay(s: &State, video_w: f32, video_h: f32) -> El {
    let rect = s.export_blur_rect.clamped(0.01);
    let rx = rect.x * video_w;
    let ry = rect.y * video_h;
    let rw = rect.w * video_w;
    let rh = rect.h * video_h;
    let mut layer = el()
        .key("export-blur-layer")
        .absolute(0.0, 0.0)
        .w(video_w)
        .h(video_h)
        .fill(Color::TRANSPARENT)
        .cursor(Cursor::Move)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if d.w <= 0.0 || d.h <= 0.0 {
                return;
            }
            let px = (d.x / d.w).clamp(0.0, 1.0);
            let py = (d.y / d.h).clamp(0.0, 1.0);
            let r = s.export_blur_rect;
            let hit_x = 12.0 / d.w;
            let hit_y = 12.0 / d.h;
            match d.phase {
                Phase::Down => {
                    let mode = if (px - r.x).abs() <= hit_x && (py - r.y).abs() <= hit_y {
                        Some(BlurDragKind::Nw)
                    } else if (px - (r.x + r.w)).abs() <= hit_x && (py - r.y).abs() <= hit_y {
                        Some(BlurDragKind::Ne)
                    } else if (px - r.x).abs() <= hit_x && (py - (r.y + r.h)).abs() <= hit_y {
                        Some(BlurDragKind::Sw)
                    } else if (px - (r.x + r.w)).abs() <= hit_x && (py - (r.y + r.h)).abs() <= hit_y
                    {
                        Some(BlurDragKind::Se)
                    } else if px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h {
                        s.export_blur_grab = (px - r.x, py - r.y);
                        Some(BlurDragKind::Move)
                    } else {
                        None
                    };
                    s.export_blur_drag = mode;
                }
                Phase::Move => {
                    if let Some(mode) = s.export_blur_drag {
                        apply_blur_drag(s, mode, px, py);
                        tx.instant();
                    }
                }
                Phase::Up => {
                    s.export_blur_drag = None;
                }
            }
        })
        .child({
            let strength = (s.export_blur_strength / 100.0).clamp(0.0, 1.0);
            let sigma = strength * 0.20 * rw.min(rh);
            let mut rect_el = el()
                .key("export-blur-rect")
                .absolute(rx, ry)
                .w(rw)
                .h(rh)
                .radius(4.0)
                .fill(tok::accent(0, true).alpha(0.10))
                .border(2.0, Color::WHITE);
            if sigma > 0.01 {
                rect_el = rect_el.backdrop_blur(sigma);
            }
            rect_el.child(
                el().px(5.0)
                    .py(2.0)
                    .child(text("Blur").font(type_::SECTION).color(Color::WHITE)),
            )
        });
    for (key, hx, hy) in [
        ("export-blur-nw", rx, ry),
        ("export-blur-ne", rx + rw, ry),
        ("export-blur-sw", rx, ry + rh),
        ("export-blur-se", rx + rw, ry + rh),
    ] {
        layer = layer.child(
            el().key(key)
                .absolute(hx - 5.0, hy - 5.0)
                .w(10.0)
                .h(10.0)
                .radius(2.0)
                .fill(Color::WHITE)
                .border(1.0, tok::accent(0, true)),
        );
    }
    layer
}

fn export_video_view(s: &State, t: &Theme, video_w: f32, video_h: f32) -> El {
    let Some(player) = &s.export_player else {
        return el()
            .key("export-window-video")
            .w(video_w)
            .h(video_h)
            .radius(8.0)
            .fill(Color::BLACK)
            .center()
            .child(
                text("No clip loaded")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            );
    };
    let mut area = el()
        .key("export-window-video")
        .w(video_w)
        .h(video_h)
        .radius(8.0)
        .fill(Color::BLACK)
        .on_press(|s: &mut State, tx: &mut Tx| s.export_toggle_play(tx))
        .video(player, SurfaceFit::Fit);
    match player.state() {
        PlayerState::Loading => {
            area = area.child(
                el().absolute(0.0, (video_h / 2.0 - 10.0).max(0.0))
                    .w_full()
                    .center()
                    .child(
                        text("Loading video…")
                            .font(type_::BODY)
                            .color(t.text_secondary),
                    ),
            );
        }
        PlayerState::Failed(err) => {
            area = area.child(
                el().absolute(0.0, (video_h / 2.0 - 30.0).max(0.0))
                    .w_full()
                    .px(32.0)
                    .center()
                    .child(
                        text(player_error_text(&err))
                            .font(type_::BODY)
                            .color(tok::accent(3, true))
                            .max_w(520.0)
                            .max_lines(4),
                    ),
            );
        }
        _ => {}
    }
    if s.export_blur_enabled {
        area = area.child(export_blur_overlay(s, video_w, video_h));
    }
    area
}

fn export_blur_slider(s: &State, t: &Theme) -> El {
    let progress = (s.export_blur_strength / 100.0).clamp(0.0, 1.0);
    el().key("export-blur-strength")
        .role("slider")
        .label("Blur strength")
        .w_full()
        .h(24.0)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if d.w <= 0.0 || matches!(d.phase, Phase::Up) {
                return;
            }
            let fraction = (d.x / d.w).clamp(0.0, 1.0);
            s.export_blur_strength = (fraction * 100.0).round().clamp(0.0, 100.0);
            tx.instant();
        })
        .child(
            el().w_full()
                .h(4.0)
                .absolute(0.0, 10.0)
                .radius(2.0)
                .fill(t.control_track),
        )
        .child(
            row()
                .w_full()
                .h(4.0)
                .absolute(0.0, 10.0)
                .child(
                    el().grow(progress)
                        .h(4.0)
                        .radius(2.0)
                        .fill(tok::accent(0, true)),
                )
                .child(el().grow(1.0 - progress).h(4.0)),
        )
        .child(
            row()
                .w_full()
                .h(12.0)
                .absolute(0.0, 6.0)
                .child(el().grow(progress))
                .child(el().w(12.0).h(12.0).radius(6.0).fill(t.knob))
                .child(el().grow(1.0 - progress)),
        )
}

fn export_panel(s: &State, t: &Theme) -> El {
    let mut panel = col()
        .key("export-panel")
        .w(360.0)
        .h_full()
        .gap(6.0)
        .px(12.0)
        .py(12.0)
        .radius(8.0)
        .fill(t.card)
        .border(1.0, t.card_border)
        .child(text("Export clip").font(type_::TITLE).color(t.text))
        .child(
            text("File name")
                .font(type_::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text_input(&s.export_name, type_::BODY)
                .key("export-name")
                .label("Export file name")
                .single_line()
                .w_full()
                .h(34.0)
                .px(8.0)
                .radius(6.0)
                .fill(t.control_track)
                .border(1.0, t.card_border)
                .color(t.text)
                .placeholder("clip name", t.text_secondary)
                .on_edit(|s: &mut State| &mut s.export_name),
        );
    match export_clip::export_filename(&s.export_name.text, s.export_format) {
        Ok(name) => {
            panel = panel.child(
                text(format!("Output: {name}"))
                    .font(type_::SECTION)
                    .color(t.text_secondary)
                    .w_full()
                    .max_lines(1)
                    .truncate(),
            );
        }
        Err(err) => {
            panel = panel.child(
                text(err)
                    .font(type_::SECTION)
                    .color(tok::accent(3, true))
                    .w_full()
                    .max_lines(2),
            );
        }
    }
    panel = panel.child(text("Format").font(type_::SECTION).color(t.text_secondary));
    let mut formats = row().w_full().gap(4.0);
    for format in ExportFormat::ALL {
        formats = formats.child(segment_button(
            format!("format-{}", format.extension()),
            format.label(),
            s.export_format == format,
            t,
            move |s, _| s.export_format = format,
        ));
    }
    panel = panel.child(formats);
    panel = panel.child(
        text("Resolution")
            .font(type_::SECTION)
            .color(t.text_secondary),
    );
    let mut resolutions = row().w_full().gap(4.0);
    for resolution in ExportResolution::ALL {
        resolutions = resolutions.child(segment_button(
            format!("resolution-{}", resolution.label().to_lowercase()),
            resolution.label(),
            s.export_resolution == resolution,
            t,
            move |s, _| s.export_resolution = resolution,
        ));
    }
    panel = panel.child(resolutions);
    panel = panel.child(text("Folder").font(type_::SECTION).color(t.text_secondary));
    let folder_text = s
        .export_folder
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "No folder selected".to_string());
    panel = panel
        .child(
            text(folder_text)
                .font(type_::SECTION)
                .color(t.text_secondary)
                .w_full()
                .max_lines(1)
                .truncate(),
        )
        .child(small_button(
            "export-choose-folder",
            "Choose folder…",
            t,
            |s, tx| s.export_pick_folder(tx),
        ));
    panel = panel
        .child(text("Privacy").font(type_::SECTION).color(t.text_secondary))
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("Blur sensitive info").font(type_::LABEL).color(t.text))
                .child(toggle_switch(
                    "export-blur-toggle",
                    "Blur sensitive info",
                    s.export_blur_enabled,
                    t,
                    |s| {
                        s.export_blur_enabled = !s.export_blur_enabled;
                        if !s.export_blur_enabled {
                            s.export_blur_drag = None;
                        }
                    },
                )),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(
                    text("Blur strength")
                        .font(type_::SECTION)
                        .color(t.text_secondary),
                )
                .child(
                    text(format!("{:.0}%", s.export_blur_strength))
                        .font(type_::MONO_CAPTION)
                        .color(t.text_secondary),
                ),
        )
        .child(export_blur_slider(s, t));
    if s.export_job.is_some() {
        let progress = s.export_progress.clamp(0.0, 1.0) as f32;
        panel = panel
            .child(
                text(format!("Exporting… {:.0}%", progress * 100.0))
                    .font(type_::LABEL)
                    .color(t.text),
            )
            .child(
                row()
                    .w_full()
                    .h(6.0)
                    .radius(3.0)
                    .fill(t.control_track)
                    .child(
                        el().grow(progress)
                            .h(6.0)
                            .radius(3.0)
                            .fill(tok::accent(0, true)),
                    )
                    .child(el().grow(1.0 - progress).h(6.0)),
            );
    } else {
        let enabled = s.export_duration.unwrap_or(0.0) > 0.0;
        let mut export = el()
            .key("export-run")
            .role("button")
            .label("Export clip")
            .w_full()
            .py(7.0)
            .radius(6.0)
            .center()
            .fill(if enabled {
                tok::accent(0, true)
            } else {
                t.control_track.alpha(0.45)
            });
        if enabled {
            export = export
                .hover_fill(tok::accent(0, true))
                .on_press(|s: &mut State, tx: &mut Tx| s.start_export(tx));
        } else {
            export = export.aria_disabled(true);
        }
        panel = panel.child(export.child(text("Export clip").font(type_::LABEL).color(
            if enabled {
                Color::WHITE
            } else {
                t.text_secondary.alpha(0.5)
            },
        )));
    }
    if let Some(notice) = &s.export_notice {
        let color = if s.export_notice_is_error {
            tok::accent(3, true)
        } else {
            t.text_secondary
        };
        panel = panel.child(
            text(notice.clone())
                .font(type_::SECTION)
                .color(color)
                .w_full()
                .max_lines(4),
        );
    }
    panel
}

fn export_view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let window_w = cx.window_size().0;
    let left_w = (window_w - 32.0 - 12.0 - 360.0).max(300.0);
    let aspect = s
        .export_player
        .as_ref()
        .and_then(|player| player.natural_size())
        .map(|(w, h)| w as f32 / h as f32)
        .filter(|a| a.is_finite() && *a > 0.1)
        .unwrap_or(16.0 / 9.0);
    let stage_h = 380.0;
    let video_w = (stage_h * aspect).min(left_w);
    let video_h = video_w / aspect;
    let duration = s.export_duration.unwrap_or(0.0);
    let start = s.export_start.clamp(0.0, duration.max(0.0));
    let end = s.export_end.clamp(0.0, duration.max(0.0));
    let playhead = s.export_time.clamp(0.0, duration.max(0.0));
    col()
        .key("export-root")
        .w_full()
        .h_full()
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .fill(t.bg)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(text("Export clip").font(type_::TITLE).color(t.text))
                .child(
                    text(s.export_title.clone())
                        .font(type_::SECTION)
                        .color(t.text_secondary)
                        .max_lines(1)
                        .truncate()
                        .grow(1.0),
                )
                .child(preview_quality_switch(s, &t, "export-preview"))
                .child(button("export-close", "Close", false, &t, |_, tx| {
                    tx.close_window()
                })),
        )
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(12.0)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(8.0)
                        .child(
                            row()
                                .key("export-clip-stage")
                                .w_full()
                                .h(stage_h)
                                .center()
                                .child(export_video_view(s, &t, video_w, video_h)),
                        )
                        .child(export_timeline(s, &t))
                        .child(
                            row()
                                .key("export-times")
                                .w_full()
                                .justify_between()
                                .center_y()
                                .child(
                                    text(format!(
                                        "Start {}  ·  End {}  ·  Length {}",
                                        format_clock_precise(start),
                                        format_clock_precise(end),
                                        format_clock_precise((end - start).max(0.0))
                                    ))
                                    .font(type_::MONO_CAPTION)
                                    .color(t.text_secondary),
                                )
                                .child(
                                    text(format!(
                                        "{} / {}",
                                        format_clock_precise(playhead),
                                        format_clock_precise(duration)
                                    ))
                                    .font(type_::MONO_CAPTION)
                                    .color(t.text_secondary),
                                ),
                        )
                        .child(
                            row()
                                .key("export-preview-controls")
                                .w_full()
                                .gap(8.0)
                                .center_y()
                                .child(button(
                                    "export-preview-play",
                                    if s.export_playing {
                                        "Pause preview"
                                    } else {
                                        "Play preview"
                                    },
                                    s.export_playing,
                                    &t,
                                    |s, tx| s.export_toggle_play(tx),
                                ))
                                .child(small_button("export-set-start", "Set start", &t, |s, _| {
                                    s.export_set_start_here()
                                }))
                                .child(small_button("export-set-end", "Set end", &t, |s, _| {
                                    s.export_set_end_here()
                                }))
                                .child(small_button(
                                    "export-full-range",
                                    "Full clip",
                                    &t,
                                    |s, _| s.export_reset_range(),
                                ))
                                .child(el().grow(1.0))
                                .child(
                                    text("Drag handles to trim")
                                        .font(type_::SECTION)
                                        .color(t.text_secondary),
                                ),
                        ),
                )
                .child(export_panel(s, &t)),
        )
}

pub fn run() {
    rune::set_app_id(APP_ID);
    let _ = rune::set_app_icon(include_bytes!("../assets/icon-256.png").to_vec());
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        min_size: Some((1360.0, 840.0)),
        ..AppSpec::new("Dashcam Player", (1400.0, 900.0), State::default, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card_root() -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("spec")
            .join("cases")
            .join("card")
    }

    #[test]
    fn missing_other_channel_keeps_playback_and_shows_notice() {
        let mut s = State::default();
        s.open_root(card_root());
        assert_eq!(s.channel, Channel::Ch1);
        let first = s.selected_video.clone().expect("first clip auto-selected");
        assert_eq!(first.name, "REC-20261221-080000");
        s.set_channel(Channel::Ch2);
        assert_eq!(s.channel, Channel::Ch1);
        assert!(
            s.notice
                .as_deref()
                .is_some_and(|n| n.contains("not available on the Back camera"))
        );
        assert_eq!(
            s.selected_video.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261221-080000")
        );
    }

    #[test]
    fn channel_toggle_loads_matching_clip_and_keeps_rows_consistent() {
        let mut s = State::default();
        s.open_root(card_root());
        s.select_clip(
            "REC-20261218-101053".to_string(),
            "normal".to_string(),
            "10:10:53".to_string(),
        );
        assert!(s.notice.is_none());
        s.set_channel(Channel::Ch2);
        assert_eq!(s.channel, Channel::Ch2);
        assert!(s.notice.is_none());
        assert_eq!(
            s.selected_video.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261218-101053")
        );
        assert!(!s.fixes.is_empty());
        assert!(
            s.rows
                .iter()
                .all(|r| !matches!(r, ListRow::Clip { name, .. } if name == "REC-20261221-080000"))
        );
    }

    fn visible_clip_names(s: &State) -> Vec<String> {
        s.rows
            .iter()
            .filter_map(|row| match row {
                ListRow::Clip { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn filters_and_date_selector_recalculate() {
        let mut s = State::default();
        s.open_root(card_root());
        assert_eq!(s.visible_count, 5);
        assert_eq!(s.channel_total, 5);
        let dates: Vec<&str> = s.date_options.iter().map(|(d, _)| d.as_str()).collect();
        assert_eq!(
            dates,
            ["2026-12-21", "2026-12-20", "2026-12-19", "2026-12-18"]
        );

        s.set_date_filter(Some("2026-12-18".to_string()));
        assert_eq!(s.visible_count, 2);
        assert_eq!(
            visible_clip_names(&s),
            ["REC-20261218-101053", "REC-20261218-110116[TLP]"]
        );
        assert_eq!(s.date_options.len(), 4, "date list ignores the date filter");

        // Event-only has one clip on 2026-12-20, so the date resets to All dates.
        s.set_event_only(true);
        assert_eq!(s.date_filter, None);
        assert_eq!(s.visible_count, 1);
        assert_eq!(visible_clip_names(&s), ["REC-20261220-120000"]);
        assert_eq!(s.date_options, vec![("2026-12-20".to_string(), 1)]);

        s.clear_filters();
        assert_eq!(s.visible_count, 5);

        s.set_tlp_filter(TlpFilter::Only);
        assert_eq!(s.visible_count, 1);
        assert_eq!(visible_clip_names(&s), ["REC-20261218-110116[TLP]"]);
        s.set_tlp_filter(TlpFilter::Hide);
        assert_eq!(s.visible_count, 4);
        assert!(!visible_clip_names(&s).contains(&"REC-20261218-110116[TLP]".to_string()));
    }

    #[test]
    fn photos_date_filter_and_date_reset_on_tab_switch() {
        let mut s = State::default();
        let waker: Waker = Arc::new(|| {});
        s.image_cache = Some(ImageCache::new(waker));
        s.open_root(card_root());
        s.set_date_filter(Some("2026-12-18".to_string()));
        s.switch_tab(Tab::Photos);
        assert_eq!(s.date_filter, None, "2026-12-18 has no photos");
        assert_eq!(s.visible_count, 2);
        assert_eq!(s.channel_total, 2);

        s.set_date_filter(Some("2026-11-15".to_string()));
        assert_eq!(s.visible_count, 1);
        s.switch_tab(Tab::Videos);
        assert_eq!(s.date_filter, None, "2026-11-15 has no videos");
        assert_eq!(s.visible_count, 5);
    }

    #[test]
    fn prev_next_follow_filtered_order_and_hidden_current_rule() {
        let mut s = State::default();
        s.open_root(card_root());
        assert_eq!(
            s.selected_video.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261221-080000")
        );
        let (prev, next) = s.prev_next_clips();
        assert!(prev.is_none());
        let next = next.unwrap();
        assert_eq!(next.name, "REC-20261220-120000");
        s.navigate_to_clip(next);
        assert_eq!(
            s.selected_video.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261220-120000")
        );
        assert!(s.player.is_some());

        s.set_tlp_filter(TlpFilter::Only);
        let (prev, next) = s.prev_next_clips();
        assert_eq!(
            prev.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261218-110116[TLP]")
        );
        assert_eq!(
            next.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261218-110116[TLP]")
        );
        s.navigate_to_clip(next.unwrap());
        let (prev, next) = s.prev_next_clips();
        assert!(prev.is_none() && next.is_none());

        s.clear_filters();
        let (prev, next) = s.prev_next_clips();
        assert_eq!(
            prev.as_ref().map(|c| c.name.as_str()),
            Some("REC-20261218-101053")
        );
        assert!(next.is_none());
    }

    #[test]
    fn video_height_defaults_to_16_9_and_manual_drag_clamps() {
        let mut s = State::default();
        // Window 1400: center column is 648 wide, so 16:9 is 364.5 tall.
        assert_eq!(s.center_width(), 648.0);
        assert_eq!(s.effective_video_height(), 364.5);

        // Wider or narrower windows keep the default at 16:9.
        s.window_w.set(1920.0);
        s.window_h.set(1080.0);
        assert_eq!(s.center_width(), 1168.0);
        assert_eq!(s.effective_video_height(), 657.0);
        s.window_w.set(1400.0);
        s.window_h.set(900.0);

        // Manual drag switches to an explicit height, clamped; keeping 16:9 is no longer required.
        s.set_video_height_clamped(100.0);
        assert_eq!(s.video_height, Some(240.0));
        s.set_video_height_clamped(1000.0);
        assert_eq!(s.video_height, Some(590.0));
        s.set_video_height_clamped(450.0);
        assert_eq!(s.video_height, Some(450.0));
        s.window_h.set(600.0);
        assert_eq!(s.effective_video_height(), 290.0);

        // Double-click reset returns to the 16:9 default.
        s.reset_video_height();
        s.window_h.set(900.0);
        assert_eq!(s.video_height, None);
        assert_eq!(s.effective_video_height(), 364.5);
    }

    #[test]
    fn fullscreen_keys_toggle_and_exit() {
        let mut s = State::default();
        let mut tx = Tx::default();
        let f11 = KeyEvent {
            key: Key::Function(11),
            mods: Default::default(),
        };
        assert!(on_key(&mut s, &f11, &mut tx));
        s.fullscreen_live.set(true);
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        assert!(on_key(&mut s, &esc, &mut tx));
        s.fullscreen_live.set(false);
        assert!(!on_key(&mut s, &esc, &mut tx));
    }

    #[test]
    fn fullscreen_paused_forces_controls_visible() {
        let mut s = State::default();
        s.fullscreen_live.set(true);
        s.fs_controls_visible = false;
        let mut tx = Tx::default();
        assert!(poll(&mut s, 10.0, &mut tx));
        assert!(s.fs_controls_visible);
    }

    #[test]
    fn about_window_opens_once_and_tracks_state() {
        let mut s = State::default();
        let mut tx = Tx::default();
        assert!(!s.about_open);
        s.open_about(&mut tx);
        assert!(s.about_open);
        s.open_about(&mut tx);
        assert!(s.about_open);
    }

    #[test]
    fn export_window_opens_with_selected_clip_and_closes() {
        let mut s = State::default();
        s.open_root(card_root());
        let mut tx = Tx::default();
        let selected = s.selected_video.clone().unwrap();
        s.open_export_window(&mut tx);
        assert!(s.export_open);
        assert_eq!(s.export_title, selected.name);
        assert_eq!(s.export_format, ExportFormat::Mp4);
        assert_eq!(s.export_resolution, ExportResolution::Original);
        assert!(s.export_source.as_ref().is_some_and(|path| path.is_file()));
        assert!(s.export_player.is_some());
        assert!(s.export_name.text.ends_with("-clip"));
        s.close_export_window();
        assert!(!s.export_open);
        assert!(s.export_player.is_none());
    }

    #[test]
    fn export_range_setters_keep_start_before_end() {
        let mut s = State {
            export_duration: Some(60.0),
            export_end: 60.0,
            export_time: 30.0,
            ..State::default()
        };
        s.export_set_start_here();
        assert_eq!(s.export_start, 30.0);
        s.export_time = 5.0;
        s.export_set_end_here();
        assert_eq!(s.export_end, 30.2);
        s.export_time = 59.0;
        s.export_set_start_here();
        assert_eq!(s.export_start, 30.0);
        s.export_reset_range();
        assert_eq!(s.export_start, 0.0);
        assert_eq!(s.export_end, 60.0);
    }

    #[test]
    fn blur_rect_drag_moves_and_resizes_within_video() {
        let mut s = State {
            export_blur_rect: export_clip::BlurRect {
                x: 0.2,
                y: 0.2,
                w: 0.3,
                h: 0.2,
            },
            export_blur_grab: (0.1, 0.1),
            ..State::default()
        };
        apply_blur_drag(&mut s, BlurDragKind::Move, 1.5, 1.5);
        assert!((s.export_blur_rect.x - 0.7).abs() < 1e-4);
        assert!((s.export_blur_rect.y - 0.8).abs() < 1e-4);
        apply_blur_drag(&mut s, BlurDragKind::Nw, 0.1, 0.1);
        assert!((s.export_blur_rect.x - 0.1).abs() < 1e-4);
        assert!((s.export_blur_rect.y - 0.1).abs() < 1e-4);
        assert!((s.export_blur_rect.w - 0.9).abs() < 1e-4);
        assert!((s.export_blur_rect.h - 0.9).abs() < 1e-4);
        apply_blur_drag(&mut s, BlurDragKind::Se, 0.5, 0.5);
        assert!((s.export_blur_rect.w - 0.4).abs() < 1e-4);
        assert!((s.export_blur_rect.h - 0.4).abs() < 1e-4);
        apply_blur_drag(&mut s, BlurDragKind::Ne, 0.7, 0.05);
        assert!((s.export_blur_rect.y - 0.05).abs() < 1e-4);
        assert!((s.export_blur_rect.h - 0.45).abs() < 1e-4);
        assert!((s.export_blur_rect.x - 0.1).abs() < 0.001);
    }

    #[test]
    fn settings_window_opens_once_and_tracks_state() {
        let mut s = State::default();
        let mut tx = Tx::default();
        assert!(!s.settings_open);
        s.open_settings(&mut tx);
        assert!(s.settings_open);
        s.open_settings(&mut tx);
        assert!(s.settings_open);
        assert!(s.settings.hardware_hevc);
    }

    #[test]
    fn preview_quality_defaults_to_substream_and_switches() {
        let mut s = State::default();
        assert_eq!(s.preview_quality, PreviewQuality::Substream);
        s.set_preview_quality(PreviewQuality::Main);
        assert_eq!(s.preview_quality, PreviewQuality::Main);
        s.set_preview_quality(PreviewQuality::Substream);
        assert_eq!(s.preview_quality, PreviewQuality::Substream);
    }

    #[test]
    fn photo_tab_lists_and_switches_channels() {
        let mut s = State::default();
        let waker: Waker = Arc::new(|| {});
        s.image_cache = Some(ImageCache::new(waker));
        s.open_root(card_root());
        s.switch_tab(Tab::Photos);
        assert_eq!(s.tab, Tab::Photos);
        assert_eq!(s.selected_photo.as_deref(), Some("IMG-20261220-171252"));
        s.set_channel(Channel::Ch2);
        assert_eq!(s.channel, Channel::Ch2);
        assert_eq!(s.selected_photo.as_deref(), Some("IMG-20261220-171252"));
        assert!(s.notice.is_none());
    }
}
