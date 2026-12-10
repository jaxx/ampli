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
