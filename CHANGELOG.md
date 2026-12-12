# Changes

The release workflow uses the section of the released version as the release notes, which is
also what ampli's update dialog shows. Keep each section short and written for listeners.

## 0.3.0

- **Auto-sync radio lyrics** (off by default, in Preferences): ampli listens to the singing and
  syncs the lyrics of radio songs by itself, also when you tune in mid-song. A speech model
  (290 MB, downloaded when you switch it on) recognizes the words on your computer; nothing is
  sent anywhere.
- **Casting to DLNA TVs and speakers**: "Cast to" now also finds TVs and speakers that play
  over DLNA (UPnP), such as many Samsung, LG and Sony TVs.
- Also: the Windows installer no longer shows "github" as the publisher.

## 0.2.0

- **Station browser** (Alt+B): search the Radio Browser directory by name or genre, browse top
  lists, genres, countries and languages, and keep favorites.
- **Podcasts**: search Apple's podcast directory or paste a feed, subscribe, and play episodes
  with seeking. Episodes resume where you left them, "New episodes" lists what you haven't
  heard, episodes can be downloaded for offline listening, and subscriptions import and export
  as OPML.
- **Internet Archive**: search its audio or start from the Live Music Archive, netlabels,
  LibriVox audiobooks or old time radio; play a whole concert or album in the best format it has.
- **Synced lyrics** (Alt+Y): from `.lrc` files, tags or LRCLIB, with the sung line highlighted;
  click a line to jump there, or on the radio to sync it.
- **Casting**: "Cast to" in the main menu plays on a Chromecast or a TV or speaker with
  Chromecast built in, with your EQ, crossfade and volume, gaplessly. The visualizer and
  lyrics follow what the device plays.
- **Discord status** (off by default): show what is playing in your Discord profile.
- **Updates**: ampli tells you when a new version is out and, if you installed it with the
  Windows installer, the AppImage or the macOS app, installs it when you say yes.
- Also: "Clear playlist" in the playlist's right-click menu; õ, ä, ö, ü, š and ž in the
  playlist font; windows stay on screen; the macOS app no longer opens as "damaged".

## 0.1.0

- First release: classic `.wsz` skins, the main, equalizer and playlist windows, local files and
  internet radio, spectrum analyzer and oscilloscope, crossfade, ReplayGain and EQ presets.
