use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use image::RgbaImage;
use rune::Waker;

pub const TILE_SIZE: i32 = 256;
pub const MIN_ZOOM: u8 = 3;
pub const MAX_ZOOM: u8 = 19;
const TILE_URL: &str = "https://tile.openstreetmap.org";
const USER_AGENT: &str = "dashcam-player/0.1 (personal dashcam viewer; OSM tiles cached locally)";

pub type TileKey = (u8, u32, u32);

#[derive(Default)]
pub struct TileStore {
    tiles: HashMap<TileKey, Arc<RgbaImage>>,
    in_flight: HashSet<TileKey>,
    failed: HashSet<TileKey>,
    offline: bool,
}

pub struct MapShared {
    store: Mutex<TileStore>,
    dirty: AtomicBool,
}

impl Default for MapShared {
    fn default() -> Self {
        Self {
            store: Mutex::new(TileStore::default()),
            dirty: AtomicBool::new(false),
        }
    }
}

impl MapShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_offline(&self) -> bool {
        self.store.lock().map(|s| s.offline).unwrap_or(false)
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    fn get_or_request(
        self: &Arc<Self>,
        key: TileKey,
        waker: Option<Waker>,
    ) -> Option<Arc<RgbaImage>> {
        let mut store = self.store.lock().ok()?;
        if let Some(tile) = store.tiles.get(&key) {
            return Some(Arc::clone(tile));
        }
        if store.failed.contains(&key) || !store.in_flight.insert(key) {
            return None;
        }
        drop(store);
        let shared = Arc::clone(self);
        std::thread::spawn(move || {
            let result = load_or_fetch_tile(key);
            if let Ok(mut store) = shared.store.lock() {
                store.in_flight.remove(&key);
                match result {
                    Ok(tile) => {
                        store.tiles.insert(key, Arc::new(tile));
                        store.offline = false;
                        shared.dirty.store(true, Ordering::Release);
                    }
                    Err(fetch_failed) => {
                        store.failed.insert(key);
                        if fetch_failed {
                            store.offline = true;
                        }
                        shared.dirty.store(true, Ordering::Release);
                    }
                }
            }
            if let Some(wake) = waker {
                wake();
            }
        });
        None
    }
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("dashcam-player").join("tiles")
}

fn tile_path(key: TileKey) -> PathBuf {
    cache_dir()
        .join(key.0.to_string())
        .join(key.1.to_string())
        .join(format!("{}.png", key.2))
}

/// Loads a tile from the disk cache, or fetches it from OpenStreetMap and caches it.
/// The bool is true when the failure was a network/fetch failure (offline signal).
fn fetch_tile(key: TileKey) -> Result<RgbaImage, bool> {
    let path = tile_path(key);
    if let Ok(bytes) = fs::read(&path)
        && let Ok(img) = image::load_from_memory(&bytes)
    {
        return Ok(img.to_rgba8());
    }
    let url = format!("{TILE_URL}/{}/{}/{}.png", key.0, key.1, key.2);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout(Duration::from_secs(8))
        .build();
    let response = agent
        .get(&url)
        .set("User-Agent", USER_AGENT)
        .call()
        .map_err(|_| true)?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| true)?;
    let img = image::load_from_memory(&bytes)
        .map_err(|_| true)?
        .to_rgba8();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, &bytes);
    Ok(img)
}

fn load_or_fetch_tile(key: TileKey) -> Result<RgbaImage, bool> {
    fetch_tile(key)
}

/// Web Mercator: lat/lon to world pixel coordinates at an integer zoom.
pub fn latlon_to_world(lat: f64, lon: f64, zoom: u8) -> (f64, f64) {
    let n = 256.0 * 2f64.powi(i32::from(zoom));
    let x = (lon + 180.0) / 360.0 * n;
    let lat_rad = lat.clamp(-85.051_128_78, 85.051_128_78).to_radians();
    let y = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

/// Inverse of `latlon_to_world`.
pub fn world_to_latlon(x: f64, y: f64, zoom: u8) -> (f64, f64) {
    let n = 256.0 * 2f64.powi(i32::from(zoom));
    let lon = x / n * 360.0 - 180.0;
    let t = std::f64::consts::PI * (1.0 - 2.0 * y / n);
    let lat = t.sinh().atan().to_degrees();
    (lat, lon)
}

#[derive(Clone)]
pub struct MapView<'a> {
    pub width: u32,
    pub height: u32,
    pub zoom: u8,
    pub center_lat: f64,
    pub center_lon: f64,
    pub track: &'a [(f64, f64)],
    pub current: Option<(f64, f64)>,
}

fn blend_pixel(buf: &mut [u8], w: i32, h: i32, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let idx = ((y * w + x) * 4) as usize;
    let a = color[3] as u32;
    if a == 255 {
        buf[idx..idx + 4].copy_from_slice(&color);
        return;
    }
    if a == 0 {
        return;
    }
    let inv = 255 - a;
    for c in 0..3 {
        buf[idx + c] = ((u32::from(color[c]) * a + u32::from(buf[idx + c]) * inv) / 255) as u8;
    }
    buf[idx + 3] = 255;
}

fn draw_disc(buf: &mut [u8], w: i32, h: i32, cx: i32, cy: i32, r: i32, color: [u8; 4]) {
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                blend_pixel(buf, w, h, cx + dx, cy + dy, color);
            }
        }
    }
}

