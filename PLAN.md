# ampli (working title: winamp-rs): License Analysis, Plan & Roadmap

_Drafted 2026-12-10. This is not legal advice._

---

## 1. License analysis

### What the source is under

`alexfreud/winamp` (default branch `community`) is a mirror of the source code that Llama Group published in
September 2024. Its `LICENSE.md` is the **Winamp Collaborative License (WCL) v1.0**, a custom license. It is
**not** an open-source license (it fails both the OSI and FSF definitions). Key terms, paraphrased:

| Section | What it says | What it means for a Rust port |
|---|---|---|
| 3 | You may view and study the code, and modify it for **private use only** | You can study it and build it for yourself |
| 4 | Contributions are assigned to Winamp | Anything you contribute upstream belongs to them |
| 5 | **No distribution of modified versions (source or binary), no forks.** Only the official maintainers may distribute | **A published port is prohibited** |
| 6 | No sublicensing | You cannot relicense a port under MIT, GPL or similar |
| 10 | Breaking the terms ends the license, and you must destroy all copies | Breaking the terms carries real consequences |
| 17 | Belgian law, Brussels courts | |

Aggravating facts:
- Llama Group **withdrew the official repository in October 2024**. Mirrors like `alexfreud/winamp` carry no
  clearer rights than the original, and the rights may be weaker now.
- The release contained third-party code (Intel IPP, DirectX SDK, Dolby/Fraunhofer codec pieces, SHOUTCAST
  components, and code that reportedly had GPL problems). Llama Group may not have had the right to license
  all of it, even under the WCL.
- "Winamp", the llama, and the original default skin ("Base Skin") are **trademarks and copyrighted assets**
  of Llama Group.

### Verdict

| Scenario | OK? |
|---|---|
| Line-by-line or file-by-file **translation** of the WCL code into Rust, published (GitHub, crates.io, binaries) | **No.** A translation is a derivative work, and the WCL bans distributing it |
| The same translation kept strictly private on your own machine | Technically allowed by Section 3, but pointless and fragile |
| An **original, clean-room** Rust media player that behaves like Winamp 2.x and loads classic `.wsz` skins | **Yes**, this is the viable path. Behavior, UI concepts and file formats are not copyrightable. Webamp (MIT) is a well-known precedent |
| Calling the project "Winamp", shipping the Base Skin, or using the llama logo | **No.** Use your own name and your own default skin |

**Recommendation:** treat this as a **clean-room reimplementation**, not a port.
1. Do **not** copy, translate or closely paraphrase code from the WCL repo. Ideally don't read it while you write
   code. If you consult it at all, use it only for documented behavior.
2. Work from public specifications instead: the classic skin format docs, Webamp's source (MIT, a reusable
   reference), the Winamp 2 plugin SDK headers as interface descriptions, and the codec specs.
3. Pick a project name without "Winamp" in it (for example, `llamp`, `wsz-player` or `amp-rs`). Keep "winamp-rs"
   as a private working title at most.
4. License your own code under **MIT OR Apache-2.0** (the Rust convention) or GPL-3.0. Check the licenses of
   your dependencies (see §3).
5. Ship your own default skin. Users can load third-party `.wsz` skins themselves. Most community skins are
   copyrighted by their authors, so don't bundle them without permission.

---

## 2. Scope: what "Winamp" means for this project

Target **Winamp 2.x classic behavior**, the iconic part that's feasible for a hobby project:
- Main window, Equalizer, Playlist editor, all pixel-skinned and dockable/snappable, plus "windowshade" mode
- Classic skin (`.wsz` = zip of BMPs, `pledit.txt`, `viscolor.txt`, `region.txt`, cursors)
- Spectrum and oscilloscope visualizer
- 10-band EQ, preamp, crossfade/gapless
- Playlists (M3U/M3U8/PLS), ID3/Vorbis tags, internet radio streams (Icecast/SHOUTCAST protocol)

Out of scope at first (or never): Modern/Freeform skins (Wasabi/MAKI), Media Library, CD ripping/burning,
video, device sync, and the Winamp 3/5 plugin ABI.

---

## 3. Proposed Rust stack

| Concern | Crate(s) | License |
|---|---|---|
| Decoding (MP3, FLAC, Vorbis, WAV, AAC/ALAC, Opus via add-on) | `symphonia` | MPL-2.0 |
| Audio output | `cpal` | Apache-2.0 |
| Resampling | `rubato` | MIT |
| EQ (biquad peaking filters) | `biquad` or hand-written | MIT/Apache |
| FFT for the visualizer | `rustfft` / `realfft` | MIT/Apache |
| Windowing | `winit` | Apache-2.0 |
| Pixel blitting (skins are pixel art, so no GPU UI toolkit) | `softbuffer` or `pixels` | MIT/Apache |
| Skin loading | `zip`, `image` (BMP), custom `.txt`/`.cur` parsers | MIT/Apache |
| Tags | `lofty` | MIT/Apache |
| Streams | `reqwest` (blocking/ureq) plus ICY metadata parser | MIT/Apache |
| Media keys / OS integration | `souvlaki` | MIT |
| Config | `serde` + `toml` | MIT/Apache |
| Plugins (later) | `libloading`, `abi_stable` | MIT/Apache |
| Installers | `cargo-packager` (build tool only); `winresource` for the exe icon | MIT/Apache |
| MilkDrop-style visuals (optional) | `projectm` bindings | **LGPL-2.1**, dynamic link only |

