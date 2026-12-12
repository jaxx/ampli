//! Updates: finds out whether a newer ampli is out and, where ampli was installed by a package
//! it can replace, installs it.
//!
//! Each release carries `latest.json` (written by the release workflow), and GitHub's
//! "latest release" address always names the newest published one. The manifest lists, per
//! platform, the file to download and its signature, made with the release key (minisign, as
//! cargo-packager's signer writes it). ampli carries the public key and installs nothing that
//! doesn't verify.
//!
//! What can update itself: the Windows installer (it runs quietly and starts ampli again), the
//! Linux AppImage (the file is replaced) and the macOS app (the bundle is replaced). The
//! portable zip and the `.deb` only hear that a new version is out, with the release page.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde::Deserialize;

/// Where the newest release's manifest is.
const MANIFEST: &str = "https://github.com/jaxx/ampli/releases/latest/download/latest.json";
/// Where to look instead (testing with a manifest on a local server). Safe to leave in: nothing
/// installs that the release key didn't sign.
fn manifest_address() -> String {
    std::env::var("AMPLI_UPDATE_MANIFEST").unwrap_or_else(|_| MANIFEST.to_owned())
}

/// Release pages, for updates ampli can't install itself.
const RELEASES: &str = "https://github.com/jaxx/ampli/releases";
/// The release key's public half (base64, as `cargo packager signer generate` prints it).
/// Empty in builds without one: they say an update is out but don't install it.
const PUBLIC_KEY: &str = include_str!("../update-key.pub");
/// Automatic checks: at most this often, and not before ampli has run this long.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(60);

/// `latest.json`.
#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    platforms: std::collections::HashMap<String, Download>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Download {
    url: String,
    #[serde(default)]
    signature: String,
    /// `nsis`, `appimage` or `app`.
    #[serde(default)]
    format: String,
}

/// A newer release than this one.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// What to install, when this copy of ampli can install it.
    download: Option<Download>,
}

impl Release {
    pub fn can_install(&self) -> bool {
        self.download.is_some()
    }

    pub fn page(&self) -> String {
        format!("{RELEASES}/tag/v{}", self.version)
    }
}

/// Version numbers as numbers: `0.10.0` is newer than `0.9.2`. A pre-release (`1.0.0-beta`)
/// comes before its release.
fn newer(candidate: &str, current: &str) -> bool {
    fn parse(v: &str) -> (Vec<u64>, bool) {
        let v = v.trim().trim_start_matches('v');
        let (numbers, pre) = match v.split_once('-') {
            Some((n, _)) => (n, true),
            None => (v, false),
        };
        let numbers = numbers.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        (numbers, pre)
    }
    let (a, a_pre) = parse(candidate);
    let (b, b_pre) = parse(current);
    match a.cmp(&b) {
        std::cmp::Ordering::Equal => b_pre && !a_pre,
        order => order.is_gt(),
    }
}

/// How this copy of ampli was installed, as far as updating goes.
#[derive(Debug, Clone, PartialEq)]
enum Installed {
    /// By the Windows installer (its uninstaller sits beside ampli).
    Nsis,
    /// As an AppImage, at this path.
    AppImage(PathBuf),
    /// As a macOS app bundle, at this path.
    App(PathBuf),
    /// Some other way (portable zip, `.deb`, a build): only told about updates.
    Other,
}

impl Installed {
    fn find() -> Installed {
        let Ok(exe) = std::env::current_exe() else {
            return Installed::Other;
        };
        if cfg!(windows) && exe.with_file_name("uninstall.exe").is_file() {
            return Installed::Nsis;
        }
        if cfg!(target_os = "linux")
            && let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from)
            && image.is_file()
        {
            return Installed::AppImage(image);
        }
        if cfg!(target_os = "macos")
            && let Some(bundle) = exe.ancestors().nth(3)
            && bundle.extension().is_some_and(|e| e == "app")
        {
            return Installed::App(bundle.to_path_buf());
        }
        Installed::Other
    }

    fn format(&self) -> Option<&'static str> {
        match self {
            Installed::Nsis => Some("nsis"),
            Installed::AppImage(_) => Some("appimage"),
            Installed::App(_) => Some("app"),
            Installed::Other => None,
        }
    }
}

