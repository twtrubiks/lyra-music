<p align="center">
  <img src="docs/images/logo.png" alt="Lyra Music" width="140" />
</p>

# Lyra Music

English | [繁體中文](README.md)

[![CI](https://github.com/twtrubiks/lyra-music/actions/workflows/ci.yml/badge.svg)](https://github.com/twtrubiks/lyra-music/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/twtrubiks/lyra-music)](https://github.com/twtrubiks/lyra-music/releases)
[![AppImageHub](https://img.shields.io/badge/AppImageHub-listed-blue.svg)](https://appimage.github.io/Lyra_Music/)
[![GPUI Kit](https://img.shields.io/badge/GPUI_Kit-1-6e56cf.svg)](https://github.com/longbridge/gpui-kit)
[![Rust](https://img.shields.io/badge/Rust-dea584.svg)](https://www.rust-lang.org/)
[![rodio](https://img.shields.io/badge/rodio-0.23-e2603a.svg)](https://github.com/RustAudio/rodio)

A Linux desktop music player written entirely in Rust, with a [GPUI Kit](https://github.com/longbridge/gpui-kit) interface (GPU-rendered, no WebView). Fully local playback; the core never depends on an online service. The only network feature is the user-triggered online lyrics search.

## Which version to use

From 0.2 the interface was rewritten from Tauri 2 + Svelte 5 (WebView) to GPUI.

| Your system | Recommended version | Where to get it |
| --- | --- | --- |
| Linux | 0.2 or later (this branch) | [GitHub Releases](https://github.com/twtrubiks/lyra-music/releases/latest) |
| macOS, Windows | 0.1.10 (the Tauri version) | [v0.1.10](https://github.com/twtrubiks/lyra-music/releases/tag/v0.1.10); source on the [`tauri` branch](https://github.com/twtrubiks/lyra-music/tree/tauri) |

- **On Linux, use 0.2**: on the same machine and the same 5000-track library it uses about a third of the memory of 0.1.10 (101 MB against 292 MB), starts about 2.8 times faster, and uses about a third less CPU while playing. Figures and method are in the [performance comparison](docs/performance.md) (in Chinese). The library, covers and logs stay in the same data directory, so nothing needs importing again; interface settings such as language, sort order and column widths do not carry over.
- **On macOS and Windows, stay on 0.1.10 for now**: 0.2 has not been verified on either, and the system tray and packaging exist only for Linux. 0.1.10 gets no new features.

## Screenshots

![Main Interface - Music Library & Player](docs/images/main-player-library.png)

![Mini Player Mode](docs/images/mini-player.png)

![Main Interface - Lyrics](docs/images/main-player-lyrics.png)

## Why Lyra Music?

Lyra's design principles:

**Zero-dependency startup** -- The audio engine uses [rodio](https://github.com/RustAudio/rodio) (pure Rust), requiring no GStreamer, MPV, or FFmpeg. Just download the binary and run.

**Lightweight, not limited** -- A single executable with no browser engine and no JavaScript runtime. Yet it retains the features most users actually need: Gapless Playback, resume playback, playlist management, metadata editing, and System Tray.

**Your music stays on your machine** -- No telemetry (no background data collection or transmission), no accounts, no automatic network access. The only request ever sent is the LRCLIB lookup when you click "search lyrics online", carrying just artist, title, album and duration. MIT licensed, fully transparent source code.

## Download

Get the AppImage from **[GitHub Releases](https://github.com/twtrubiks/lyra-music/releases/latest)**:

```bash
chmod +x lyra-music-*.AppImage && ./lyra-music-*.AppImage
```

The AppImage contains only the executable. The system needs ALSA (`libasound2`), `libxkbcommon-x11-0` and a Vulkan driver (`mesa-vulkan-drivers`).

## Technical Architecture

Further reading: [Why Rust](docs/why-rust.md)

| Layer            | Technology                 | Description                                                                |
| ---------------- | -------------------------- | -------------------------------------------------------------------------- |
| Interface        | GPUI Kit 1 (GPUI 0.3)      | GPU-rendered native interface; state and views are Rust                    |
| Audio Engine     | rodio 0.23                 | Pure Rust, no need for system audio frameworks such as GStreamer or MPV    |
| Metadata Parsing | lofty 0.26                 | Read/write ID3/Vorbis/MP4 tags and cover art                               |
| File Watching    | notify 9                   | Detects folder changes and updates the music library                       |
| Database         | SQLite (rusqlite, bundled) | WAL mode, schema migrations                                                |
| Online Lyrics    | ureq 3 (rustls)            | Manual LRCLIB search; synced lyrics are cached as a `.lrc` sidecar         |
| System Tray      | ksni 0.3                   | StatusNotifierItem over D-Bus, no GTK                                      |
| Media Controls   | souvlaki 0.9               | MPRIS                                                                      |
| Testing          | cargo test                 | Unit tests for the pure logic, integration tests for the backend           |

## Key Features

**Local music playback** -- Supports MP3, FLAC, WAV, OGG, M4A, and AAC formats. The audio engine is based on rodio with full play / pause / stop / seek controls. Volume uses quadratic curve mapping (UI 0.5 maps to actual 0.25) for a more natural listening experience.

**Gapless playback** -- Pre-decodes the next track and appends it to the same sink for seamless transitions. Does not require matching sample rates between consecutive tracks.

**Playlists & resume playback** -- Create, edit, and delete playlists with drag-and-drop reordering. Each playlist records the last played track ID and position in seconds, automatically restoring playback progress when switching playlists.

**Mini Player + System Tray** -- Press `m` to switch to a compact 420x80 window (GPUI has no API to keep an existing window on top, so it does not stay above other windows). System tray supports Play/Pause, previous, next, show window, and quit. After the window is closed the app keeps playing from the tray; on a desktop without a tray, closing the window quits.

**All-Rust architecture** -- Interface and backend share one process; there is no IPC. Playback state lives in an `AppModel` that is not tied to the window, so closing and reopening the window only rebuilds the views. Anything that touches the database or the disk runs on a background thread.

Other features:

- Time-synced scrolling lyrics and online lyrics search (LRCLIB) -- see [Lyrics](#lyrics) for how to get them
- Artist / Album browse views (grid covers, search filtering, detail views)
- Track metadata editing (title, artist, album written back to file)
- Real-time folder watching (add/modify/delete automatically syncs music library; same-filesystem moves/renames preserve play stats and playlist membership; watched folders can be added, viewed and removed without affecting imported tracks, with missing paths flagged)
- Library folders are reconciled at startup: files added while the app was closed are imported and tracks whose files are gone are removed (nothing is removed when a folder is missing or a drive is not plugged in)
- Column header sorting (preferences persisted), right-click the header to hide columns, play count tracking (Most Played ranking view)
- Recursive music library scanning with automatic metadata reading and cover art caching
- Playback modes (loop/repeat-one/shuffle), instant search filtering, multi-select operations, context menu, drag-and-drop import (dropping onto an open playlist also adds the tracks to it)
- MPRIS: desktop media controls (the KDE media widget, keyboard media keys) show the current track and control play/pause, previous and next
- Traditional Chinese / English interface (follows the system locale by default, switchable from the sidebar)

## Lyrics

Press `l` while a track is playing (or click the Lyrics button on the player bar) to open the lyrics panel. Lyrics sources, in priority order:

1. **Sidecar `.lrc` file** -- same directory and filename as the audio file, UTF-8 encoded:

   ```text
   ~/Music/
   ├── Artist - Song.mp3
   └── Artist - Song.lrc
   ```

2. **Embedded lyrics tags** -- lyrics stored in the file itself (e.g. USLT for MP3, LYRICS for FLAC).
3. **Online search (LRCLIB)** -- when neither exists, the lyrics panel shows an online search button; plain-text lyrics can also be upgraded to a synced version. Synced hits are automatically saved as a sidecar `.lrc` (never overwriting existing files), so they work offline afterwards.

Notes:

- Online search matches by artist + title + duration, so missing or incorrect tags yield no results -- **right-click the track -> "Properties" -> "Edit"** to fix the title/artist/album (written back to file), then search again; the search button is hidden when the artist tag is missing.
- `.lrc` files must be UTF-8; other encodings (GBK/Big5) are ignored, falling back to embedded tags.
- Synced lyrics scroll with playback; plain-text lyrics are shown statically. The dot on the Lyrics button: gray = plain text, red = synced.

## Prerequisites

- [Rust toolchain](https://rustup.rs/) (rustup, Rust 1.100+)
- A Vulkan driver (already present on most desktops; `mesa-vulkan-drivers` for Mesa)

Building on Debian/Ubuntu needs:

```
sudo apt install build-essential pkg-config libssl-dev libasound2-dev libdbus-1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev \
  libxcb1-dev libfontconfig1-dev libfreetype-dev libzstd-dev
```

## Installation & Running

```bash
cargo run                     # Development
cargo build --release         # Production build: target/release/lyra-music
scripts/build-appimage.sh     # Package an AppImage (needs appimagetool, see the script header)
```

The library, covers, settings and logs live in `~/.local/share/com.lyra.music/`. During development, `LYRA_DATA_DIR=/some/dir cargo run` points the app at another directory and leaves your real library alone.

## Testing

```bash
cargo test                          # Unit tests + backend integration tests (audio tests skipped by default)
cargo test --features audio-tests   # Including audio tests (requires an audio device)
cargo fmt --check                   # Formatting
cargo clippy -- -D warnings         # Lint (pedantic)
```

The interface can be scripted against the real window with the GPUI Kit driver (click, type, query elements):

```bash
printf 'click label:Shortcuts\nfind role:button\n' | \
  LYRA_DATA_DIR=/tmp/lyra-dev GPUI_KIT_DRIVER=stdin cargo run --features driver
```

## Keyboard Shortcuts

All shortcuts are disabled when an input field is focused.

| Key                                                                        | Action                                                              |
| -------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| `Space`                                                                    | Play / Pause                                                        |
| `ArrowLeft` / `ArrowRight`                                                 | Rewind / Fast-forward 5 seconds                                     |
| `ArrowUp` / `ArrowDown`                                                    | Increase / Decrease volume by 5% (when track list is not focused)   |
| `n` / `p`                                                                  | Next / Previous track                                               |
| `s`                                                                        | Toggle shuffle                                                      |
| `r`                                                                        | Toggle repeat mode (off / repeat-all / repeat-one)                  |
| `m`                                                                        | Toggle Mini Player                                                  |
| `l`                                                                        | Toggle lyrics panel                                                 |
| `Escape`                                                                   | Close lyrics panel / Exit Mini Player                               |
| `Ctrl+F`                                                                   | Focus search box                                                    |
| `Ctrl+J`                                                                   | Go to the playing track (or click the track info in the player bar) |
| `←` `→` / `PageUp` `PageDown` / `Home` `End` with the progress bar focused | Seek 5 s, 30 s, or jump to start / end                              |
| `?`                                                                        | Show keyboard shortcuts help                                        |

**When track list is focused:**

| Key                                           | Action                                                                                                  |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `ArrowUp` / `ArrowDown`                       | Previous / Next track                                                                                   |
| `Shift+ArrowUp` / `Shift+ArrowDown`           | Extend selection up / down                                                                              |
| `Ctrl+A`                                      | Select all tracks                                                                                       |
| `Enter`                                       | Play focused track                                                                                      |
| `Home` / `End`                                | Jump to first / last track                                                                              |
| `Ctrl+Shift+ArrowUp` / `Ctrl+Shift+ArrowDown` | Move selected tracks up / down (within a playlist)                                                      |
| `Delete`                                      | Remove selected tracks (from the playlist in playlist view; from the library elsewhere, files are kept) |
| `Shift+Delete`                                | Move selected tracks to trash                                                                           |

**In playlist view:**

| Key                                           | Action                                             |
| --------------------------------------------- | -------------------------------------------------- |
| `Ctrl+Shift+ArrowUp` / `Ctrl+Shift+ArrowDown` | Move the current playlist up / down in the sidebar |

## Project Structure

```
src/
  main.rs                         # Entry point: logging, backend, tray, window
  app.rs                          # AppModel: library, playlists and play queue (not tied to the window)
  backend.rs                      # Everything the interface can ask the backend to do
  events.rs                       # Events from background threads to the interface
  ui/                             # Views (sidebar, track list, player bar, lyrics, browse, dialogs)
  logic/                          # Pure functions (play modes, queue, selection, sorting, shortcuts, lyrics parsing, formatting)
  i18n/                           # Interface translations (Traditional Chinese + English)
  audio/                          # Audio engine (rodio sink, gapless queue)
  scanner/                        # Folder scanning and file watching (walkdir, notify)
  metadata/                       # Metadata read/write and cover cache (lofty)
  storage/                        # SQLite database (schema migrations, WAL mode)
  service/                        # Import, batch delete
  models/                         # Data structures (track, playlist, player_state)
  settings.rs tray.rs media_controls.rs logging.rs paths.rs
tests/                            # Backend integration tests
packaging/ scripts/               # .desktop file, icon, AppImage script
```

## Logs

Errors and warnings (files skipped by a scan, folder watching failures, an audio device that cannot be opened, failed actions, panics) are written to `~/.local/share/com.lyra.music/logs/lyra.log`. Please attach it when reporting a problem.

The file is capped at 1 MB; when full it is renamed to `lyra.old.log` in the same directory (only that one is kept). Timestamps are UTC. The log contains file paths, so review it before sharing.

