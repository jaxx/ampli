# Clean-room policy

ampli is an **original** music player that is compatible with classic `.wsz` skins.
It is **not** a port of Winamp, and it must never contain code derived from the Winamp source.

## Rules

1. **No WCL code.** Do not copy, translate, or closely paraphrase code from the Winamp source
   (Winamp Collaborative License v1.0, e.g. `github.com/alexfreud/winamp` or any other mirror).
   Don't read that source while you work on ampli.
2. **No Winamp branding.** Don't use the "Winamp" name or the llama logo, and don't ship the
   original "Base Skin" or its art. ampli ships its own default skin.
3. **No bundled third-party skins** without the skin author's explicit permission and a recorded license.
4. **Contributors** confirm these rules by opening a pull request.

## Allowed references

Record any non-obvious reference you use in the log below.

| Source | License | Use |
|---|---|---|
| Webamp (`github.com/captbaritone/webamp`) | MIT | Skin format behavior and sprite coordinates. Credit it where data is reused |
| Public skin-format write-ups (e.g. Winamp skinning tutorials, Skin Museum docs) | Docs | File layout of `.wsz` |
| Winamp 2 plugin SDK headers / docs | Interface docs | Interface descriptions only (phase 5 interoperability) |
| Codec, M3U, PLS, ICY and ID3 specifications | Public specs | Format parsing |
| Observed behavior of the original program | n/a | UI behavior, never code |

## Reference log

| Date | What | Source |
|---|---|---|
| 2026-12-10 | Project started | n/a |
| 2026-12-10 | Peaking-EQ biquad coefficients (`ampli-audio/src/eq.rs`) | R. Bristow-Johnson, "Audio EQ Cookbook" (public formulas) |
| 2026-12-10 | Classic EQ band centers (60 Hz–16 kHz) and z/x/c/v/b key layout | Observed behavior of the original player |
| 2026-12-10 | Sprite coordinates of the classic skin sheets (`ampli-skin/src/sprites.rs`) | Webamp `packages/webamp/js/skinSprites.ts` (MIT) |
| 2026-12-10 | Main-window element positions (`ampli-ui/src/main_window.rs`) | Webamp `packages/webamp/css/main-window.css` (MIT) |
| 2026-12-10 | Default skin artwork and 4×5 pixel font | Original, drawn in code (`ampli-skin/src/default_skin.rs`, `font.rs`) |
| 2026-12-10 | Equalizer and playlist sprite coordinates (`ampli-skin/src/sprites.rs`) | Webamp `packages/webamp/js/skinSprites.ts` (MIT) |
| 2026-12-10 | Equalizer and playlist element positions (`ampli-ui/src/eq_window.rs`, `playlist_window.rs`) | Webamp `packages/webamp/css/equalizer-window.css`, `playlist-window.css` (MIT) |
| 2026-12-10 | `.eqf` preset file layout (`ampli-core/src/eq_preset.rs`) | Publicly documented interoperability format |
| 2026-12-10 | Built-in EQ presets, equalizer/playlist artwork, proportional list font | Original (`eq_preset.rs`, `default_skin.rs`, `list_font.rs`) |
| 2026-12-10 | ICY stream metadata (`icy-metaint` blocks, `StreamTitle`), `.pls`/`.m3u` station links | Publicly documented Shoutcast/Icecast protocol |
| 2026-12-10 | Roles of the 24 `viscolor.txt` colors (background, dots, bars, oscilloscope, peaks) | Publicly documented skin format |
| 2026-12-10 | Spectrum analysis, band layout, falloff and peaks; oscilloscope drawing; crossfade; ReplayGain math; dialogs | Original (`ampli-vis`, `ampli-audio`, `main_window.rs`, `dialog.rs`); ReplayGain tag meaning from the public ReplayGain specification |
| 2026-12-11 | Radio Browser API: server discovery, endpoints, station fields, click and vote etiquette (`app/src/radio.rs`) | Public API docs, `api.radio-browser.info` and `docs.radio-browser.info` |
| 2026-12-11 | Browser window, `ampli-net` client and cache, `#AMPLI-ORIGIN` playlist lines | Original |
| 2026-12-11 | LRC lyrics format (`[mm:ss.xx]` times, `[offset:]`, word times) (`ampli-core/src/lyrics.rs`) | Publicly documented format |
| 2026-12-11 | ID3v2 `SYLT` frame layout (`ampli-audio/src/decoder.rs`) | Public ID3v2.4 frames specification |
| 2026-12-11 | LRCLIB API: `/api/get`, `/api/search`, record fields, client identification (`app/src/lyrics.rs`) | Public API docs, `lrclib.net/docs` |
| 2026-12-11 | Lyrics window, lookup order, lyrics store and offsets | Original |
| 2026-12-11 | Discord IPC framing, handshake, `SET_ACTIVITY` and the activity object (`app/src/discord.rs`) | Public developer docs, `docs.discord.com` (RPC topic, Activity object) |
| 2026-12-11 | RSS 2.0 enclosures, iTunes podcast tags (`itunes:duration`, `itunes:image`), OPML 2.0 subscription lists (`app/src/podcasts.rs`) | Public specifications (RSS 2.0, Apple's podcast RSS requirements, OPML 2.0) |
| 2026-12-11 | HTTP `Range` requests for seeking in web audio files (`ampli-audio/src/stream.rs`) | RFC 9110 |
| 2026-12-11 | Internet Archive advanced search (`advancedsearch.php`) and metadata (`/metadata/{id}`) APIs, file fields (`source`, `original`, `format`, `length`), `/download/` and `/services/img/` addresses (`app/src/archive.rs`) | The Internet Archive's public API documentation and its JSON answers |
| 2026-12-11 | Cast protocol: `CastMessage` envelope fields, the connection, heartbeat, receiver and media namespaces and their JSON messages, the Default Media Receiver id; SSDP M-SEARCH and DIAL device descriptions (`app/src/cast.rs`) | Google's public Cast documentation (media messages), the publicly documented `cast_channel.proto` layout, the UPnP Device Architecture and DIAL specifications |
| 2026-12-11 | WAV (RIFF) header for an endless 16-bit PCM stream (`app/src/cast_server.rs`) | Public RIFF/WAVE format description |
| 2026-12-12 | UPnP AVTransport actions (`SetAVTransportURI`, `Play`, `Pause`, `Stop`, `GetTransportInfo`, `GetPositionInfo`), SOAP envelopes, DIDL-Lite item metadata, DLNA `protocolInfo`, `audio/L16` and the `DLNA.ORG_*` stream headers and flags (`app/src/dlna.rs`, `app/src/cast_server.rs`) | UPnP AV Architecture and AVTransport:1 service specifications, RFC 2586 (audio/L16), public DLNA guideline summaries, the TV's own answers |
| 2026-12-12 | Updates: minisign signatures as cargo-packager's signer writes them (base64 of the signature box), its NSIS installer's `/P` and `/R` switches, `latest.json` fields (`app/src/update.rs`, release workflow) | cargo-packager and cargo-packager-updater source (MIT/Apache-2.0), the minisign format description |
| 2026-12-11 | iTunes Search API: `/search` and `/lookup` for podcasts, result fields (`app/src/podcasts.rs`) | Apple's public iTunes Search API documentation |
| 2026-12-11 | Podcasts tab, subscriptions, episode lists, episode progress and "new episodes" | Original |
