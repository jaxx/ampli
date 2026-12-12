//! Casting to DLNA media renderers (TVs and speakers that play from the network): UPnP's
//! AVTransport service over plain HTTP (SOAP). The renderer is told to play ampli's stream as
//! LPCM, DLNA's uncompressed format that every renderer has to support.

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::cast::{CastState, Device, Kind, Session};

const AV_TRANSPORT: &str = "urn:schemas-upnp-org:service:AVTransport:1";
/// DLNA flags for a live stream: streaming transfer, background and stall allowed, DLNA 1.5.
const LIVE_FLAGS: &str = "01700000000000000000000000000000";

/// The renderer's name and the address of its AVTransport control, from its description.
pub fn describe(xml: &str, location: &str) -> Option<(String, String)> {
    let device = xml.find("urn:schemas-upnp-org:device:MediaRenderer:")?;
    let services = &xml[device..];
    let service = services
        .split("<service>")
        .find(|s| s.contains(AV_TRANSPORT))?;
    let control = element(service, "controlURL")?;
    let base = element(xml, "URLBase").unwrap_or_else(|| location.to_owned());
    let name = crate::cast::friendly_name(xml)?;
    Some((name, resolve(&base, &control)))
}

/// `path` against the address `base` (scheme, host and port taken from it).
fn resolve(base: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_owned();
    }
    let after_scheme = base.find("://").map_or(0, |i| i + 3);
    let host_end = base[after_scheme..]
        .find('/')
        .map_or(base.len(), |i| after_scheme + i);
    let slash = if path.starts_with('/') { "" } else { "/" };
    format!("{}{slash}{path}", &base[..host_end])
}

/// The text of the first `<name>` element (any namespace prefix).
fn element(xml: &str, name: &str) -> Option<String> {
    let mut rest = xml;
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let end = rest.find('>')?;
        let tag = &rest[..end];
        let local = tag.rsplit(':').next().unwrap_or(tag);
        if local == name {
            let body = &rest[end + 1..];
            let close = body.find("</")?;
            return Some(unescape(body[..close].trim()));
        }
    }
    None
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `H:MM:SS` (with an optional fraction), as renderers report positions.
fn parse_time(text: &str) -> Option<Duration> {
    let mut seconds = 0.0;
    for part in text.trim().split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// What the renderer is told to play: ampli's stream as LPCM, with a title.
fn metadata(url: &str, rate: u32, title: &str) -> (String, String) {
    // DLNA's LPCM profile is 44.1 or 48 kHz; other rates play without the profile name.
    let profile = if rate == 44_100 || rate == 48_000 {
        "DLNA.ORG_PN=LPCM;"
    } else {
        ""
    };
    let protocol = format!(
        "http-get:*:audio/L16;rate={rate};channels=2:{profile}DLNA.ORG_OP=00;DLNA.ORG_CI=0;\
         DLNA.ORG_FLAGS={LIVE_FLAGS}"
    );
    let didl = format!(
        "<DIDL-Lite xmlns=\"urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:upnp=\"urn:schemas-upnp-org:metadata-1-0/upnp/\">\
         <item id=\"ampli\" parentID=\"0\" restricted=\"1\">\
         <dc:title>{}</dc:title><upnp:artist>ampli</upnp:artist>\
         <upnp:class>object.item.audioItem.musicTrack</upnp:class>\
         <res protocolInfo=\"{}\">{}</res></item></DIDL-Lite>",
        escape(title),
        escape(&protocol),
        escape(url)
    );
    (protocol, didl)
}

/// The DLNA headers ampli's stream answers with (see `cast_server`).
pub fn stream_headers(rate: u32) -> String {
    let profile = if rate == 44_100 || rate == 48_000 {
        "DLNA.ORG_PN=LPCM;"
    } else {
        ""
    };
    format!(
        "Content-Type: audio/L16;rate={rate};channels=2\r\n\
         transferMode.dlna.org: Streaming\r\n\
         contentFeatures.dlna.org: {profile}DLNA.ORG_OP=00;DLNA.ORG_CI=0;DLNA.ORG_FLAGS={LIVE_FLAGS}\r\n"
    )
}

/// One AVTransport action; its answer's body.
fn soap(
    agent: &ampli_net::ureq::Agent,
    control: &str,
    action: &str,
    args: &[(&str, &str)],
) -> Result<String, String> {
    let mut body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{AV_TRANSPORT}\"><InstanceID>0</InstanceID>"
    );
    for (name, value) in args {
        body.push_str(&format!("<{name}>{}</{name}>", escape(value)));
    }
    body.push_str(&format!("</u:{action}></s:Body></s:Envelope>"));
    agent
        .post(control)
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPACTION", format!("\"{AV_TRANSPORT}#{action}\""))
        .send(body.as_str())
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| match e {
            ampli_net::ureq::Error::StatusCode(code) => {
                format!("the device refused {action} ({code})")
            }
            other => format!("{action}: {other}"),
        })
}