Note: `symphonia` is MPL-2.0. That's fine for an MIT/Apache app, since MPL is file-level copyleft, but any
changes you make to Symphonia's own files must stay MPL.

---

## 4. Architecture

```
crates/   # each crate is named ampli-<name>, e.g. ampli-core
  core/        # pure logic: playlist model, player state machine, config. No I/O, unit-tested
  audio/       # decode thread → DSP chain (EQ, preamp, crossfade) → ring buffer → cpal callback
  skin/        # .wsz parser → typed Skin struct (sprites, colors, regions); no rendering
  ui/          # winit windows, hit-testing, sprite renderer, docking/snapping
  vis/         # FFT + oscilloscope analysis fed from the audio tap
  plugins/     # (phase 5) stable Rust plugin ABI
app/           # binary: wires everything together
```

Key design rules:
- **Real-time-safe audio callback.** No allocations or locks in the cpal callback. Use an SPSC ring buffer
  (`rtrb` or `ringbuf`).
- **Command/event bus** between UI and audio (`crossbeam-channel`). The UI never touches decoder state directly.
- **Skin data and rendering are separate**, so you can test skin parsing headless against a corpus of `.wsz` files.
- **Sprite coordinates live in one data table.** Derive them from the public skin spec / Webamp's MIT sprite
  map, with attribution.

---

## 5. Roadmap

### Phase 0: Foundations (≈1 week)
- [x] Name: **ampli**; license: MIT OR Apache-2.0; `git init` and Cargo workspace
- [x] CI: `cargo fmt`, `clippy -D warnings`, tests on Windows/Linux/macOS
- [x] Write `CLEAN_ROOM.md`: no code from the WCL repo, list the allowed references
- [ ] Collect a test corpus: sample audio in each codec, plus ~20 freely licensed `.wsz` skins (`corpus/` is set up; files still to collect)

### Phase 1: Headless player (2–3 weeks)
- [x] `audio`: decode with symphonia → resample (rubato) → cpal output; play/pause/stop/seek
- [x] Gapless playback; volume and balance
- [x] 10-band EQ + preamp (60, 170, 310, 600, 1k, 3k, 6k, 12k, 14k, 16k Hz)
- [x] `core`: playlist model, shuffle/repeat, M3U/PLS load/save
- [x] Tag reading (title/artist/album via symphonia; switch to lofty when tag *writing* is needed)
- [x] Line-based CLI frontend (z/x/c/v/b keys, seek, EQ, shuffle/repeat). **Milestone reached: a usable terminal music player**
- [ ] Optional: `ratatui` TUI with a live position display
- [ ] Test corpus: MP3/FLAC/Ogg/AAC decode tests (no encoders on the dev machine; WAV is covered by generated files)
- [ ] Surround → stereo downmix (currently extra channels are dropped)

### Phase 2: Skin engine + main window (3–4 weeks)
- [x] `.wsz` parser: BMP sheets (archive or folder, nested/mixed-case names), `viscolor.txt`, `pledit.txt`,
      `region.txt` (parsed); missing or broken sheets fall back to the built-in skin
- [ ] Apply `region.txt` (non-rectangular windows) and skin cursors (`.cur`)
- [x] Your own default skin (original art, drawn in code, original 4×5 pixel font)
- [x] Borderless winit window, softbuffer sprite renderer, 2× scaling ("double size", Ctrl+D or the clutter-bar D)
- [x] Main window: transport buttons, seek/volume/balance sliders, bitmap-font scrolling title, time digits
      (`numbers.bmp` / `nums_ex.bmp`, click for remaining time), mono/stereo, kbps/kHz, shuffle/repeat, EQ/PL toggles
- [x] Window dragging; windowshade mode (Ctrl+W or the title-bar button)
- [x] Drag and drop: audio files/folders/playlists replace the playlist; `.wsz` files switch skin
- [x] File dialog for the eject button; options menu (done in phase 3)
- [x] Visualizer (done in phase 4)
- [ ] `region.txt` window shapes and skin cursors
- **Milestone: plays music with a classic skin loaded** (`ampli --skin file.wsz music/`). Verified with the
  built-in skin and generated test archives; still to verify against real-world `.wsz` skins

### Phase 3: EQ + Playlist windows (3 weeks)
- [x] Equalizer window: preamp and 10 band sliders, on/auto, response graph, windowshade with volume/balance
- [x] Presets: original built-in set; import/export of classic `.eqf` preset files (imports are kept between runs)
- [x] Playlist editor: resizable in 25×29 steps, scrolling (wheel, scrollbar, arrows), click/Ctrl/Shift selection,
      double-click to play, drag to reorder, Delete/Enter/arrows/Ctrl+A, files dropped on it are appended
