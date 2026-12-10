# ampli

A music player written in Rust that loads classic `.wsz` skins.

> ampli is an independent project. It is not affiliated with or endorsed by Winamp or
> Llama Group. "Winamp" is a trademark of its respective owner. ampli contains no Winamp source
> code; see [CLEAN_ROOM.md](CLEAN_ROOM.md).

Status: **phase 4** (visualizer, internet radio, crossfade, ReplayGain, preferences, system media keys; plugins next). See [PLAN.md](PLAN.md) for the roadmap.

## Layout

| Crate | Purpose |
|---|---|
| `app` | The `ampli` binary; wires everything together |
| `crates/ampli-core` | Playlist model, player state machine, config (no I/O) |
| `crates/ampli-audio` | Decoding, DSP (EQ/preamp/crossfade), audio output |
| `crates/ampli-skin` | `.wsz` skin parser |
| `crates/ampli-ui` | Skinned windows, rendering, docking |
| `crates/ampli-vis` | Spectrum / oscilloscope analysis |

## Building

```sh
cargo run -p ampli -- [--skin file.wsz] [music files, folders or playlists]
cargo run -p ampli -- --cli music/   # line-based player
cargo test --workspace
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option. Unless you explicitly state otherwise, any contribution you intentionally submit
for inclusion in this project, as defined in the Apache-2.0 license, is dual licensed as above,
without any additional terms or conditions.
