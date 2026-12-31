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
- Telemetry panel from the clip's `.NMEA` file: time, speed, heading, position, altitude,
  satellites, fix quality/HDOP.
- OpenStreetMap map with the clip's track and moving position marker (tiles cached locally).
- About window with the app icon, name, version, description and links to GitHub, contributors,
  issues and license.
- Local-first: no accounts, no cloud services; everything runs on your machine.

## Requirements

- Linux desktop (Wayland or X11)
- Rust toolchain (edition 2024)
- GStreamer runtime with MPEG-TS support:

  ```sh
  sudo apt install gstreamer1.0-plugins-bad gstreamer1.0-libav
  ```

## Run

```sh
cargo build --release
./scripts/install-desktop.sh   # desktop entry + icons for the dock/panel (GNOME Wayland)
cargo run --release
```

`install-desktop.sh` installs `~/.local/share/applications/dashcam-player.desktop` and the hicolor
icons for the current user, so the dock and app switcher show **Dashcam Player** with its icon.
Re-run it if you move the project folder (the entry points at `target/release/dashcam-player`).

Then choose **USB device** or **Folder…** and select a card containing `Normal/`, `Event/` and
`Photo/`.

## Built with

Rust and [Rune](https://github.com/anomalyco/rune), the native UI framework from Anomaly.

## License

MIT — see [LICENSE](LICENSE).