/// The manifest's name for this platform.
fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// What a manifest offers this copy of ampli: `None` when it is up to date.
fn offer(manifest: Manifest, current: &str, installed: &Installed, key: &str) -> Option<Release> {
    if !newer(&manifest.version, current) {
        return None;
    }
    let download = manifest
        .platforms
        .get(&platform())
        .filter(|d| {
            Some(d.format.as_str()) == installed.format()
                && !d.signature.is_empty()
                && !key.trim().is_empty()
        })
        .cloned();
    Some(Release {
        version: manifest.version,
        notes: manifest.notes,
        download,
    })
}

/// Checks `data` against a signature from the release key.
fn verify(data: &[u8], signature: &str, key: &str) -> Result<(), String> {
    let text = |b64: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    };
    let key = text(key)
        .and_then(|k| minisign_verify::PublicKey::decode(&k).ok())
        .ok_or("this build's update key is unreadable")?;
    let signature = text(signature)
        .and_then(|s| minisign_verify::Signature::decode(&s).ok())
        .ok_or("the update's signature is unreadable")?;
    key.verify(data, &signature, true)
        .map_err(|_| "the download is not signed by ampli's release key".to_owned())
}

/// A verified update, ready to put in place once ampli has saved everything and closed.
#[derive(Debug)]
pub struct Ready {
    version: String,
    installed: Installed,
    /// The downloaded file.
    file: PathBuf,
}

impl Ready {
    /// Installs and starts the new version. Called as ampli closes, after saving.
    pub fn install(self) -> Result<(), String> {
        let failed = |what: &str, e: std::io::Error| format!("{what}: {e}");
        match &self.installed {
            Installed::Nsis => {
                // Passive (a progress window, no questions) and starts ampli again (/R).
                // Through PowerShell's Start-Process, which also asks for administrator rights
                // when the installation needs them.
                let root = std::env::var("SYSTEMROOT").unwrap_or_else(|_| r"C:\Windows".into());
                let powershell = format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe");
                let mut command = std::process::Command::new(powershell);
                command.args(["-NoProfile", "-WindowStyle", "Hidden", "Start-Process"]);
                command.arg(format!("\"{}\"", self.file.display()));
                command.args(["-ArgumentList", "/P, /R"]);
                hide_window(&mut command);
                crate::detached(&mut command)
                    .spawn()
                    .map_err(|e| failed("cannot start the installer", e))?;
            }
            Installed::AppImage(image) => {
                // Beside the old one (same file system), then over it: a running AppImage
                // keeps running from the file it opened.
                let new = image.with_extension("new");
                std::fs::copy(&self.file, &new).map_err(|e| failed("cannot copy", e))?;
                set_executable(&new).map_err(|e| failed("cannot make it executable", e))?;
                std::fs::rename(&new, image).map_err(|e| failed("cannot replace ampli", e))?;
                restart(image)?;
            }
            Installed::App(bundle) => {
                replace_bundle(&self.file, bundle)?;
                crate::detached(std::process::Command::new("open").arg("-n").arg(bundle))
                    .spawn()
                    .map_err(|e| failed("cannot start ampli again", e))?;
            }
            Installed::Other => return Err("this copy of ampli can't update itself".into()),
        }
        eprintln!("updating to ampli {}", self.version);
        Ok(())
    }
}

#[cfg(windows)]
fn hide_window(command: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_command: &mut std::process::Command) {}

#[cfg(unix)]
fn set_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn restart(exe: &Path) -> Result<(), String> {
    crate::detached(&mut std::process::Command::new(exe))
        .spawn()
        .map(drop)
        .map_err(|e| format!("cannot start ampli again: {e}"))
}

