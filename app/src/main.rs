//! ampli: a classic-skin-compatible music player.

// Release builds on Windows are GUI-subsystem apps, so launching them does not
// open a console window. Debug builds keep the console for logs. See
// `console.rs` for how release builds still print and run `--cli`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod autosync;
mod browser;
mod cast;
mod cast_server;
mod caster;
mod cli;
mod console;
mod delayed;
mod discord;
mod dlna;
mod downloads;
mod gui;
mod lyrics;
mod media;
mod podcasts;
mod progress;
mod radio;
mod session;
mod settings;
mod update;

use std::path::PathBuf;

use ampli_audio::Player;
use ampli_core::{Playlist, PlaylistFormat, write_eqf};
use ampli_skin::Skin;
use anyhow::{Context, Result, bail};

use crate::session::Session;
use crate::settings::{Settings, config_dir, write_atomically};

/// Opens a folder or a web address with the system's own program. Callers pass only folders
/// and http(s) addresses, never other kinds of file.
pub fn open_externally(target: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    detached(std::process::Command::new(opener).arg(target.as_ref()))
        .spawn()
        .map(drop)
}

/// A program started on its own, with nothing for its standard input and output. Needed on
/// Windows: after [`console::detach`] ampli's own handles point to a console that is gone, and
/// passing them on fails ("The request is not supported", os error 50).
pub fn detached(command: &mut std::process::Command) -> &mut std::process::Command {
    use std::process::Stdio;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

fn usage() -> String {
    format!(
        "ampli {}\n\n\
         Usage: ampli [--skin <file.wsz|folder>] [--cli] [files, folders, playlists or URLs]...\n\n\
         Opens the player window. Drop audio files, folders or .wsz skins on it.\n\
         Keys: z/x/c/v/b previous/play/pause/stop/next, arrows seek and volume,\n\
         s shuffle, r repeat, Alt+G equalizer, Alt+E playlist, Alt+B station browser,\n\
         Alt+Y lyrics, Ctrl+D double size, Ctrl+W windowshade, Ctrl+L internet stream,\n\
         Ctrl+P preferences. Right-click any window for more. Settings and the playlist\n\
         are kept between runs.\n\n\
         --cli runs the line-based player instead.\n\n{}",
        ampli_core::VERSION,
        cli::HELP
    )
}

fn main() -> Result<()> {
    console::attach_to_parent();
    let mut args = std::env::args().skip(1);
    let mut cli_mode = false;
    let mut skin_path: Option<PathBuf> = None;
    let mut inputs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{}", usage());
                return Ok(());
            }
            "--cli" => cli_mode = true,
            "--skin" => skin_path = Some(args.next().context("--skin needs a path")?.into()),
            _ => inputs.push(arg),
        }
    }

    let mut playlist = Playlist::new();
    for input in &inputs {
        session::add_path(&mut playlist, input);
    }
    if cli_mode && playlist.is_empty() {
        bail!("nothing playable found");
    }

    let player = Player::new().context("cannot open the audio output")?;
    let session = Session::new(player, playlist);

    if cli_mode {
        console::open_for_cli();
        cli::run(session);
        return Ok(());
    }

    run_gui(session, skin_path, !inputs.is_empty())
}

fn load_skin(path: &std::path::Path) -> Result<Skin> {
    let skin = Skin::load(path).with_context(|| format!("cannot load skin {}", path.display()))?;
    for warning in skin.warnings() {
        eprintln!("skin {}: {warning}", skin.name());
    }
    Ok(skin)
}

fn run_gui(mut session: Session, skin_path: Option<PathBuf>, has_inputs: bool) -> Result<()> {
    let dir = config_dir();
    let mut settings = dir.as_deref().map(Settings::load).unwrap_or_default();

    // An explicit --skin wins; a remembered skin that no longer loads falls back quietly.
    let skin = match &skin_path {
        Some(path) => {
            settings.layout.skin = Some(path.clone());
            load_skin(path)?
        }
        None => match settings.layout.skin.clone() {
            Some(path) => load_skin(&path).unwrap_or_else(|e| {
                eprintln!("{e:#}");
                settings.layout.skin = None;
                Skin::builtin()
            }),
            None => Skin::builtin(),
        },
    };

    session.set_volume(settings.volume);
    session.player.set_balance(settings.balance);
    session.player.set_eq(settings.eq);
    session.set_repeat(settings.repeat);
    if has_inputs {
        session.play();
    } else if let Some(dir) = &dir {
        // Restore the last playlist, without starting playback.
        let saved = dir.join("playlist.m3u8");
        if saved.is_file() {
            session.replace(&[saved]);
            if let Some(id) = settings
                .current
                .and_then(|i| session.playlist.entries().get(i))
                .map(|e| e.id)
            {
                session.playlist.set_current(id);
            }
        }
    }
    if settings.shuffle {
        session.toggle_shuffle();
    }

    let imported = dir
        .as_deref()
        .map(gui::load_imported_presets)
        .unwrap_or_default();
    let mut gui = gui::Gui::new(
        session,
        settings.eq_auto,
        imported,
        settings.prefs,
        dir.as_deref(),
    );
    console::detach();
    let result = ampli_ui::run(&mut gui, skin, &mut settings.layout);
    gui.progress.save();

    if let Some(dir) = &dir {
        let s = &gui.session;
        settings.volume = s.volume();
        settings.balance = s.player.balance();
        settings.eq = s.player.eq();
        settings.eq_auto = gui.eq_auto;
        settings.prefs = gui.prefs;
        settings.shuffle = s.playlist.shuffle();
        settings.repeat = s.playlist.repeat();
        settings.current = s
            .playlist
            .current_id()
            .and_then(|id| s.playlist.index_of(id));
        let playlist = PlaylistFormat::M3u.write(s.playlist.entries().iter().map(|e| &e.track));
        let saved = settings
            .save(dir)
            .and_then(|()| write_atomically(&dir.join("playlist.m3u8"), playlist.as_bytes()))
            .and_then(|()| {
                if gui.imported.is_empty() {
                    Ok(())
                } else {
                    write_atomically(&dir.join("presets.eqf"), &write_eqf(&gui.imported))
                }
            });
        if let Err(e) = saved {
            eprintln!("cannot save settings in {}: {e}", dir.display());
        }
    }
    // An update the user said yes to: put in place now that everything is saved, with
    // playback and casting stopped.
    if let Some(update) = gui.take_update() {
        drop(gui);
        if let Err(e) = update.install() {
            rfd::MessageDialog::new()
                .set_title("ampli update")
                .set_description(format!("The update could not be installed: {e}"))
                .set_level(rfd::MessageLevel::Error)
                .show();
        }
    }
    result?;
    Ok(())
}
