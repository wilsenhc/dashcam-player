# Product

<!-- impeccable:product-schema 1 -->

## Platform

desktop (native Linux desktop app; written in Rust with the Rune UI framework)

## Stack

Rust (edition 2024), Rune UI framework from Anomaly (`anomalyco/rune`), GStreamer for MPEG-TS
playback on Linux, OpenStreetMap raster tiles cached locally.

## Users

Drivers and owners reviewing their own dashcam footage at a Linux desktop, usually from a mounted
USB drive or card folder. Their job is to find a clip or photo quickly by date, watch Front/Back
cameras, and read the clip's NMEA telemetry and map position.

## Product Purpose

A simplified desktop viewer for Pelsee dashcam cards: choose a mounted USB drive or folder, browse
clips and photos grouped by date, play one clip at a time, switch Front (CH1) / Back (CH2), and
see the clip's telemetry and position. Success is reviewing a trip quickly and locally with no
account or cloud service.

## Positioning

A focused desktop player for Pelsee dashcam card layouts — `Normal/`, `Event/` and `Photo/` with
`CH1`/`CH2` MPEG-TS clips and matching `.NMEA` telemetry — with date/Event/TLP filters, synced
telemetry and OpenStreetMap. It may work with other brands that use the same card layout, but that
is not guaranteed.

## Operating Context

Footage is stored on a mounted removable drive or card folder:

- `Normal/CH1`, `Normal/CH2`, `Event/CH1`, `Event/CH2`: `REC-YYYYMMDD-HHMMSS[TLP].TS` clips with
  matching `.NMEA` files (CH1 = Front, CH2 = Back).
- `Photo/CH1`, `Photo/CH2`: `IMG-YYYYMMDD-HHMMSS.jpg` stills.

Used at a desk on a Linux desktop (Wayland or X11). Internet access is only used for
OpenStreetMap tiles; everything else is local.

## Capabilities and Constraints

Confirmed functionality: USB-drive/folder source picker; date-grouped video and photo lists;
filters for date, Event (Saved) only, and TLP (`All` / `Hide TLP` / `TLP only`); single video player
with 16:9 default area (drag handle for manual height), Previous/Next navigation, Front/Back
switch, seek bar, mute/volume, full screen (F11/Esc); NMEA telemetry panel; OpenStreetMap map with
track, marker, zoom/pan; **Export clip** window with a draggable timeline (Start/End range),
looping preview player, optional privacy blur (draggable/resizable rectangle with adjustable
strength, default 50%), and export to MP4/MKV/WMV at Original/1440p/1080p/720p/480p with a
chosen filename and folder using external `ffmpeg`; headless CLI subcommands (`scan`, `nmea`,
`position`, `devices`).

Constraints: Linux-first; MPEG-TS playback needs GStreamer runtime plugins (`tsdemux` from
`gstreamer1.0-plugins-bad`, HEVC decoding from `gstreamer1.0-libav`); **Export clip** requires external `ffmpeg` on `PATH` (not linked into or bundled with the binary; the `.deb`
declares it, while `.AppImage`/`.dmg`/`.exe` need it installed separately); real dashcam footage
is not committed to the repository. GitHub Actions packages Linux `.deb`/`.AppImage`, plus macOS
`.dmg` and Windows `.exe` builds that are untested.

## Brand Commitments

- Display name: **Dashcam Player** (package/binary name `dashcam-player`).
- Compatibility wording: "for Pelsee dashcams" — may work with other brands that use the same
  card layout, not guaranteed.
- Documentation and specifications must not mention any other player application by name,
  inspiration, or reverse engineering.
- Voice: plain, concise, tool-first.
- License: MIT.

## Evidence on Hand

No icon or header assets existed before this pass. A real Pelsee test card exists outside the
repository and is used only for local verification; synthetic fixtures live under `spec/cases/`.

## Product Principles

1. Local-first and private: no accounts, no cloud, no telemetry.
2. Plain and predictable: native desktop controls that name their action.
3. Verification over claims: behavior covered by spec cases and unit tests; compatibility stated
   with honest uncertainty.
4. Focused scope: review dashcam footage and export a selected range; no general editing, merging or routing.

## Accessibility & Inclusion

Keyboard control for playback (space, arrows, mute, Front/Back, F11 fullscreen, Esc exit); dark
contrast-checked UI; no formal accessibility audit has been run.