/// Unpacks the new `.app` beside the old one and swaps them; the old one comes back if that
/// fails.
fn replace_bundle(archive: &Path, bundle: &Path) -> Result<(), String> {
    let parent = bundle.parent().ok_or("the app has no folder")?;
    let staging = parent.join(".ampli-update");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("cannot unpack the update: {e}"))?;
    let unpacked = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&staging)
        .status()
        .map_err(|e| format!("cannot unpack the update: {e}"))?;
    let new = std::fs::read_dir(&staging)
        .ok()
        .and_then(|mut d| d.find_map(|e| e.ok().map(|e| e.path())))
        .filter(|p| p.extension().is_some_and(|e| e == "app"));
    let (true, Some(new)) = (unpacked.success(), new) else {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("the update didn't unpack to an app".into());
    };
    let old = staging.join("old.app");
    std::fs::rename(bundle, &old).map_err(|e| format!("cannot replace ampli: {e}"))?;
    if let Err(e) = std::fs::rename(&new, bundle) {
        let _ = std::fs::rename(&old, bundle);
        return Err(format!("cannot replace ampli: {e}"));
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok(())
}

/// When ampli last checked, and the version the user said "later" to (not offered again by
/// automatic checks). Kept in `update.txt` in the config folder.
#[derive(Debug, Default, Clone, PartialEq)]
struct Remembered {
    last_check: u64,
    skipped: Option<String>,
}