fn draw_line(
    buf: &mut [u8],
    w: i32,
    h: i32,
    a: (f64, f64),
    b: (f64, f64),
    thickness: i32,
    color: [u8; 4],
) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
    let steps = steps.min(20_000);
    for i in 0..=steps {
        let t = f64::from(i) / f64::from(steps);
        let x = (a.0 + dx * t).round() as i32;
        let y = (a.1 + dy * t).round() as i32;
        if x >= -thickness && y >= -thickness && x < w + thickness && y < h + thickness {
            draw_disc(buf, w, h, x, y, thickness, color);
        }
    }
}

/// Renders the map view (OSM tiles, track polyline, current-position marker) into RGBA pixels.
pub fn render_map(shared: &Arc<MapShared>, waker: Option<Waker>, view: &MapView<'_>) -> Vec<u8> {
    let w = view.width;
    let h = view.height;
    let mut buf = vec![0u8; (w * h * 4) as usize];
    for px in buf.as_chunks_mut::<4>().0 {
        *px = [22, 27, 34, 255];
    }
    if w == 0 || h == 0 || view.track.is_empty() {
        return buf;
    }
    let wi = w as i32;
    let hi = h as i32;
    let zoom = view.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let (cx, cy) = latlon_to_world(view.center_lat, view.center_lon, zoom);
    let origin_x = cx - f64::from(w) / 2.0;
    let origin_y = cy - f64::from(h) / 2.0;
    let n = 1i64 << zoom;
    let tx0 = (origin_x / 256.0).floor() as i64;
    let ty0 = (origin_y / 256.0).floor() as i64;
    let tx1 = ((origin_x + f64::from(w)) / 256.0).floor() as i64;
    let ty1 = ((origin_y + f64::from(h)) / 256.0).floor() as i64;

    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if tx < 0 || ty < 0 || tx >= n || ty >= n {
                continue;
            }
            let key = (zoom, tx as u32, ty as u32);
            let Some(tile) = shared.get_or_request(key, waker.clone()) else {
                continue;
            };
            let sx = (tx as f64 * 256.0 - origin_x).round() as i32;
            let sy = (ty as f64 * 256.0 - origin_y).round() as i32;
            for row in 0..tile.height() as i32 {
                let dy = sy + row;
                if dy < 0 || dy >= hi {
                    continue;
                }
                for col in 0..tile.width() as i32 {
                    let dx = sx + col;
                    if dx < 0 || dx >= wi {
                        continue;
                    }
                    let src = tile.get_pixel(col as u32, row as u32);
                    let idx = ((dy * wi + dx) * 4) as usize;
                    buf[idx] = src[0];
                    buf[idx + 1] = src[1];
                    buf[idx + 2] = src[2];
                    buf[idx + 3] = src[3];
                }
            }
        }
    }

    let track_color = [65, 165, 255, 235];
    let mut prev: Option<(f64, f64)> = None;
    for &(lat, lon) in view.track {
        let (wx, wy) = latlon_to_world(lat, lon, zoom);
        let pt = (wx - origin_x, wy - origin_y);
        if let Some(p) = prev {
            draw_line(&mut buf, wi, hi, p, pt, 1, track_color);
        }
        prev = Some(pt);
    }
    if let Some((lat, lon)) = view.current {
        let (wx, wy) = latlon_to_world(lat, lon, zoom);
        let x = (wx - origin_x).round() as i32;
        let y = (wy - origin_y).round() as i32;
        draw_disc(&mut buf, wi, hi, x, y, 9, [255, 255, 255, 255]);
        draw_disc(&mut buf, wi, hi, x, y, 6, [230, 57, 70, 255]);
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_mercator_round_trip() {
        let (x, y) = latlon_to_world(0.0, 0.0, 0);
        assert!((x - 128.0).abs() < 1e-9);
        assert!((y - 128.0).abs() < 1e-9);
        let (lat, lon) = world_to_latlon(x, y, 0);
        assert!(lat.abs() < 1e-9);
        assert!(lon.abs() < 1e-9);
        let (x, y) = latlon_to_world(10.232641, -67.883295, 16);
        let (lat, lon) = world_to_latlon(x, y, 16);
        assert!((lat - 10.232641).abs() < 1e-6);
        assert!((lon + 67.883295).abs() < 1e-6);
    }

    #[test]
    fn render_draws_track_and_marker_without_tiles() {
        let handle = MapShared::new();
        let track = [(10.0, -67.0), (10.01, -67.01)];
        let buf = render_map(
            &handle,
            None,
            &MapView {
                width: 100,
                height: 80,
                zoom: 12,
                center_lat: 10.005,
                center_lon: -67.005,
                track: &track,
                current: Some((10.005, -67.005)),
            },
        );
        assert_eq!(buf.len(), 100 * 80 * 4);
        // Marker is drawn at the center in red.
        let idx = (40 * 100 + 50) * 4;
        assert_eq!(&buf[idx..idx + 3], &[230, 57, 70]);
        // Track pixels somewhere differ from both the background fill and the red marker.
        let bg = [22, 27, 34, 255];
        let marker = [230, 57, 70, 255];
        assert!(
            buf.as_chunks::<4>()
                .0
                .iter()
                .any(|p| *p != bg && *p != marker)
        );
    }

    #[test]
    fn render_empty_track_is_background() {
        let handle = MapShared::new();
        let buf = render_map(
            &handle,
            None,
            &MapView {
                width: 8,
                height: 8,
                zoom: 12,
                center_lat: 0.0,
                center_lon: 0.0,
                track: &[],
                current: None,
            },
        );
        assert!(
            buf.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [22, 27, 34, 255])
        );
    }
}
