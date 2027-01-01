![Dashcam Player](assets/readme-header.png)

Dashcam Player is a desktop app for reviewing footage from Pelsee dashcams. Choose a mounted USB
drive or a folder containing a Pelsee card, browse videos and photos grouped by date, and play
front and back clips alongside the clip's GPS telemetry and an OpenStreetMap map.

It may work with other dashcam brands that use the same card layout, but that is not guaranteed.

## Features

- Pick a mounted USB drive or choose a folder.
- Videos and Photos tabs, grouped by date.
- Filters: date dropdown, Event (Saved) only, and timelapse `[TLP]` (All / Hide / Only).
- Single player with Previous/Next, Front (CH1) / Back (CH2) switch, seek bar, mute/volume,
  resizable video area, and full screen (F11; Esc exits).
- Preview quality switch: **540p (fast)** sub-stream by default, or **Full** quality; a Settings
  window toggles hardware HEVC decoding (VA-API/NVDEC) for Full preview.
- Telemetry panel from the clip's `.NMEA` file: time, speed, heading, position, altitude,
  satellites, fix quality/HDOP.
- OpenStreetMap map with the clip's track and moving position marker (tiles cached locally).
- About window with the app icon, name, version, description and links to GitHub, contributors,
  issues and license.
- **Export clip** window with a timeline (drag Start/End handles), preview playback, and
  export to MP4, MKV or WMV at Original, 1440p, 1080p, 720p or 480p using external `ffmpeg`.
  Includes a privacy blur toggle with a draggable/resizable region and adjustable strength
  (default 50%).
- Local-first: no accounts, no cloud services; everything runs on your machine.

## Tested dashcams

- Pelsee S3 Touch

## Packages

GitHub Actions builds packages when you publish a GitHub release or run the **Release** workflow
manually (Actions → Release → Run workflow). Publishing a release attaches the generated packages
to that release as assets. To test packaging before publishing a release, run the workflow manually
from `main`; the packages are uploaded as workflow artifacts. Optionally pass `release_tag` to a
manual run to attach the artifacts to an existing release.

- `.deb` for Ubuntu/Debian (`dashcam-player_<version>_amd64.deb`)
- `.AppImage` for Ubuntu and other distributions
- `.dmg` for macOS (untested)
- `.exe` installer for Windows (untested)

The Linux desktop is the primary, tested platform. macOS and Windows packages are built from the
same Rune app but have not been tested yet. The `.deb` declares the GStreamer and ffmpeg packages
as dependencies; the AppImage still needs them installed on the system.

**External dependency:** the **Export clip** feature requires `ffmpeg` on `PATH`. `ffmpeg` is
not linked into or bundled with the app binary. The `.deb` installs it as a package dependency;
the `.AppImage`, `.dmg` and `.exe` require a separate `ffmpeg` installation. Preview playback and
the rest of the app do not use `ffmpeg`.

To build Linux packages locally, install the pinned Rune CLI and run `rune bundle`:

```sh
cargo install --git https://github.com/anomalyco/rune --rev 2b12aa6fcc994735b3c1fd2ca646ff4ee2f20c89 rune-cli --locked
rune bundle --format deb --format appimage
```

## Requirements

- Linux desktop (Wayland or X11)
- Rust toolchain (edition 2024)
- GStreamer runtime with MPEG-TS support
- `ffmpeg` on `PATH` — external dependency for **Export clip** only; it is not bundled
  with the app:

  ```sh
  sudo apt install gstreamer1.0-plugins-bad gstreamer1.0-libav ffmpeg
  ```

## Run

```sh
cargo build --release
./scripts/install-desktop.sh   # desktop entry + icons for the dock/panel (GNOME Wayland)
cargo run --release
```

`install-desktop.sh` installs `~/.local/share/applications/io.github.wilsenhc.dashcam-player.desktop`
and the hicolor icons for the current user, so the dock and app switcher show **Dashcam Player**
with its icon.
Re-run it if you move the project folder (the entry points at `target/release/dashcam-player`).

Then choose **USB device** or **Folder…** and select a card containing `Normal/`, `Event/` and
`Photo/`.

## Built with

Rust and [Rune](https://github.com/anomalyco/rune), the native UI framework from Anomaly.

## License

MIT — see [LICENSE](LICENSE).