impl Remembered {
    fn load(file: Option<&Path>) -> Remembered {
        let text = file
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let mut r = Remembered::default();
        for line in text.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("last_check", v)) => r.last_check = v.parse().unwrap_or(0),
                Some(("skipped", v)) if !v.is_empty() => r.skipped = Some(v.to_owned()),
                _ => {}
            }
        }
        r
    }

    fn save(&self, file: Option<&Path>) {
        let Some(file) = file else { return };
        let text = format!(
            "last_check = {}\nskipped = {}\n",
            self.last_check,
            self.skipped.as_deref().unwrap_or_default()
        );
        if let Err(e) = crate::settings::write_atomically(file, text.as_bytes()) {
            eprintln!("cannot save {}: {e}", file.display());
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What happened in the background.
enum Event {
    Checked {
        manual: bool,
        result: Result<Option<Release>, String>,
    },
    Answered {
        release: Release,
        yes: bool,
    },
    Progress(u64),
    Downloaded(Result<Ready, String>),
}

/// What the GUI should do.
#[derive(Debug)]
pub enum Notice {
    /// Show this for a moment.
    Message(String),
    /// Close ampli: the update is ready (see [`Updates::take_ready`]).
    Quit,
}

/// Checks, asks, downloads and holds the update ready for installing.
pub struct Updates {
    client: ampli_net::Client,
    file: Option<PathBuf>,
    remembered: Remembered,
    installed: Installed,
    started: std::time::Instant,
    events: (Sender<Event>, Receiver<Event>),
    /// A check or download runs (or a question is open).
    busy: bool,
    ready: Option<Ready>,
}

impl Updates {
    pub fn new(client: ampli_net::Client, config_dir: Option<&Path>) -> Updates {
        let file = config_dir.map(|d| d.join("update.txt"));
        Updates {
            client,
            remembered: Remembered::load(file.as_deref()),
            file,
            installed: Installed::find(),
            started: std::time::Instant::now(),
            events: mpsc::channel(),
            busy: false,
            ready: None,
        }
    }

    /// Looks for an update in the background. `manual`: asked for from the menu, so it also
    /// says when there is none, and offers a version said "later" to.
    pub fn check(&mut self, manual: bool) {
        if self.busy || self.ready.is_some() {
            if manual {
                let _ = self.events.0.send(Event::Checked {
                    manual,
                    result: Err("already busy with an update".into()),
                });
            }
            return;
        }
        self.busy = true;
        self.remembered.last_check = now();
        self.remembered.save(self.file.as_deref());
        let (client, events, installed) = (
            self.client.clone(),
            self.events.0.clone(),
            self.installed.clone(),
        );
        spawn("update-check", move || {
            let result = client
                .get_json::<Manifest>(&manifest_address(), None)
                .map(|m| offer(m, ampli_core::VERSION, &installed, PUBLIC_KEY))
                .map_err(|e| e.to_string());
            let _ = events.send(Event::Checked { manual, result });
        });
    }

    /// Called every frame: starts the daily check when it is due.
    pub fn tick(&mut self, allowed: bool) {
        let due = now().saturating_sub(self.remembered.last_check) >= CHECK_EVERY.as_secs();
        if allowed && due && !self.busy && self.started.elapsed() >= FIRST_CHECK_AFTER {
            self.check(false);
        }
    }

    /// What happened since the last call.
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut notices = Vec::new();
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                Event::Checked { manual, result } => match result {
                    Ok(Some(release))
                        if manual || self.remembered.skipped.as_ref() != Some(&release.version) =>
                    {
                        self.ask(release);
                    }
                    Ok(_) => {
                        self.busy = false;
                        if manual {
                            notices.push(Notice::Message(format!(
                                "ampli {} is the newest version",
                                ampli_core::VERSION
                            )));
                        }
                    }
                    Err(e) => {
                        self.busy = false;
                        if manual {
                            notices.push(Notice::Message(format!("Cannot check for updates: {e}")));
                        }
                    }
                },
                Event::Answered {
                    release,
                    yes: false,
                } => {
                    // Not again until a newer one (except when asked from the menu).
                    self.busy = false;
                    self.remembered.skipped = Some(release.version);
                    self.remembered.save(self.file.as_deref());
                }
                Event::Answered { release, yes: true } => match &release.download {
                    Some(_) => {
                        notices.push(Notice::Message(format!(
                            "Downloading ampli {}...",
                            release.version
                        )));
                        self.download(release);
                    }
                    None => {
                        self.busy = false;
                        if let Err(e) = crate::open_externally(release.page()) {
                            notices.push(Notice::Message(format!("Cannot open the page: {e}")));
                        }
                    }
                },
                Event::Progress(bytes) => notices.push(Notice::Message(format!(
                    "Downloading the update... {:.1} MB",
                    bytes as f64 / 1e6
                ))),
                Event::Downloaded(Ok(ready)) => {
                    self.busy = false;
                    notices.push(Notice::Message(format!(
                        "Installing ampli {}...",
                        ready.version
                    )));
                    self.ready = Some(ready);
                    notices.push(Notice::Quit);
                }
                Event::Downloaded(Err(e)) => {
                    self.busy = false;
                    notices.push(Notice::Message(format!("Update failed: {e}")));
                }
            }
        }
        notices
    }

    /// The update to install as ampli closes.
    pub fn take_ready(&mut self) -> Option<Ready> {
        self.ready.take()
    }

    fn ask(&self, release: Release) {
        let mut notes = release.notes.trim().to_owned();
        if notes.chars().count() > 2000 {
            notes = notes.chars().take(2000).collect::<String>() + "...";
        }
        let question = if release.can_install() {
            "Install it now? ampli closes, updates and starts again.\n\n\
             (No: not now. You'll hear of the next version, or check from the menu.)"
        } else {
            "Open the download page?\n\n\
             (No: not now. You'll hear of the next version, or check from the menu.)"
        };
        let text = format!(
            "ampli {} is out (you have {}).\n\n{notes}\n\n{question}",
            release.version,
            ampli_core::VERSION
        );
        let events = self.events.0.clone();
        let show = move || {
            let answer = rfd::MessageDialog::new()
                .set_title("ampli update")
                .set_description(text)
                .set_level(rfd::MessageLevel::Info)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            let yes = answer == rfd::MessageDialogResult::Yes;
            let _ = events.send(Event::Answered { release, yes });
        };
        // macOS dialogs must be on the main thread (which this is).
        if cfg!(target_os = "macos") {
            show();
        } else {
            spawn("update-dialog", show);
        }
    }

    fn download(&self, release: Release) {
        let (client, events, installed) = (
            self.client.clone(),
            self.events.0.clone(),
            self.installed.clone(),
        );
        spawn("update-download", move || {
            let result = fetch(&client, &release, &events, PUBLIC_KEY).map(|file| Ready {
                version: release.version.clone(),
                installed,
                file,
            });
            let _ = events.send(Event::Downloaded(result));
        });
    }
}

