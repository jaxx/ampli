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
| JSON for web APIs (phase 7) | `serde_json` | MIT/Apache |
| Podcast feeds (phase 7) | `feed-rs` | MIT |
| Discord Rich Presence (phase 7) | `discord-rich-presence` | MIT |
| Casting discovery/control (phase 7) | `mdns-sd`, `rust_cast`, `rupnp` | MIT/Apache, MIT, MIT |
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

### Phase 7: Beyond classic (planned 2026-12-11)
Features the classic player never had. Every source below uses an open, documented API, and all audio goes
through ampli's own pipeline, so EQ, visualizer, crossfade and ReplayGain keep working. These are built in, not
plugins; they can move behind the phase 5 plugin API later if that turns out useful.

**Decided against:** YouTube/YouTube Music, Spotify and Apple Music. Their audio is locked to their own apps (DRM,
or extraction that breaks the terms of service), so support would be unofficial, fragile and a legal risk.

#### 7.0 Groundwork
- [x] New crate `ampli-net`: the shared `ureq` agent (also used by the stream player now), `ampli/<version>`
      User-Agent, timeouts, JSON (`serde_json`), URL encoding, and a response cache in the config folder's `cache`
      folder (per-request max age; a stale answer stands in when the server is down; entries older than 30 days
      are pruned at start). `Jobs` runs requests on background threads; the UI polls results once per frame
- [x] Richer playlist entries in `ampli-core`: `Track` has artist, album and an `Origin` (Radio Browser station,
      podcast feed + episode, Archive item). Kept in `playlist.m3u8` through `#EXTART`, `#EXTALB` and ampli's own
      `#AMPLI-ORIGIN` lines (other players skip them; `#EXTINF` still reads "Artist - Title"). Titles from a service
      are not overwritten by file tags
- [x] **Browser window** (`ampli-ui/src/browser_window.rs`, model in `app/src/browser.rs`): dockable and resizable
      (playlist steps), shade mode, drawn in the dialogs' style. Tabs per source, search field (Enter searches, an
      empty search shows the start page), result list with folders (open them, Back/Backspace returns), Play and
      Add buttons, right-click menu, keyboard navigation. Alt+B and a "Browser" menu entry. A source implements the
      `Source` trait (start page, search, open folder); start pages load only when the window is first shown.
      **No sources yet:** the window, its menu entry and Alt+B stay hidden until 7.1 adds the first one
- [x] "Online services" switch in preferences (offline mode): every request fails at once with a clear
      message. Streams the user plays are not affected

