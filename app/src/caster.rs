//! "Cast to": finds devices when asked, runs one cast session at a time with its stream, and
//! keeps the player and the device in step (local output off while the device plays, pause and
//! play passed on, local output back when casting ends).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ampli_audio::{PlayState, Player};
use ampli_ui::{Action, MenuItem};

use crate::cast::{CastSession, CastState, Device, discover};
use crate::cast_server::CastServer;

/// How long a search listens for answers.
const SEARCH: Duration = Duration::from_secs(3);

struct Casting {
    session: CastSession,
    server: CastServer,
    /// The player sends its audio to the stream (the device has asked for it).
    live: bool,
    /// What the device was last told: paused or playing.
    paused: bool,
}

#[derive(Default)]
pub struct Caster {
    /// Devices found by the last search; `None` before any.
    devices: Arc<Mutex<Option<Vec<Device>>>>,
    searching: Arc<AtomicBool>,
    casting: Option<Casting>,
}

impl std::fmt::Debug for Caster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Caster").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Caster {
    /// Looks for devices in the background.
    pub fn search(&self) {
        if self.searching.swap(true, Ordering::AcqRel) {
            return;
        }
        let (devices, searching) = (Arc::clone(&self.devices), Arc::clone(&self.searching));
        let _ = std::thread::Builder::new()
            .name("cast-search".into())
            .spawn(move || {
                let mut found = discover(SEARCH);
                found.sort_by_key(|d| d.name.to_lowercase());
                *lock(&devices) = Some(found);
                searching.store(false, Ordering::Release);
            });
    }

    /// The "Cast to" menu. The first look starts a search.
    pub fn menu(&self) -> Vec<MenuItem> {
        let devices = lock(&self.devices).clone();
        if devices.is_none() {
            self.search();
        }
        let searching = self.searching.load(Ordering::Acquire);
        let current = self.casting.as_ref().map(|c| c.session.device.address);
        let mut items: Vec<MenuItem> = devices
            .iter()
            .flatten()
            .enumerate()
            .map(|(i, d)| MenuItem::checked(&d.name, Action::CastTo(i), current == Some(d.address)))
            .collect();
        if searching {
            items.push(MenuItem::new(
                "Looking for devices...",
                Action::FindCastDevices,
            ));
        } else if items.is_empty() {
            items.push(MenuItem::new(
                "No devices found (look again)",
                Action::FindCastDevices,
            ));
        }
        items.push(MenuItem::Separator);
        if self.casting.is_some() {
            items.push(MenuItem::new("Stop casting", Action::StopCasting));
        }
        if !searching {
            items.push(MenuItem::new(
                "Look for devices again",
                Action::FindCastDevices,
            ));
        }
        items
    }

    /// Starts casting to device `index` of the menu. Returns what to tell the user.
    pub fn cast_to(&mut self, index: usize, player: &Player) -> String {
        let Some(device) = lock(&self.devices)
            .as_ref()
            .and_then(|d| d.get(index).cloned())
        else {
            return "That device is gone; look again".into();
        };
        self.stop(player);
        let server = match CastServer::start(player.cast_feed()) {
            Ok(server) => server,
            Err(e) => return format!("Cannot cast: {e}"),
        };
        let message = format!("Connecting to {}...", device.name);
        let session = CastSession::start(device, server.port(), "ampli".into());
        self.casting = Some(Casting {
            session,
            server,
            live: false,
            paused: false,
        });
        message
    }

    /// Plays on this computer again (the device's player is closed). Returns the device's
    /// name, if casting.
    pub fn stop(&mut self, player: &Player) -> Option<String> {
        let casting = self.casting.take()?;
        player.set_casting(false);
        Some(casting.session.device.name.clone())
    }

    /// Called every frame: passes pause and play on, and notices the device taking the
    /// stream or the session ending. Returns what to tell the user.
    pub fn tick(&mut self, player: &Player) -> Option<String> {
        let casting = self.casting.as_mut()?;
        if let CastState::Ended(reason) = casting.session.state() {
            let name = casting.session.device.name.clone();
            self.stop(player);
            return Some(match reason {
                Some(reason) => format!("Casting to {name} ended: {reason}"),
                None => format!("Stopped casting to {name}"),
            });
        }
        let mut message = None;
        if !casting.live && casting.server.connected() {
            // From now on the device plays what ampli plays; this computer is silent.
            player.set_casting(true);
            casting.live = true;
            message = Some(format!("Casting to {}", casting.session.device.name));
        }
        let paused = player.status().state == PlayState::Paused;
        if casting.live && paused != casting.paused {
            if paused {
                casting.session.pause();
            } else {
                casting.session.play();
            }
            casting.paused = paused;
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ampli_audio::QueuedTrack;
    use ampli_core::{Location, Playlist, Track};
    use std::time::Instant;

    fn wait(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + within;
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The real thing: plays a track quietly, casts it to the first device found, pauses and
    /// resumes it there, and stops casting.
    #[test]
    #[ignore = "needs a Cast device and an audio output; plays on the device"]
    fn live_cast_from_the_player() {
        let t0 = Instant::now();
        let player = Player::new().expect("audio output");
        player.set_volume(0.1);
        let url = "https://archive.org/download/gd77-05-08.sbd.hicks.4982.sbeok.shnf/gd77-05-08eaton-d1t03.mp3";
        let id = Playlist::new().push(Track::new(Location::Url(url.into())));
        player.play(QueuedTrack::new(id, Location::Url(url.into())), None);
        let mut caster = Caster::default();
        caster.search();
        wait("devices", Duration::from_secs(10), || {
            lock(&caster.devices)
                .as_ref()
                .is_some_and(|d| !d.is_empty())
        });
        eprintln!(
            "{:.1}s found {:?}",
            t0.elapsed().as_secs_f32(),
            lock(&caster.devices)
        );
        eprintln!(
            "{:.1}s {}",
            t0.elapsed().as_secs_f32(),
            caster.cast_to(0, &player)
        );
        let mut said = Vec::new();
        wait(
            "the device to take the stream",
            Duration::from_secs(30),
            || {
                said.extend(caster.tick(&player));
                player.is_casting()
            },
        );
        eprintln!("{:.1}s {said:?}", t0.elapsed().as_secs_f32());
        let state = || caster_state(&caster);
        wait("playing on the device", Duration::from_secs(30), || {
            state() == CastState::Playing
        });
        eprintln!(
            "{:.1}s playing at {:?}",
            t0.elapsed().as_secs_f32(),
            player.status().position
        );
        std::thread::sleep(Duration::from_secs(8));

        player.pause();
        wait("paused on the device", Duration::from_secs(15), || {
            caster.tick(&player);
            caster_state(&caster) == CastState::Paused
        });
        eprintln!("{:.1}s paused on the device", t0.elapsed().as_secs_f32());
        player.resume();
        wait("playing again", Duration::from_secs(15), || {
            caster.tick(&player);
            caster_state(&caster) == CastState::Playing
        });
        eprintln!("{:.1}s playing again", t0.elapsed().as_secs_f32());
        std::thread::sleep(Duration::from_secs(4));

        caster.stop(&player);
        assert!(!player.is_casting(), "plays here again");
        eprintln!("{:.1}s stopped casting", t0.elapsed().as_secs_f32());
    }

    fn caster_state(caster: &Caster) -> CastState {
        caster
            .casting
            .as_ref()
            .map_or(CastState::Ended(None), |c| c.session.state())
    }
}
