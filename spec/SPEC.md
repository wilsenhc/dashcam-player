# dashcam-player

A simplified desktop viewer for Pelsee dashcam cards, written in Rust. It picks a USB drive or
folder, browses clips grouped by date, plays one clip at a time with Front (CH1) / Back (CH2)
selection, and shows the clip's NMEA telemetry and position on a single OpenStreetMap map.

## Plan

1. Scaffold the app with `rust-anything new` and wire the Rune UI dependency.
2. Write this spec and the `spec/cases` cases; get the cases approved with `rust-anything spec approve`.
3. Build the non-UI core with headless CLI subcommands so `rust-anything spec check` can verify it:
   card scanning, date grouping, CH1/CH2 pairing, NMEA parsing, playback-time → position mapping,
   OSM tile math, removable-drive listing.
4. Build the Rune desktop UI: source picker (USB / Folder), date-grouped clip list, single video
   player with CH1/CH2 toggle, telemetry panel, OSM map pane (tiles, route line, marker), and a
   Photos tab with a single-image viewer.
5. Verify the UI with Rune headless renders (`--snap` / `--tree`) and by running the real app on
   the test card at `~/Pelsee_S3_Touch`.
6. Run `rust-anything spec check` until it reports done; report what cases cover and what they do not.

## Inputs

- A media root selected by the user, either:
  - a **USB device**: a mounted removable drive (Linux; detected from removable block devices),
    or
  - a **folder**: picked with the system folder dialog.
- A Pelsee card layout, as on `~/Pelsee_S3_Touch`:
  - `Normal/CH1`, `Normal/CH2`, `Event/CH1`, `Event/CH2` hold clips.
  - Each clip is a pair sharing a basename: `REC-YYYYMMDD-HHMMSS.TS` (or with `[TLP]` before the
    extension) and `REC-YYYYMMDD-HHMMSS.NMEA`.
  - `CH1` is the Front camera, `CH2` is the Back camera. On the test card CH1 is 2560×1440 HEVC
    with a 960×540 H.264 sub-stream and AAC audio; CH2 is 1920×1080 HEVC with the same sub-stream
    and audio, 25 fps. Some clips exist only on CH1.
  - `.TS` files are MPEG-TS; `.NMEA` files are NMEA 0183 text (`$GPRMC`/`$GNRMC`, `$GPGGA`/
    `$GNGGA`, `$GNVTG`, `$GNGSA`, `$xxGSV`), with valid RMC fixes about once per second.
  - `Photo/CH1` and `Photo/CH2` hold `IMG-YYYYMMDD-HHMMSS.jpg` stills (CH1 2560×1440, CH2
    1920×1080), no NMEA.
- Playback input: mouse/keyboard (play/pause, seek bar, volume/mute, CH1/CH2 toggle, clip
  selection, map zoom/pan).
- Network access for OpenStreetMap raster tiles (`https://tile.openstreetmap.org/{z}/{x}/{y}.png`).

## Outputs

- **Source picker**: "USB device" lists mounted removable drives; "Folder" opens a folder picker.
  Choosing a source scans it and shows the clip list, or "No Pelsee videos found".
- **Tabs**: a **Videos** tab (clips) and a **Photos** tab (stills). The Front (CH1) / Back (CH2)
  switch lives below the video in Videos and in the photo header in Photos; it applies to both.
- **Clip list**: clips for the selected channel, grouped by date taken from the filename
  (`YYYYMMDD`), newest date first; within a date, sorted by start time. Selecting a clip loads it.
  Header shows the filtered count ("X of Y clips"); an empty result shows "No videos match these
  filters." with a Clear filters button.
- **Filters** (sidebar, above the list; stored across channel/tab switches, reset on a new source):
  - **All dates** dropdown: inline list of dates with counts after the active Event/TLP filters,
    plus "All dates"; filters both Videos and Photos. Dates recalculate from the active filters
    (Photos uses photo dates and ignores Event/TLP); if the selected date becomes empty it resets
    to All dates.
  - **Event (Saved) only** toggle (Videos only): shows only clips from `Event/`.
  - **TLP** three-state control (Videos only): `All` / `Hide TLP` / `TLP only`, detecting `[TLP]`
    in the clip filename.
  - Filters AND together; a **Clear filters** link appears when the active tab has a filter set.
- **Photo list**: `IMG-*.jpg` stills for the selected channel grouped by date the same way;
  date filter applies (no Event/TLP filters, no Prev/Next); selecting one shows it in a single
  image viewer (no map/telemetry).
- **Player**: one video pane (Rune `Player`). By default its container keeps 16:9 of the center
  column width (no black bars; recalculated as the window resizes). Dragging the horizontal handle
  directly below the video switches to a manual height (clamped 240 px to the available
  center-column height), which may letterbox the video; double-clicking the handle resets to the
  16:9 default. Session-only. Below the handle: Previous /
  Next and the Front (CH1) / Back (CH2) switch; then seek bar, play/pause, time, mute/volume and
  Full screen. Those rows flex to the same width as the video (the seek bar fills the available
  width; its drag mapping uses the laid-out element width). The channel switch loads the same clip basename on the other channel at the same
  playback position (disabled with a note when that channel has no matching clip).