#### 7.1 Radio Browser
Done in `app/src/radio.rs`: the browser's first tab, "Radio". Verified against the live directory (top lists,
search, genres, countries, languages) and by playing a station from it.
- [x] Search the open [radio-browser.info](https://www.radio-browser.info) directory: one search box matches
      station names and genres (merged, most voted first). The start page has folders: Favorites, Top voted, Most
      played today, Trending, Recently added or changed, Genres, Countries, Languages
- [x] Servers come from `all.api.radio-browser.info/json/servers` (cached for a day) in random order; a server that
      is down moves to the back and the next one is tried. Known servers stand in only when the list is unavailable
- [x] Each station shows bitrate, codec and country, and plays with the existing stream player. HLS stations are
      left out, because the stream player does not support HLS
- [x] A "click" is reported each time a station starts playing; right-click a station to vote for it (the
      directory allows one vote per station every 10 minutes and says so)
- [x] Favorite stations: "Add to/Remove from favorites" in the right-click menu, kept in `radio-favorites.m3u8`
      in the config folder; shown without the network
- Groundwork added on the way: sources can offer commands in an item's right-click menu, refresh the shown
  list after a command, and hear when one of their tracks starts playing
- [ ] Not done: station logos (`favicon`), showing tags, a "states/regions" level under countries

**StreamURL.link** ([streamurl.link](https://streamurl.link), suggested 2026-12-11) is another good directory of
station stream URLs, but it is **on hold as a browser source**. Checked on 2026-12-11:
- it has no public API: `/api` answers 403, and its `robots.txt` disallows `/api/` and the helper endpoints for
  all clients;
- it publishes no terms of use or data license, and names no operator to ask;
- reading its HTML pages instead would be fragile and against the site's stated wishes.

Until the operator offers an API or gives permission, it works as a website to find addresses: copy a stream URL
there and the "Add URL" box (Ctrl+L) offers it from the clipboard. If that changes, it becomes a second tab next
to Radio Browser (the `Source` trait from 7.0 makes that a small addition).

#### 7.2 Synced lyrics and lyrics window
Done: parser in `ampli-core/src/lyrics.rs`, embedded tags in `ampli-audio`, lookup in `app/src/lyrics.rs`,
window in `ampli-ui/src/lyrics_window.rs`. Verified against the live LRCLIB and in the app with a test song.
- [x] Lyrics lookup order: a `.lrc` file next to the audio file → embedded tags (synced `SYLT`, decoded by ampli;
      unsynced `USLT`/`LYRICS`/`UNSYNCEDLYRICS`, which may hold LRC) → [LRCLIB](https://lrclib.net): the exact
      match on artist, title, album and duration first, then the best search result (right length, synced
      preferred). Untagged files named "Artist - Title" are looked up by their name
- [x] LRC parser: `[mm:ss.xx]` timestamps, several timestamps per line, `[offset:]`, word times stripped; unsynced
      text as a fallback
- [x] LRCLIB answers are kept in the config folder's `lyrics` folder (only on this computer); "not found" is asked
      again after a week. Nothing is looked up while the lyrics window is closed or online services are off
- [x] **Lyrics window**: dockable, in the dialogs' style like the browser, current line highlighted and gliding to
      the middle, sung lines dimmed, long lines wrapped, click a line to seek there, wheel or scroll bar to look
      around (it follows the song again after 4 s), resizable, shade mode showing just the current line, Alt+Y
- [x] Offset adjustment (± 0.1 s) per song with the window's -/+ buttons or its menu, kept in
      `lyrics-offsets.txt`; "No lyrics found" / "Instrumental" shown in the window, "Search again" in its menu
- [ ] Optional, not done: the current lyric line in the main window's scrolling title
- [x] Streams: lyrics for the station's "Artist - Title" announcement. A song announced while listening is
      synced from the moment its title is heard; the song playing when tuning in (or when the window opens) is
      shown unsynced until the line being sung is clicked, which gives it its start.
      Offsets for streams are kept per station, since its delay is the same for every song.
      Stations announce songs a little early or late, so on a stream clicking the line being sung syncs the
      lyrics to it (shift-click on -/+ moves a whole second). ampli's own title timing is exact to one
      decoder packet (tested)
- Also: the `User-Agent` now carries the homepage ("ampli/0.1.0 (https://github.com/jaxx/ampli)"), as LRCLIB asks

#### 7.3 Podcasts
- [x] Subscribe by feed URL: paste it into the Podcasts tab's search field, then "Subscribe" in the podcast's menu.
      Subscriptions are kept as OPML (`podcasts.opml` in the config folder)
- [x] OPML import/export: right-click below the list in the Podcasts tab. Importing adds the podcasts not
      subscribed yet (nested folders and duplicates handled); exporting writes `ampli-podcasts.opml`
- [x] Search by name through Apple's podcast directory (the iTunes Search API: free, no key; it lists each
      podcast's public RSS feed, which ampli then reads itself). A pasted Apple Podcasts link is looked up the
      same way. Podcasts published only on Spotify have no public feed and can't be found or played
      (Podcast Index was the first plan; it needs a registered API key)
- [x] RSS/Atom parsing (`feed-rs`): episodes with title, date and duration (iTunes "MM:SS" durations read by
      ampli, as feed-rs takes only "H:MM:SS"; empty elements are dropped first, as feed-rs refuses some). Feeds
      are fetched again after an hour when the tab opens, and on demand ("Check for new episodes")
- [x] Episodes play from the web and seek like local files: a file whose server serves parts of it
      (`Range`) is read through ranged requests on the stream's thread, at the address after redirects. The
      podcast's cover and website go to the Discord status
- [x] Description of an episode: "Open episode page" in its menu opens its web page (the feed's `<link>`, else
      the podcast's website) in the browser, where show notes have their links and pictures; the skinned
      window keeps to one-line rows
- [x] Remember the position in each episode and resume there (`podcast-progress.txt`; less than 15 s heard is not
      kept, the last 45 s count as heard). The player starts a queued track at a given position, so the next
      episode in the playlist resumes too. "Mark as played/not played" in an episode's menu; episodes show
      "Played" or the time left; a "New episodes" folder lists unplayed episodes of the last 30 days
- [x] Download for offline listening: "Download" in an episode's menu saves it in the config folder's
      `podcasts` folder (a `.part` file until complete); its line shows "Downloaded" and it plays from disk,
      also from playlist entries made before. Instead of a per-feed "keep the last N" rule, downloads of
      episodes heard to the end are deleted at the next start, like other podcast apps do; "Delete download"
      removes one by hand
- [x] Episodes play through the normal player; crossfade is skipped for them (as for all web audio)

#### 7.4 Internet Archive
- [x] Archive tab: search audio items through the advanced-search API (audio and concert media types), most
      downloaded first, 50 at a time with "More results"; starting points: Live Music Archive, Grateful Dead,
      Netlabels, LibriVox audiobooks, Old time radio. Band and label collections among results open as
      lists of their items
- [x] Open an item through the metadata API: its files are grouped by the upload they come from (copies of
      copies too), the best playable one per track is picked (FLAC → Ogg Vorbis → VBR MP3 → other MP3 → WAVE;
      Shorten uploads play through their copies), in file name order with numbers by value (disc 1 before
      disc 2). Title, artist, album and length come from the metadata; Play on an item adds all of it
- [x] The item's license (`licenseurl`, else `rights`) heads its track list and shows in File info (read
      from the cache, so the dialog never waits); "Open item page" in the right-click menu
- [x] Polite use: ampli's User-Agent, 50 results a page, searches cached 10 minutes and items a day, nothing
      fetched ahead
- [x] Web files start with fewer requests: the stream keeps the first 512 KB as read and fetches the last
      256 KB once, and short jumps ahead read through, so an Ogg file (whose reader looks at the last page,
      more than once) needs two requests instead of five

#### 7.5 Discord status
- [x] Rich Presence over Discord's local IPC, spoken by ampli itself (`app/src/discord.rs`, no extra crates):
      "Listening to" with title, artist, elapsed/remaining time (elapsed only on streams), paused state; a
      thread of its own, at most one update per 4 s (Discord allows 5 per 20 s), finds Discord again after
      it restarts
- [x] **Off by default** (it publishes what you listen to); a switch in preferences, and also off in offline
      mode; the status clears when playback stops or ampli exits; does nothing when Discord isn't running
- [x] The ampli application is registered at Discord (id 1580967299232301181, built in; `AMPLI_DISCORD_CLIENT_ID`
      at build time overrides it). The logo comes from its public GitHub address, so nothing
      is uploaded to Discord
- [x] Radio Browser stations show their own logo and name (looked up by station id when one starts), ampli's logo
      in the corner, and a "Station website" button; every status has a "Get ampli" button

#### 7.6 Casting
- [x] Find Cast devices on the local network: an SSDP search (DIAL) sent from each of this computer's IPv4
      addresses, answers checked on the Cast port, names from the device description (`app/src/cast.rs`)
- [x] DLNA/UPnP renderers via SSDP: the same search also asks for `MediaRenderer:1`; name and AVTransport
      control address from the description; a device that also speaks Cast is cast to
- [x] A small local HTTP server in ampli streams **the processed output** (after EQ, ReplayGain, crossfade) as FLAC
      or WAV, so casting sounds the same as local playback. Gapless across tracks because it is one continuous stream.
      Done as endless 16-bit WAV (`app/src/cast_server.rs`); silence fills pauses and stops so the device stays
      connected, and this computer's output plays silence while casting
- [x] Chromecast control through the Cast protocol, spoken by ampli itself (see the findings below)
- [x] DLNA through UPnP AVTransport (`SetAVTransportURI`, play/pause/stop), SOAP over ampli-net's HTTP client
      (`app/src/dlna.rs`). The stream goes as LPCM (`/ampli.l16`, `audio/L16`, big-endian, DLNA live-stream
      flags), which every DLNA renderer must play; `HEAD` requests get the headers only. Volume stays ampli's
      (the stream is after ampli's volume); the TV's own is never changed
- [x] "Cast to >" device menu in the main menu (devices, Stop casting, Look for devices again); since the device
      plays ampli's own output, ampli's transport, volume, EQ and seek work unchanged, and pause is passed on
- [x] The visualizer and lyrics are delayed by the measured device latency so they stay in sync with what is heard.
      The delay is what was sent less the device's reported `currentTime` (asked every 2 s, smoothed); the
      visualizer, time, title, lyrics and playlist highlight follow it, counted in played samples so pauses
      hold. Silence only fills gaps longer than 0.3 s and never while the device is paused, so the delay
      doesn't grow (`app/src/delayed.rs`)
- [x] Fall back to local output when the device disconnects, is taken over by another app, or fails to play
      (with a message); quitting ampli closes the device's player
- [ ] Open question: AirPlay (no maintained open Rust implementation yet)
- Findings (2026-12-11, with a Telia TV box, Android TV with Chromecast built in, "Chromecast/1.6.18"):
  - The device answers SSDP and mDNS, but Windows on a *Public* network drops discovery answers; asking the
    devices Windows already knows (its neighbor table) on port 8008/8009 still finds them. Discovery should
    do both, and say so when nothing is found
  - `rust_cast` 0.21 works, but turns on rustls' defaults and so pulls in aws-lc-rs (CMake/NASM), which
    ampli avoids. ampli speaks the Cast protocol itself instead, as it does Discord's: TLS to port 8009 (the
    device's certificate is self-signed), length-prefixed protobuf `CastMessage` envelopes (a few fields,
    encoded by hand) carrying JSON; connect, heartbeat, launch the Default Media Receiver (`CC1AD845`),
    LOAD, PLAY/PAUSE/STOP, SET_VOLUME (stream volume, never the TV's)
  - An Archive MP3 by address: the receiver launches in 2 to 3.5 s and loads 2 s later
  - A WAV stream served from this computer (`streamType` LIVE, endless sizes in the header) plays: the device
    asks for it about 1 s after LOAD, buffers about 5 s, then plays. That 5 to 6 s is the delay the
    visualizer and lyrics need. The first time, Windows asks whether ampli may accept connections
  - ampli's own Cast code (2026-12-11): found "Telia TV" in 3 s; from "Cast to" to the device asking for the
    stream about 2.3 s, playing 1.2 s later; pause and play reach the device in under half a second. The
    receiver first reports IDLE with no reason (before it buffers): only IDLE with a reason ends the session.
    A Samsung TV answers DIAL too but has no Cast port, so the Cast port check keeps it out of the menu
  - Measured delay with the Telia TV: 7.6 s, the same before and after a 5 s pause. While buffering the device
    reports `currentTime` 0, so only playing and paused reports are used
  - DLNA with a Samsung UE43KU6072 (2016, "DMR-1.50", 2026-12-12): it lists `audio/L16` and `audio/x-wav`;
    from "Cast to" to the TV fetching the stream 4.7 s, playing 3.7 s later; pause and play work; the delay
    (stream sent less `GetPositionInfo` RelTime, polled every second) is 10.3 s, the same after a pause. The
    TV sleeps off the network in standby, so it is only found while switched on

#### 7.7 Auto-sync lyrics (proposed 2026-12-11, starts with a test)
A local speech model listens to the singing and lines the lyrics up with it. No model of ampli's own: a pretrained
open one, run on the user's computer. Nothing is sent anywhere.
- [x] **Test first, outside ampli.** Run whisper.cpp (OpenAI Whisper, MIT) on about ten songs: English and
      Estonian, radio recordings and files, with and without lyrics on LRCLIB. Measure how often the right line
      is found, how close the timing is, and the CPU time per 20 s of audio, for the "tiny" and "base" models,
      and with and without separating the vocals first. Write the results here, then decide whether to build
  - Done 2026-12-12 with whisper.cpp (built from source, Linux container) on an i7-9850H, 4 threads. 18 radio
    clips of 40 s recorded through public streams, each a song with synced lyrics on LRCLIB (the answer key):
    12 English (from British and Estonian stations), 6 Estonian. Each clip scored as two 20 s windows; a window
    counts as synced when at least two different lyric lines put the song start at the same place (within
    1.5 s). Vocals separated with Demucs `htdemucs` for the comparison
  - Songs synced from either window (full mix): tiny 4/12 English, 3/6 Estonian; base 6/12, 2/6; small 8/12,
    2/6. With separated vocals: base 8/12, 3/6; small 4/12, 3/6. The songs never found were instrumental
    intros and breaks (Whisper hears "(upbeat music)"), one window of an advert, and dance tracks with few
    words. Estonian is clearly weaker
  - When right, the start is within 0.1–0.6 s (mean): good enough for line highlighting
  - Wrong answers: 1–4 of 36 windows per setup (repeated choruses, look-alike lines). A result has to be
    confirmed before it is used, e.g. by listening again later and checking the lines land where predicted
  - CPU per 20 s window: tiny 2–3 s, base 3–4 s, small 7–9 s (occasionally 30–55 s when Whisper loops on a
    hallucination: needs a time limit). Demucs takes about 30 s per 40 s clip and did not help overall
  - Verdict: workable for radio auto-sync with `base` (142 MB) on the full mix, no separation, a confirmation
    pass and a retry while nothing is sung; expect it to sync about half of the songs, fewer in Estonian.
    Clicking the sung line stays the main way, auto-sync a helper
- [x] **Radio auto-sync** (the biggest win): after a title change or tuning in, listen to 10–20 s, recognize the
      words, find them in the lyrics, and set the song's start. Replaces clicking the line being sung, and also
      covers station delay and radio edits. Clicking stays as the manual fallback
  - Done 2026-12-12 (`app/src/autosync.rs`, `ampli-core/src/lyrics_sync.rs`, crate `ampli-speech`). Listens only
    while the lyrics window is open and a stream's song has synced lyrics whose start isn't settled. The played
    audio (the visualizer's tap, before volume; while casting, what the device plays) is resampled to 16 kHz
    and recognized in 20 s windows on a worker thread. Each heard phrase that reads like a lyric line (edit
    distance, at least 65% alike, also across two lines) proposes a start; a start that two *different* lines
    agree on within 1.5 s, with no other start as well supported, is shown at once ("checking..."), and a
    second window agreeing confirms it. Repeated choruses alone decide nothing; an announced song is looked for
    within 30 s of its announcement. Up to 6 windows per song. A click on a line corrects a start found by
    listening (the station's offset is left alone)
  - Checked with a recording (Heart 80s, Pet Shop Boys "Always On My Mind", tuned in 41 s into the song): the
    first window put the start at -41.1 s from three lines, the second confirmed -40.9 s from five more; about
    4–6 s of CPU per window on an i7 (6 cores). `cargo test --release -p ampli hears_a_recording -- --ignored`
    repeats it with any recording and LRC file
  - In the running app (2026-12-12, Heart 80s, muted, two runs of about 4 minutes): Madonna "True Blue" (tuned
    in just before it started) synced at 3.7 s from window 4, confirmed by window 5; the intro gave Whisper
    nothing but an invented "see you in the next video!", and one window came out as Japanese, after which
    each song keeps the language of its first window that matched the lyrics. Bruce Springsteen "Hungry
    Heart" (announced while listening, the DJ talking over its intro) synced at 74.8 s from window 2,
    confirmed by window 4. Erasure "A Little Respect" (tuned in mid-song): three windows heard too badly,
    nothing decided before the song ended
  - Estonian (2026-12-12, 45 minutes each of Raadio Elmar and Võmba FM, 19 songs): only 3 had lyrics on LRCLIB
    (Ines "Öelda võin" and Alice DeeJay synced, Birgit "Kolm kuud" plain); missing lyrics, not recognition,
    limit auto-sync on Estonian radio. Unprompted, Whisper base turns Estonian singing into near-gibberish
    ("Poneki keitimeistinkel", 5 of 23 phrases like a lyric line). So each window is now heard twice: first
    with the lyrics as Whisper's prompt (120 tokens of lines, each ended with "."; from 5 s before the window
    once the start is roughly known, else each line once), which writes down the lyrics almost word for word
    but leaves out the timestamps; then those sentences are forced through the decoder without the prompt
    (`Model::align`), Whisper choosing only the timestamps around them and scoring the words. Sentences
    scoring under -4.5 (mean log probability) or placed at 0.00 (where Whisper puts what it can't place) are
    dropped. The language is guessed with the prompt before `<|startoftranscript|>`, so Estonian lyrics give
    "et"
  - With the prompt (`hears_a_recording` on the recordings): Ines synced at 172.05 s from the first window
    (3 lines), confirmed by the second, and every later window agreed within 0.3 s; Pet Shop Boys unchanged
    (-40.7 s, confirmed by window 2); Alice DeeJay's chorus lines, 3.5 s apart, first gave a start 7 s late
    (window 3, "checking..."), corrected and confirmed by window 6. Intros and instrumental parts gave
    nothing, no invented lines
  - The decoder is ampli's own (`ampli-speech/src/net.rs`, candle's weights and layers): it keeps the keys and
    values of tokens already fed, where candle's decoder recomputes every token each step (fine for 20
    tokens, slow behind a 120-token prompt). Checked against candle's to 1e-2 in the logits
    (`matches_candle`, ignored). Two passes now take 2–3 s of CPU per window, less than one pass before
  - Not yet: listened to while it works (glitches while Whisper uses every core?), Linux and macOS
- [ ] **Timing for plain lyrics**: when only unsynced lyrics are found, align them to the file once in the
      background and keep the result as `.lrc` in the lyrics folder
- [ ] **Word-by-word highlighting**: the alignment gives word times; the window fills the current line word by
      word (also for enhanced LRC with `<mm:ss.xx>` word times, which the parser now strips)
- [x] **Optional and off by default**: a preferences switch; the model (75–150 MB) is downloaded only when it is
      switched on, never bundled; short bursts of work, not continuous listening
  - "Auto-sync radio lyrics" in Preferences. Switched on, it downloads Whisper base from OpenAI's own Hugging
    Face repository, pinned to a revision, each file checked by SHA-256, into the config folder's
    `models/whisper-base` (290 MB: the f32 safetensors, as candle reads them). Offline mode turns it off with
    a message; the model is let go after 5 minutes unused
- [x] Engine choice: whisper.cpp through `whisper-rs` (C++ build on all three systems) or ONNX Runtime through
      `ort` (prebuilt native library); a CTC forced aligner (wav2vec2) is the alternative to Whisper if
      recognizing sung words proves too unreliable. Model licenses must allow use in ampli (no non-commercial
      ones, such as Meta's MMS)
  - Chose neither: [candle](https://github.com/huggingface/candle) (MIT/Apache, Hugging Face), pure Rust, so
    no CMake or C++ toolchain (as with `rust_cast`, ampli avoids those). Its Whisper layers (in ampli's own
    network with a cached decoder, see above) with ampli's own decoding loop (OpenAI's timestamp rules, a stop when three segments repeat, a 20 s limit), mel filters
    computed in code (checked against librosa's to 2e-9). As fast as whisper.cpp in the test: 3–5 s per 20 s
    window for base
- Risks: singing over loud instruments is far harder than speech; Estonian is weaker than English in small
  models; vocal separation (e.g. Demucs, MIT) helps accuracy but costs much more CPU

#### 7.8 Updates (proposed 2026-12-11)
ampli tells when a newer release is out and, where it was installed by a package it can replace, installs it.
The release workflow already builds with cargo-packager, whose updater (`cargo-packager-updater` 0.2, "public
preview") checks an address for a newer version, verifies the download's signature and runs the installer.
- [x] **Signing keys**: `cargo packager signer generate`; the private key and its password become the GitHub
      secrets `CARGO_PACKAGER_SIGN_PRIVATE_KEY` and `CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD` of the release
      workflow; the public key is built into ampli (`app/update-key.pub`, empty until the key exists: such
      builds only point to the release page). Checked in cargo-packager 0.11.8: with the key in its
      environment it signs every output and packs an `.app` as `.app.tar.gz` itself. The workflow instead
      signs in a step of its own with `cargo packager signer sign`, after the macOS app is signed ad hoc
      (the packager would pack it before). Steps in the README. Still to do by hand: generating the key
      and setting the secrets
- [x] **Update manifest**: the release job writes `latest.json` (version, notes, date, and per platform
      `windows-x86_64` / `linux-x86_64` / `macos-aarch64`, `macos-x86_64`: download address, signature,
      format) and attaches it to the release; ampli reads
      `https://github.com/jaxx/ampli/releases/latest/download/latest.json`, which always names the newest
      *published* release (drafts stay invisible until released by hand). ampli reads the file itself and
      compares versions, so a static file is all it needs
- [x] **What can update itself**, by the updater's formats (`nsis`, `wix`, `app`, `appimage`):
  - Windows installer (NSIS): yes, the installer runs (passive mode) and ampli starts again
  - Linux AppImage: yes, the file is replaced
  - macOS: the updater wants the `.app` as `.app.tar.gz`; the workflow builds a `.dmg` today, so it also
    has to attach the packed `.app`
  - `.deb` and the portable Windows `.zip`: no; ampli only says a new version is out, with a link to the
    release page
- [x] **In ampli**: "Check for updates..." in the main menu; an automatic check at most once a day, a short
      while after start (never at start, never during playback start-up), only with "Online services" on,
      and with its own "Check for updates" switch in Preferences (on by default, as the check sends nothing
      but the request itself). A found update shows a message with the version and its notes: "Update now"
      or "Later" (skipping that version until the next one). Done with Yes/No (rfd shows custom button
      labels on Windows only with common controls v6 and a manifest); state in `update.txt`
- [x] **Installing**: download (with progress in the status line) and verify first, then close ampli
      normally (settings, playlist and podcast progress are saved, playback and casting stop), install and
      restart. A failed verification or download leaves
      everything as it was and says why
- [x] **HTTP stack**: decided against the updater crate (reqwest, preview). ampli checks and downloads with
      its own client, verifies with `minisign-verify`, and installs itself as the updater does: the NSIS
      installer with `/P /R` (passive, start ampli again) through PowerShell's `Start-Process` (which asks
      for administrator rights if needed), the AppImage file replaced, the `.app` bundle swapped
      (`app/src/update.rs`)
- [ ] Test with two local builds (0.1.0 installed, 0.1.1 offered by a manifest on a local server) on Windows,
      then on Linux (AppImage) and macOS
  - Tested so far (2026-12-12): the check, the dialog and "Later" remembered, with a local manifest
    (`AMPLI_UPDATE_MANIFEST`); download and verification (and refusing a changed file) by a test with a
    throwaway key; the workflow's manifest script on sample files
  - Windows, end to end (2026-12-12): test installers 0.1.0 and 0.1.1 built with cargo-packager 0.11.8 and a
    throwaway key; the installed 0.1.0 found 0.1.1 on a local server, downloaded and verified it, closed, and
    the installer put 0.1.1 in place and started it again, all within 2 s of "Yes". The first try failed
    with "The request is not supported" (os error 50): after `console::detach` ampli's standard handles
    point to a console that is gone, and child processes can't inherit them. Programs ampli starts now
    get null stdio (also "Open page", which had the same problem in installed builds)
  - The NSIS installer closes *every* running `ampli.exe` in passive mode, not only the one updating
  - Still to test: Linux (AppImage) and macOS
- Risks: the updater is in preview and may change; an installer that needs admin rights asks for them;
  antivirus tools may flag an app that downloads and runs an installer, so the download must stay on GitHub's
  addresses and be signed. A lost private key means no more automatic updates for existing installs, so it
  needs a safe backup

**Suggested order:** 7.0 → 7.1 (quick win, reuses the stream player) → 7.2 → 7.5 (small) → 7.3 → 7.4 → 7.6
(the largest, needs real devices to test). 7.7 can start any time with its test; it builds on 7.2. 7.8 is
best done before the first public release, so that release can already update itself.

---

## 6. Risks

| Risk | Mitigation |
|---|---|
| Accidental derivative work | Clean-room rule, no WCL code in the repo, keep a reference log |
| Trademark complaint | No "Winamp" in name or branding, no Base Skin, no llama logo |
| Skin rendering edge cases (thousands of quirky skins) | Corpus-based snapshot tests (render → PNG → compare) |
| Audio glitches | RT-safe callback, generous ring buffer, xruns logged in debug builds |
| Cross-platform shaped windows (`region.txt`) | Start rectangular; add per-OS transparency later |
| Online services change or go away (Radio Browser, LRCLIB, Archive, Podcast Index) | Each behind its own module; failures show a message and never stop playback; offline mode |
| Lyrics are copyrighted text | Fetch on demand and cache locally only; never bundle or redistribute lyrics |
| Privacy (Discord status, network lookups) | Discord status off by default; one switch turns off all network features |
| Casting latency and device quirks | Measure latency per device; test with real Chromecast and DLNA devices before release |