- [x] Bottom-bar menus: add (file, folder; URL is phase 4), remove (all, crop, selected, missing, duplicates),
      select (invert, none, all), misc (sort by title/file name/path, reverse, randomize, file info), list (new, save, load)
- [x] Running time, mini transport, windowshade mode; original proportional list font, in the skin's `pledit.txt` colors
- [x] Popup menus (main options, EQ presets, sort, remove misc) in their own window
- [x] Docking: windows snap to each other and to screen edges; windows touching the main window move with it and
      stay attached through windowshade and double size
- [x] Settings kept between runs: window positions/state, skin, volume, balance, shuffle/repeat, EQ, the playlist
- [x] Keyboard shortcuts in every window (Alt+G equalizer, Alt+E playlist); media keys while an ampli window is focused
- [x] Global media keys (when another app has the focus): done in phase 4 through the system media controls
- [ ] "Auto" EQ (per-track presets) is stored and shown but has no effect yet
- **Milestone: the three classic windows work together.** Verified live on Windows (docking, snapping, resize,
  shade, double size, presets popup, double-click play, settings restore); not yet tested on Linux or macOS

### Phase 4: Visualizer & polish (2 weeks)
- [x] Audio tap → FFT → classic spectrum analyzer (thick/thin bars, peaks, falloff speeds) and oscilloscope, in the
      skin's `viscolor.txt` colors; click the display to switch modes, right-click for its menu
- [x] Internet radio: HTTP/HTTPS streams (MP3, AAC, Ogg, FLAC, WAV), `.pls`/`.m3u` station links, ICY metadata
      titles, 2 s prebuffer; "Add URL" / Ctrl+L box (offers an address from the clipboard); URLs on the command
      line and in playlists
- [x] Crossfade on automatic track changes (equal-power, 1–10 s); ReplayGain (track/album, preamp, clip prevention)
- [x] Context menus (right-click any window, playlist entries, visualizer), submenus, preferences window,
      "about", always on top, snapping on/off
- [x] Skin browser: the skins menu lists the `skins` folder in the config folder; skins switch live
- [x] System media controls (souvlaki: Windows SMTC, MPRIS, macOS): global media keys and the OS overlay
- [ ] Stream titles appear about 2 s before their song is heard (the decoder reads ahead); old Shoutcast v1
      servers that answer `ICY 200 OK` instead of HTTP are not supported; no reconnect after a dropped stream
- [ ] Crossfade applies to automatic transitions only (not to manual next/previous, not into streams)
- **Milestone: polished everyday player.** Verified live on Windows: analyzer and oscilloscope, context menu and
  submenus, preferences (saved between runs), a local ICY stream with changing titles, crossfade between two files.
  Not verified live: global media keys from another application (the controls start without errors), the skins
  folder menu, real internet stations (tested against local servers only), Linux and macOS

### Phase 5: Extensibility (open-ended)
- [ ] Rust plugin API (input, DSP, visualization, general) with `abi_stable`
- [ ] Optional: projectM / MilkDrop window (LGPL, dynamically linked)
- [ ] Optional (Windows only, advanced): host classic Winamp 2 `in_*.dll` / `dsp_*.dll` plugins by implementing
      the publicly documented plugin SDK interface. This is interoperability work, so write it from SDK docs,
      not from WCL source

### Phase 6: Release
- [x] Installers with cargo-packager (chosen over cargo-dist, which makes no `.app`/`.dmg` or AppImage): NSIS
      installer and a portable zip on Windows, `.deb` and AppImage on Linux, `.app` in a `.dmg` on macOS. Built by
      `.github/workflows/release.yml` on a `v*` tag into a draft GitHub release (or as artifacts when run by hand)
- [x] App icon drawn in code (`ampli-skin/src/icon.rs`; files in `assets/icons/` are generated), embedded in
      `ampli.exe` with version info, and set on the windows at runtime
- [x] Release builds on Windows open no console; `--help` and errors still print in the launching terminal, and
      `--cli` opens its own console window
- [x] Docs: README with screenshot (generated by an example), install steps per OS, keys, settings folders,
      building and releasing; the trademark disclaimer (README and About box)
- [ ] First run of the release workflow. The installers have not been built yet: NSIS could not be downloaded
      locally (TLS-intercepting proxy), and the Linux/macOS formats need those systems
- [ ] Code signing (Windows Authenticode, Apple Developer ID + notarization); until then SmartScreen and
      Gatekeeper warn on first launch (README explains the workaround)
- [ ] Intel Mac build (only Apple silicon is built now); Linux on ARM

---

## 6. Risks

| Risk | Mitigation |
|---|---|
| Accidental derivative work | Clean-room rule, no WCL code in the repo, keep a reference log |
| Trademark complaint | No "Winamp" in name or branding, no Base Skin, no llama logo |
| Skin rendering edge cases (thousands of quirky skins) | Corpus-based snapshot tests (render → PNG → compare) |
| Audio glitches | RT-safe callback, generous ring buffer, xruns logged in debug builds |
| Cross-platform shaped windows (`region.txt`) | Start rectangular; add per-OS transparency later |