- **Previous / Next**: navigate the current filtered, channel-specific clip list in display order
  (crossing date boundaries), no wrap (disabled at ends), preserving playing/paused state. If the
  current clip is hidden by filters, Next goes to the first visible clip and Previous to the last.
- **Full screen**: Full screen button or F11 enters OS borderless fullscreen; Esc exits. Shows only
  the video plus a bottom overlay bar (play/pause, time, seek, Previous/Next, Front/Back, Exit
  fullscreen). The bar auto-hides after ~3 s while playing, reappears on mouse movement, and stays
  visible when paused or on entry. Filters and selection stay intact on return.
- **Telemetry panel**: from the clip's `.NMEA`, for the current playback position: UTC time and
  date, latitude/longitude (decimal degrees), speed (km/h), heading (degrees), altitude (m, from
  GGA), satellites and fix quality/HDOP when present. With no `.NMEA` file it says "No GPS data".
- **Map**: a single OpenStreetMap tile map showing the clip's track polyline, a marker at the
  current playback position, zoom buttons and drag-to-pan, with "© OpenStreetMap contributors"
  attribution. Tiles are cached under the user cache dir and fetched with a descriptive
  User-Agent. With no network it still shows the track and marker over a blank background and
  says tiles are offline.
- **About window**: an **About** button in the toolbar opens a separate window styled like GNOME
  About: app icon, name "Dashcam Player", version (tagged builds show `Version <CARGO_PKG_VERSION>`;
  untagged builds show `Version <short commit hash>`; falls back to `CARGO_PKG_VERSION` without
  git metadata), short description, and link rows (GitHub repository, contributors, issues, MIT
  license) plus a Rust/Rune credit.
  Clicking About while it is open focuses the existing window; Esc closes it.
- **Export clip window**: the **Export clip** button in the Videos controls opens a separate
  window for the selected clip, pausing the main player. It contains a preview player and a
  draggable timeline with Start/End handles and a playhead (click/drag the timeline or use
  Set start / Set end / Full clip; handles clamp so the range stays at least 0.2 s). Play preview
  loops playback inside the selected range; Space/Left/Right control preview; Esc or Close closes
  the window and stops preview. The Export panel has a file name field, format (MP4, MKV, WMV),
  resolution (Original, 1440p, 1080p, 720p, 480p) and folder picker (default `~/Videos`).
  A **Blur sensitive info** toggle (default off) with a **Blur strength** slider (0–100%, default
  50%) controls a privacy blur: enabling it overlays a draggable, corner-resizable rectangle above
  the preview video (normalized to the video frame; default covers the lower-left telemetry area,
  minimum 4% of each dimension), with a `Blur` label and corner handles; the rectangle uses Rune
  backdrop blur scaled to the strength so the preview shows the blurred video beneath it.
  Exporting requires external `ffmpeg` on `PATH` (not linked or bundled with the app; the `.deb`
  declares it as a package dependency, other packages need it installed separately) and runs it
  in the background with progress: MP4/MKV use H.264 (`libx264`, CRF 20,
  `veryfast`) + AAC; WMV uses `wmv2` + `wmav2`; non-Original resolutions scale height with
  `scale=-2:<height>`; input video stream 0 and optional audio stream 0 are trimmed with `-ss` and
  `-t`. When blur is enabled, a `filter_complex` splits the (scaled) video, crops the normalized
  rectangle (`crop=w=iw*W:h=ih*H:x=iw*X:y=ih*Y`), blurs the crop with
  `boxblur=luma_radius=max(1\,min(h\,w)*strength*0.2):luma_power=2`, and overlays it back at the
  same position (`overlay=x=W*X:y=H*Y:shortest=1`), mapping `[v]` as the output video. Existing
  output files are not overwritten; invalid names, missing folders, and missing external `ffmpeg`
  are reported in the window.
- **Position mapping**: playback position `t` of duration `d` maps to NMEA index
  `t / d * (n - 1)`, linearly interpolated between neighboring fixes (same approach as Pelsee's
  player, independent of the clock offset between filename and UTC). At end of clip the last fix
  is shown.
- **Headless CLI** on the same binary (for `rust-anything spec check` and quick checks):
  - `dashcam-player scan <root> [--channel ch1|ch2] [--json]` — list clips grouped by date.
  - `dashcam-player nmea <file> [--json]` — parse an `.NMEA` file and print its fixes/summary.
  - `dashcam-player position <nmea> --t <sec> --duration <sec> [--json]` — telemetry at a time.
  - `dashcam-player devices [--json]` — list mounted removable drives.
  - default (no subcommand) launches the GUI.
- Exit codes: 0 success; 1 runtime failure (missing path, unreadable file, bad NMEA, no display);
  2 bad usage.