#[derive(Debug)]
enum Request {
    Pause,
    Play,
    Stop,
}

#[derive(Debug)]
struct Shared {
    state: CastState,
    played: Option<(Duration, Instant, bool)>,
}

/// A renderer playing ampli's stream; stopped when dropped.
#[derive(Debug)]
pub struct DlnaSession {
    device: Device,
    requests: Sender<Request>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<thread::JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl DlnaSession {
    /// Has `device` play ampli's stream from this computer's `stream_port`, sampled at `rate`.
    pub fn start(device: Device, stream_port: u16, rate: u32, title: String) -> DlnaSession {
        let (requests, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared {
            state: CastState::Connecting,
            played: None,
        }));
        let mine = Arc::clone(&shared);
        let control = match &device.kind {
            Kind::Dlna { control } => control.clone(),
            Kind::Cast => String::new(),
        };
        let thread = thread::Builder::new()
            .name("dlna".into())
            .spawn(move || {
                let end = run(&control, stream_port, rate, &title, &rx, &mine).err();
                lock(&mine).state = CastState::Ended(end);
            })
            .ok();
        DlnaSession {
            device,
            requests,
            shared,
            thread,
        }
    }
}

impl Session for DlnaSession {
    fn device(&self) -> &Device {
        &self.device
    }

    fn state(&self) -> CastState {
        lock(&self.shared).state.clone()
    }

    fn pause(&self) {
        let _ = self.requests.send(Request::Pause);
    }

    fn play(&self) {
        let _ = self.requests.send(Request::Play);
    }

    fn played(&self) -> Option<Duration> {
        let (at, when, moving) = lock(&self.shared).played?;
        Some(if moving { at + when.elapsed() } else { at })
    }
}

impl Drop for DlnaSession {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// This computer's address as the renderer sees it: connect to its control port and look.
fn local_address(control: &str) -> Result<IpAddr, String> {
    let after = control.find("://").map_or(0, |i| i + 3);
    let host = control[after..].split('/').next().unwrap_or_default();
    let address: SocketAddr = host
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or("the device's address is unreadable")?;
    let socket = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|e| format!("cannot reach the device: {e}"))?;
    socket
        .local_addr()
        .map(|a| a.ip())
        .map_err(|e| e.to_string())
}

