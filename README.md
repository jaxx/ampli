# ampli

A music player written in Rust that loads classic `.wsz` skins.

<p align="center"><img src="docs/screenshot.png" alt="ampli's main, equalizer and playlist windows, docked, with the built-in skin" width="412"></p>

> ampli is an independent project. It is not affiliated with or endorsed by Winamp or
> Llama Group. "Winamp" is a trademark of its respective owner. ampli contains no Winamp source
> code; see [CLEAN_ROOM.md](CLEAN_ROOM.md).

## Features

- **Classic skins**: loads `.wsz` files and skin folders, switches live, and falls back to its own
  built-in skin for anything a skin lacks. Drop a skin on the window, or put skins in the `skins`
  folder (see [Settings](#settings)) to pick them from the menu.
- **Three windows** (player, 10-band equalizer, playlist) that snap and dock together, with
  windowshade and double-size modes.
- **Plays** MP3, FLAC, Ogg Vorbis, WAV, AAC and ALAC, gaplessly; M3U and PLS playlists.
- **Internet radio** over HTTP/HTTPS, with stream titles (Ctrl+L, or URLs on the command line).
- **Station browser** (Alt+B): search the open [Radio Browser](https://www.radio-browser.info)
  directory by name or genre, or browse top lists, genres, countries and languages; keep
  favorites. Preferences has an "Online services" switch that turns all lookups off.
- **Podcasts** (Podcasts tab of the browser): search by name (Apple's podcast directory) or paste a
  feed address or Apple Podcasts link, subscribe from the podcast's right-click menu, and play
  episodes straight from the web, with seeking. Episodes resume where you left them; "New
  episodes" lists what you haven't heard. Right-click below the list to import or export your
  subscriptions as OPML, the format other podcast apps use. An episode's menu downloads it for
  listening offline (deleted once heard to the end) and opens its web page for the show notes.
- **Internet Archive** (Archive tab of the browser): search its audio, or start from the Live Music
  Archive, netlabels, LibriVox audiobooks or old time radio. Opening an item lists its tracks in the
  best format it has (FLAC, Ogg or MP3); Play adds a whole concert or album. The item's license shows
  above its tracks and in File info.
- **Casting** (main menu, "Cast to"): plays on a Chromecast, a TV or speaker with Chromecast built
  in, or a DLNA TV or speaker (most smart TVs). The device plays what ampli plays, with your EQ, crossfade and volume, gaplessly across tracks;
  pause, seek and the playlist work as usual. The device plays some seconds later than ampli would;
  the visualizer, time and lyrics wait for it, so they match what you hear. The first
  time, Windows asks whether ampli may accept connections on your network: allow it, so the device
  can fetch the sound.
- **Synced lyrics** (Alt+Y): from an `.lrc` file beside the song, the file's tags, or the open
  [LRCLIB](https://lrclib.net) database. The line being sung is highlighted; click a line to jump
  there (on the radio: click the line you hear to sync it), and nudge the timing with -/+.
- **Auto-sync radio lyrics** (off by default, in Preferences): while the lyrics window is
  open, ampli listens to the singing and syncs radio lyrics by itself, usually about half a minute
  into a song (also after tuning in mid-song). The words are recognized on your computer by a
  speech model (OpenAI's Whisper, downloaded once, 290 MB), helped by the song's lyrics, so it
  also works for Estonian and other languages the model knows less well; nothing is sent
  anywhere. It needs synced lyrics and catches about half of the songs, fewer with little
  singing; clicking the line you hear still works.
- **Discord status** (off by default, in Preferences): shows the song as "Listening to ..." in
  your Discord profile while Discord runs on the same computer.
- Spectrum analyzer and oscilloscope, crossfade, ReplayGain, EQ presets (imports classic
  `.eqf` files), and system media keys.
- A line-based terminal mode: `ampli --cli music/`.

## Install

Download the file for your system from the [Releases](https://github.com/jaxx/ampli/releases)
page. The builds are not code-signed yet, so the first launch needs one extra step:

| System | File | First launch |
|---|---|---|
| Windows 10/11 | `ampli_<version>_x64-setup.exe` (installer) or `…-portable.zip` | If SmartScreen says "Windows protected your PC", click **More info**, then **Run anyway**. |
| macOS 11+ (Apple silicon) | `ampli_<version>_aarch64.dmg` | Drag ampli to Applications and open it. When macOS says it cannot verify the developer, go to **System Settings → Privacy & Security**, click **Open Anyway** next to ampli, and confirm. (Or run `xattr -dr com.apple.quarantine /Applications/ampli.app` once.) |
| Linux (x86-64) | `ampli_<version>_amd64.deb` | `sudo apt install ./ampli_<version>_amd64.deb` |
| | `ampli_<version>_x86_64.AppImage` | `chmod +x ampli_*.AppImage`, then run it. |

Updates: ampli looks for a new version once a day (switch it off in Preferences, or use "Check for
updates..." in the main menu). The Windows installer, the AppImage and the macOS app install an
update themselves when you say yes, after checking that it is signed by ampli's release key; the
portable zip and the `.deb` open the download page.

## Using it

Drop audio files, folders, playlists or a `.wsz` skin on the window, or pass them on the
command line:

```sh
ampli [--skin file.wsz] [files, folders, playlists or URLs]...
ampli --cli music/      # line-based player in the terminal
ampli --help
```

| Keys | |
|---|---|
| Z X C V B | previous, play, pause, stop, next |
| ← → / ↑ ↓ | seek / volume |
| S, R | shuffle, repeat |
| Alt+G, Alt+E, Alt+B, Alt+Y | equalizer, playlist, browser, lyrics |
| Ctrl+D, Ctrl+W | double size, windowshade |
| Ctrl+L, Ctrl+P | open an internet stream, preferences |

Right-click any window for the rest.

### Settings

Settings, the playlist, imported EQ presets, favorite stations, podcast subscriptions
(`podcasts.opml`), progress (`podcast-progress.txt`) and downloaded episodes (`podcasts`),
lyrics offsets, the `skins` folder, a `cache` folder (answers from online services, cleared after
30 days), a `lyrics` folder (lyrics found online) and a `models` folder (the speech model for
auto-sync) live in:

- Windows: `%APPDATA%\ampli`
- macOS: `~/Library/Application Support/ampli`
- Linux: `$XDG_CONFIG_HOME/ampli` (usually `~/.config/ampli`)

Set `AMPLI_CONFIG_DIR` to use another folder.

## Building from source

Needs a recent stable Rust (see `rust-version` in [Cargo.toml](Cargo.toml)). On Linux, also the
ALSA headers (`sudo apt install libasound2-dev` on Debian/Ubuntu).

```sh
cargo run -p ampli -- [--skin file.wsz] [music files, folders or playlists]
cargo build --release -p ampli    # target/release/ampli
cargo test --workspace
```

### Layout

| Crate | Purpose |
|---|---|
| `app` | The `ampli` binary; wires everything together |
| `crates/ampli-core` | Playlist model, player state machine, config (no I/O) |
| `crates/ampli-audio` | Decoding, DSP (EQ/preamp/crossfade), audio output |
| `crates/ampli-skin` | `.wsz` skin parser, built-in skin and app icon |
| `crates/ampli-ui` | Skinned windows, rendering, docking |
| `crates/ampli-vis` | Spectrum / oscilloscope analysis |
| `crates/ampli-net` | HTTP client, response cache and background jobs for online services |

Generated files: the icons in `assets/icons/` come from
`cargo run -p ampli-skin --example write_icons`, and `docs/screenshot.png` from
`cargo run -p ampli-ui --example readme_screenshot`.

### Releasing

1. Set the new `version` in the root [Cargo.toml](Cargo.toml), add its section to
   [CHANGELOG.md](CHANGELOG.md) (the release notes, also shown by ampli's update dialog), and
   commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
3. The [Release workflow](.github/workflows/release.yml) builds the installers on Windows, Linux
   and macOS and attaches them to a **draft** release. Check it, then publish it on GitHub.
   Publishing it is what offers it to ampli's updater: the workflow adds `latest.json`, and
   `releases/latest/download/latest.json` always names the newest published release.

**The release key** signs the files ampli updates itself from. Set it up once:

1. `cargo install cargo-packager --locked`, then
   `cargo packager signer generate --path ampli-release.key` and choose a password.
2. Put the private key (the contents of `ampli-release.key`) and its password in the GitHub
   secrets `CARGO_PACKAGER_SIGN_PRIVATE_KEY` and `CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD`.
3. Put the public key (`ampli-release.key.pub`) in [app/update-key.pub](app/update-key.pub) and
   commit it: builds carry it and install only what it verifies.
4. Keep the private key and password backed up somewhere safe, outside the repository. Without
   them, installed copies can no longer update themselves.

Builds without a public key, and releases without the secrets, still tell about new versions
but only open the release page. To try an update by hand, set `AMPLI_UPDATE_MANIFEST` to the
address of another `latest.json`.

To try the packaging without releasing, run the workflow by hand from the Actions tab; the files
appear as artifacts of the run. Locally: `cargo install cargo-packager --locked`, then
`cargo packager --release -p ampli --formats nsis` (or `deb,appimage` / `app,dmg`).

Status and roadmap: see [PLAN.md](PLAN.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option. Unless you explicitly state otherwise, any contribution you intentionally submit
for inclusion in this project, as defined in the Apache-2.0 license, is dual licensed as above,
without any additional terms or conditions.
