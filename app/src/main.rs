//! ampli: a classic-skin-compatible music player.

mod cli;
mod gui;
mod session;

use std::path::PathBuf;

use ampli_audio::Player;
use ampli_core::Playlist;
use ampli_skin::Skin;
use anyhow::{Context, Result, bail};

use crate::session::Session;

fn usage() -> String {
    format!(
        "ampli {}\n\n\
         Usage: ampli [--skin <file.wsz|folder>] [--cli] [files, folders or playlists]...\n\n\
         Opens the player window. Drop audio files, folders or .wsz skins on it.\n\
         Keys: z/x/c/v/b previous/play/pause/stop/next, arrows seek and volume,\n\
         s shuffle, r repeat, Ctrl+D double size, Ctrl+W windowshade.\n\n\
         --cli runs the line-based player instead.\n\n{}",
        ampli_core::VERSION,
        cli::HELP
    )
}

fn main() -> Result<()> {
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
    let mut session = Session::new(player, playlist);

    if cli_mode {
        cli::run(session);
        return Ok(());
    }

    let skin = match &skin_path {
        Some(path) => {
            let skin =
                Skin::load(path).with_context(|| format!("cannot load skin {}", path.display()))?;
            for warning in skin.warnings() {
                eprintln!("skin {}: {warning}", skin.name());
            }
            skin
        }
        None => Skin::builtin(),
    };
    if !session.playlist.is_empty() {
        session.play();
    }
    ampli_ui::run(gui::Gui::new(session), skin)?;
    Ok(())
}