fn run(
    control: &str,
    stream_port: u16,
    rate: u32,
    title: &str,
    requests: &Receiver<Request>,
    shared: &Mutex<Shared>,
) -> Result<(), String> {
    let agent = ampli_net::agent();
    let host = local_address(control)?;
    let url = format!("http://{}/ampli.l16", SocketAddr::new(host, stream_port));
    let (_, didl) = metadata(&url, rate, title);
    // Whatever it played before ends first (some renderers refuse a new address otherwise).
    let _ = soap(&agent, control, "Stop", &[]);
    soap(
        &agent,
        control,
        "SetAVTransportURI",
        &[("CurrentURI", &url), ("CurrentURIMetaData", &didl)],
    )?;
    soap(&agent, control, "Play", &[("Speed", "1")])?;
    let started = Instant::now();
    let mut seen_playing = false;
    let mut failures = 0;
    let mut last_poll = Instant::now() - Duration::from_secs(1);
    loop {
        match requests.recv_timeout(Duration::from_millis(100)) {
            Ok(Request::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = soap(&agent, control, "Stop", &[]);
                return Ok(());
            }
            Ok(Request::Pause) => {
                soap(&agent, control, "Pause", &[])?;
            }
            Ok(Request::Play) => {
                soap(&agent, control, "Play", &[("Speed", "1")])?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if last_poll.elapsed() < Duration::from_secs(1) {
            continue;
        }
        last_poll = Instant::now();
        // What it is doing, and how far it has played.
        let info = match soap(&agent, control, "GetTransportInfo", &[]) {
            Ok(info) => {
                failures = 0;
                info
            }
            Err(e) => {
                failures += 1;
                if failures >= 5 {
                    return Err(format!("the device stopped answering ({e})"));
                }
                continue;
            }
        };
        let state = element(&info, "CurrentTransportState").unwrap_or_default();
        let moving = state == "PLAYING";
        if let Ok(position) = soap(&agent, control, "GetPositionInfo", &[])
            && let Some(at) = element(&position, "RelTime").and_then(|t| parse_time(&t))
            && matches!(state.as_str(), "PLAYING" | "PAUSED_PLAYBACK")
        {
            lock(shared).played = Some((at, Instant::now(), moving));
        }
        match state.as_str() {
            "PLAYING" => {
                seen_playing = true;
                lock(shared).state = CastState::Playing;
            }
            "PAUSED_PLAYBACK" => lock(shared).state = CastState::Paused,
            "STOPPED" | "NO_MEDIA_PRESENT" if seen_playing => {
                return Err("the device stopped".into());
            }
            _ if !seen_playing && started.elapsed() > Duration::from_secs(30) => {
                return Err("the device did not start playing".into());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Samsung TV's description, shortened.
    const SAMSUNG: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
  <device>
    <deviceType>urn:schemas-upnp-org:device:MediaRenderer:1</deviceType>
    <friendlyName>[TV] Samsung 6 Series (43)</friendlyName>
    <serviceList>
      <service>
        <serviceType>urn:schemas-upnp-org:service:RenderingControl:1</serviceType>
        <controlURL>/upnp/control/RenderingControl1</controlURL>
      </service>
      <service>
        <serviceType>urn:schemas-upnp-org:service:AVTransport:1</serviceType>
        <controlURL>/upnp/control/AVTransport1</controlURL>
      </service>
    </serviceList>
  </device>
</root>"#;

    #[test]
    fn renderers_are_read_from_their_description() {
        assert_eq!(
            describe(SAMSUNG, "http://192.168.1.156:9197/dmr"),
            Some((
                "[TV] Samsung 6 Series (43)".into(),
                "http://192.168.1.156:9197/upnp/control/AVTransport1".into()
            ))
        );
        let relative = SAMSUNG.replace("/upnp/control/AVTransport1", "AVTransport/control");
        assert_eq!(
            describe(&relative, "http://10.0.0.5:49152/desc.xml")
                .unwrap()
                .1,
            "http://10.0.0.5:49152/AVTransport/control"
        );
        let not_a_renderer = SAMSUNG.replace("MediaRenderer", "MediaServer");
        assert_eq!(describe(&not_a_renderer, "http://x/"), None);
    }

    #[test]
    fn answers_and_times_are_read() {
        let answer = r#"<s:Envelope><s:Body><u:GetTransportInfoResponse xmlns:u="urn:schemas-upnp-org:service:AVTransport:1"><CurrentTransportState>PAUSED_PLAYBACK</CurrentTransportState></u:GetTransportInfoResponse></s:Body></s:Envelope>"#;
        assert_eq!(
            element(answer, "CurrentTransportState").as_deref(),
            Some("PAUSED_PLAYBACK")
        );
        assert_eq!(element(answer, "RelTime"), None);
        assert_eq!(parse_time("0:01:05"), Some(Duration::from_secs(65)));
        assert_eq!(
            parse_time("1:00:00.500"),
            Some(Duration::from_millis(3_600_500))
        );
        assert_eq!(parse_time("NOT_IMPLEMENTED"), None);
    }

    #[test]
    fn the_stream_is_offered_as_lpcm() {
        let (protocol, didl) = metadata("http://192.168.1.173:5000/ampli.l16", 48_000, "R&B");
        assert!(
            protocol.starts_with("http-get:*:audio/L16;rate=48000;channels=2:DLNA.ORG_PN=LPCM;")
        );
        assert!(didl.contains("<dc:title>R&amp;B</dc:title>"));
        assert!(didl.contains(">http://192.168.1.173:5000/ampli.l16</res>"));
        let (protocol, _) = metadata("http://x/ampli.l16", 96_000, "ampli");
        assert!(
            !protocol.contains("DLNA.ORG_PN"),
            "no LPCM profile at 96 kHz"
        );
        assert!(
            stream_headers(44_100).contains("Content-Type: audio/L16;rate=44100;channels=2\r\n")
        );
    }
}