/// Downloads the release's file into the temporary folder and verifies it.
fn fetch(
    client: &ampli_net::Client,
    release: &Release,
    events: &Sender<Event>,
    key: &str,
) -> Result<PathBuf, String> {
    let download = release.download.as_ref().ok_or("nothing to download")?;
    let name = download
        .url
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && !n.contains(['\\', ':']))
        .unwrap_or("ampli-update");
    let dir = std::env::temp_dir().join("ampli-update");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot save the download: {e}"))?;
    let mut data = Progress {
        data: Vec::new(),
        events,
        reported: 0,
    };
    client
        .download_to(&download.url, &mut data)
        .map_err(|e| format!("cannot download it: {e}"))?;
    verify(&data.data, &download.signature, key)?;
    let file = dir.join(name);
    std::fs::write(&file, &data.data).map_err(|e| format!("cannot save the download: {e}"))?;
    Ok(file)
}

/// Collects the download, telling how far it is every megabyte or so.
struct Progress<'a> {
    data: Vec<u8>,
    events: &'a Sender<Event>,
    reported: usize,
}

impl Write for Progress<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.data.extend_from_slice(buf);
        if self.data.len() - self.reported >= 1 << 20 {
            self.reported = self.data.len();
            let _ = self.events.send(Event::Progress(self.data.len() as u64));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("cannot start {name}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.2"));
        assert!(newer("v1.0.0", "0.99.99"));
        assert!(newer("1.0.0", "1.0.0-beta"));
        assert!(!newer("1.0.0-beta", "1.0.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
    }

    fn manifest(version: &str) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "version": version,
            "notes": "Casting",
            "pub_date": "2026-12-12T00:00:00Z",
            "platforms": {
                platform(): {"url": "https://x/ampli_setup.exe", "signature": "c2ln", "format": "nsis"},
                "other-arch": {"url": "https://x/other", "signature": "c2ln", "format": "appimage"},
            }
        }))
        .unwrap()
    }

    #[test]
    fn a_newer_release_is_offered_and_installed_only_where_it_can_be() {
        assert_eq!(
            offer(manifest("0.1.0"), "0.1.0", &Installed::Nsis, "key"),
            None
        );
        let release = offer(manifest("0.2.0"), "0.1.0", &Installed::Nsis, "key").unwrap();
        assert_eq!(release.version, "0.2.0");
        assert!(release.can_install());
        assert_eq!(
            release.page(),
            "https://github.com/jaxx/ampli/releases/tag/v0.2.0"
        );
        // The portable zip, a build without a key, another package format: only told.
        assert!(
            !offer(manifest("0.2.0"), "0.1.0", &Installed::Other, "key")
                .unwrap()
                .can_install()
        );
        assert!(
            !offer(manifest("0.2.0"), "0.1.0", &Installed::Nsis, " ")
                .unwrap()
                .can_install()
        );
        let image = Installed::AppImage("/x/ampli.AppImage".into());
        assert!(
            !offer(manifest("0.2.0"), "0.1.0", &image, "key")
                .unwrap()
                .can_install()
        );
    }

    /// A signature in the form `cargo packager signer sign` writes (minisign, base64), over "ampli update test\n", with a throwaway key.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ0NTg5NUJCM0I2MzUxNEIKUldSTFVXTTd1NVZZMU9rSXVaV3NmSXVySDd3ME1MYk1aRnJWTkdwcEdUdUViNXZ1OGIyQ3h6c3gK";
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNhcmdvLXBhY2thZ2VyIHNlY3JldCBrZXkKUlVSTFVXTTd1NVZZMU5YMTJwaktYUjFiM3hSZ2VvOHlsSkpRNjd1N1ZsSTN4czJzb0YwbkUvUk5XN0ozY0EyZmxzY2dwRXZBOUx2N0lwTDF0SW84T2NZQ3R3bU51NFhjMndzPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzY1MDAwMDAwCWZpbGU6dGVzdC50eHQKd2RTK3NKeEE5ZzZKWHowKzdkcVVwdDdIdXpsNDA4SDVKdW8rcXhCNUZkYmpOS3NBWVdJUjRGZjl3c0NKYVhBcjlGT3E4Z3FLbm9nWFFCVXNLRXFnQ2c9PQo=";

    #[test]
    fn only_downloads_signed_by_the_release_key_verify() {
        assert_eq!(
            verify(b"ampli update test\n", TEST_SIGNATURE, TEST_KEY),
            Ok(())
        );
        assert!(verify(b"ampli update test!\n", TEST_SIGNATURE, TEST_KEY).is_err());
        assert!(verify(b"ampli update test\n", "bm90IGEgc2lnbmF0dXJl", TEST_KEY).is_err());
    }

    /// Serves `body` once on a local port; returns its address.
    fn serve_once(body: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Read;
            let (mut socket, _) = listener.accept().unwrap();
            let _ = socket.read(&mut [0u8; 2048]);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            socket.write_all(head.as_bytes()).unwrap();
            socket.write_all(body).unwrap();
        });
        format!("http://127.0.0.1:{port}/ampli_test-setup.exe")
    }

    #[test]
    fn a_download_is_kept_only_when_its_signature_verifies() {
        let client = ampli_net::Client::new(None);
        let (events, _rx) = mpsc::channel();
        let release = |url: String| Release {
            version: "9.9.9".into(),
            notes: String::new(),
            download: Some(Download {
                url,
                signature: TEST_SIGNATURE.into(),
                format: "nsis".into(),
            }),
        };
        let good = release(serve_once(b"ampli update test\n"));
        let file = fetch(&client, &good, &events, TEST_KEY).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"ampli update test\n");
        assert!(file.ends_with("ampli_test-setup.exe"));
        let _ = std::fs::remove_file(&file);

        // Tampered with on the way: refused, nothing kept.
        let bad = release(serve_once(b"ampli update test, changed\n"));
        let error = fetch(&client, &bad, &events, TEST_KEY).unwrap_err();
        assert!(error.contains("not signed"), "{error}");
        assert!(!file.exists());
    }

    #[test]
    fn the_built_in_release_key_is_readable() {
        // An empty key is allowed (builds that only point to the release page).
        if PUBLIC_KEY.trim().is_empty() {
            return;
        }
        let text = base64::engine::general_purpose::STANDARD
            .decode(PUBLIC_KEY.trim())
            .expect("app/update-key.pub is base64");
        let text = String::from_utf8(text).expect("a text key");
        assert!(
            minisign_verify::PublicKey::decode(&text).is_ok(),
            "app/update-key.pub is a minisign public key"
        );
        // And a signature from another key is refused with it.
        assert!(verify(b"ampli update test\n", TEST_SIGNATURE, PUBLIC_KEY).is_err());
    }

    #[test]
    fn the_last_check_and_the_skipped_version_are_remembered() {
        let dir = std::env::temp_dir().join(format!("ampli-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("update.txt");
        assert_eq!(Remembered::load(Some(&file)), Remembered::default());
        let r = Remembered {
            last_check: 1_765_000_000,
            skipped: Some("0.2.0".into()),
        };
        r.save(Some(&file));
        assert_eq!(Remembered::load(Some(&file)), r);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