- **CLI contract** (exact JSON, pretty-printed with 2-space indent, fields in the order shown,
  trailing newline; paths in messages exactly as given on the command line):
  - `scan --json`:
    `{"videos":[{"date":"YYYY-MM-DD","clips":[{"name":"REC-…","folder":"normal|event","time":"HH:MM:SS","channels":["ch1","ch2"],"nmea":["ch1"]}]}],"photos":[{"date":"YYYY-MM-DD","photos":[{"name":"IMG-…","time":"HH:MM:SS","channels":["ch1","ch2"]}]}]}`.
    Dates newest first, clips/photos by time then name ascending; `channels`/`nmea` sorted
    `ch1` before `ch2`; `name` is the basename without extension. `--channel` filters clip and
    photo entries to those present on that channel (the `channels` array still lists all).
  - `nmea --json`: `{"fixes":[{…}]}`; each fix has `time` (`HH:MM:SS` UTC), `date`
    (`YYYY-MM-DD`), `lat`, `lon` (decimal degrees, 6 decimals, N/E positive), `speed_kmh`
    (2 decimals; knots × 1.852), `heading_deg` (2 decimals), `altitude_m`, `satellites`,
    `hdop`, `fix_quality` — the last four are `null` when no matching GGA sentence exists.
  - `position --json`: one interpolated fix object, same fields as above. `fraction =
    clamp(t / duration, 0, 1)`; `idxf = fraction × (n − 1)`; lat/lon/speed/heading interpolated
    linearly between floor/ceil fixes; time/date/altitude/satellites/hdop/fix_quality come from
    the nearest fix (ties go to the later fix).
  - `devices --json`: `{"devices":[{"source":"/dev/sdb1","mount":"/media/user/LABEL"}]}`, sorted
    by mount; only mounted filesystems whose block device is marked removable.
  - NMEA parsing: malformed lines and unsupported sentence types are skipped; only `RMC` with
    status `A` counts as a fix; GGA is matched by timestamp. Checksums are strictly validated
    when the file has at least one valid RMC/GGA checksum. Pelsee's real card writes nonstandard
    checksums on every RMC/GGA sentence (while GSA/GSV/VTG match), so when none of a file's
    RMC/GGA checksums match, well-formed RMC/GGA lines are accepted.
  - Errors go to stderr prefixed `dashcam-player: `, one line. Missing root:
    `cannot read <path>: <os error>`; no media: `no Pelsee media found in <path>`; no fixes:
    `no valid GPS fixes in <file>`; bad usage: `scan requires <root>`,
    `--duration must be greater than 0`, `unknown command '<name>'`.

## Errors

- Missing or unreadable source folder: message naming the path, nonzero exit.
- Source with no `CH*/REC-*.TS` clips: "No Pelsee videos found", no crash.
- Clip with no `.NMEA`, or NMEA with no valid RMC fix: clip still plays; telemetry/map show
  "No GPS data"; CLI reports an explicit error/empty result.
- Malformed NMEA lines, bad checksums and unsupported sentence types are skipped; a valid fix
  before/after them is still used. A file with no valid fix is an error for `nmea`/`position`.
- Missing GStreamer MPEG-TS decoder at runtime: player shows an error message, app does not crash.
- Offline tile fetch: keep cached tiles, show blank tiles + "offline" note; never block playback.
- Missing other-channel clip on toggle: keep current playback untouched, show unavailable note.
- Missing external `ffmpeg` or failed export: the Export clip window shows an error message; the app does
  not crash.

## Out of scope

- Tested Windows/macOS support (packages are built on CI but untested; USB detection is Linux-only).
- Photo editing/export, event bookmarks, merging clips, broader video editing, routing.
- Map providers other than OpenStreetMap; search, routing, turn-by-turn.
- Multi-camera simultaneous playback, thumbnail filmstrips, multi-window.
- Editing files on the card; any cloud service; accounts.
- A local server or web UI.

## Open questions

- [x] UI framework: Rune or GPUI? (Recommend Rune: built-in video/audio player, thumbnails and
      headless PNG/tree snapshots; GPUI has no media playback and would need a hand-rolled
      GStreamer + GPU texture pipeline.): Rune.
- [x] Scan both `Normal` and `Event` clip folders, ignoring `Photo`? (Recommend yes.): Scan
      `Normal` + `Event` clips and also include `Photo/` in a separate Photos tab/tab bar so
      stills can be viewed; CH1/CH2 selection applies to photos too.
- [x] Is Linux-only for this first version OK? (USB detection and file dialog target Linux; build
      and UI stay portable.): Yes, Linux first.
- [x] Is the proposed playback-to-NMEA mapping (fraction of clip duration, interpolated) OK?
      (Recommend yes; matches Pelsee on test data.): Yes, fraction of duration with linear
      interpolation.
- [x] Should selecting a clip on CH1 be able to switch to CH2 at the same playback time?
      (Recommend yes, as described under Outputs.): Yes; same time, or keep playback and show a
      "not available on Back camera" notice when the other channel lacks the clip.
