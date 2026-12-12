//! Casting to Chromecast and Cast-enabled TVs and speakers, spoken by ampli itself (no extra
//! crates for the protocol).
//!
//! The Cast protocol: TLS to port 8009, where each message is a 4-byte big-endian length and a
//! small protobuf `CastMessage` (source, destination, namespace, a JSON text). ampli connects to
//! the device, starts its Default Media Receiver and has it play ampli's own stream (see
//! [`crate::cast_server`]). Devices are found with SSDP, which Cast devices answer.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The Default Media Receiver: Google's player app on every Cast device.
const MEDIA_RECEIVER: &str = "CC1AD845";
const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
const SENDER: &str = "sender-ampli";
const PORT: u16 = 8009;

/// A device found on the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub address: IpAddr,
    pub kind: Kind,
}

/// How ampli talks to a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The Cast protocol (Chromecast, TVs with Chromecast built in).
    Cast,
    /// UPnP AVTransport, at this control address (DLNA renderers; see [`crate::dlna`]).
    Dlna { control: String },
}

/// A device playing ampli's stream, whichever way ampli talks to it. Ends when dropped.
pub trait Session: Send {
    fn device(&self) -> &Device;
    fn state(&self) -> CastState;
    fn pause(&self);
    fn play(&self);
    /// How far into the stream the device is now, by its last report.
    fn played(&self) -> Option<Duration>;
}

// ---------------------------------------------------------------------------------------------
// Messages

/// One `CastMessage`: protocol version 0, text payload.
#[derive(Debug, Clone, PartialEq)]
struct Message {
    source: String,
    destination: String,
    namespace: String,
    payload: String,
}

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn put_text(out: &mut Vec<u8>, field: u8, text: &str) {
    out.push(field << 3 | 2);
    put_varint(out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
}

impl Message {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[1 << 3, 0]); // protocol_version: CASTV2_1_0
        put_text(&mut out, 2, &self.source);
        put_text(&mut out, 3, &self.destination);
        put_text(&mut out, 4, &self.namespace);
        out.extend_from_slice(&[5 << 3, 0]); // payload_type: STRING
        put_text(&mut out, 6, &self.payload);
        out
    }

    fn decode(mut data: &[u8]) -> io::Result<Message> {
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a Cast message");
        let varint = |data: &mut &[u8]| -> io::Result<u64> {
            let mut n = 0u64;
            for shift in (0..64).step_by(7) {
                let (&b, rest) = data.split_first().ok_or_else(bad)?;
                *data = rest;
                n |= u64::from(b & 0x7f) << shift;
                if b < 0x80 {
                    return Ok(n);
                }
            }
            Err(bad())
        };
        let mut message = Message {
            source: String::new(),
            destination: String::new(),
            namespace: String::new(),
            payload: String::new(),
        };
        while !data.is_empty() {
            let key = varint(&mut data)?;
            match key & 7 {
                0 => {
                    varint(&mut data)?;
                }
                2 => {
                    let len = varint(&mut data)? as usize;
                    if len > data.len() {
                        return Err(bad());
                    }
                    let (value, rest) = data.split_at(len);
                    data = rest;
                    let text = String::from_utf8_lossy(value).into_owned();
                    match key >> 3 {
                        2 => message.source = text,
                        3 => message.destination = text,
                        4 => message.namespace = text,
                        6 => message.payload = text,
                        _ => {} // binary payloads: not used by these namespaces
                    }
                }
                _ => return Err(bad()),
            }
        }
        Ok(message)
    }
}

// ---------------------------------------------------------------------------------------------
// Connection

/// Cast devices present a certificate of their own making, which no authority signs. Senders
/// accept it; the device's identity is not checked (as with every Cast sender that doesn't do
/// Google's device authentication), only the connection is encrypted.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

type Tls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

struct Connection {
    tls: Tls,
    request_id: u64,
}

impl Connection {
    fn open(address: IpAddr) -> io::Result<Connection> {
        let tcp =
            TcpStream::connect_timeout(&SocketAddr::new(address, PORT), Duration::from_secs(5))?;
        tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
        tcp.set_nodelay(true)?;
        // ring, as in ampli-net (see `ampli_net::agent`): the post-quantum key exchange it
        // lacks is not needed here.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::IpAddress(address.into());
        let client =
            rustls::ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
        Ok(Connection {
            tls: rustls::StreamOwned::new(client, tcp),
            request_id: 0,
        })
    }

    /// This computer's address as the device sees it: where it can fetch ampli's stream.
    fn local_address(&self) -> io::Result<IpAddr> {
        Ok(self.tls.sock.local_addr()?.ip())
    }

    fn send(&mut self, destination: &str, namespace: &str, mut payload: Value) -> io::Result<u64> {
        // Requests get an id; their answers carry it back.
        let id = if namespace == NS_RECEIVER || namespace == NS_MEDIA {
            self.request_id += 1;
            payload["requestId"] = json!(self.request_id);
            self.request_id
        } else {
            0
        };
        let body = Message {
            source: SENDER.into(),
            destination: destination.into(),
            namespace: namespace.into(),
            payload: payload.to_string(),
        }
        .encode();
        self.tls.write_all(&(body.len() as u32).to_be_bytes())?;
        self.tls.write_all(&body)?;
        self.tls.flush()?;
        Ok(id)
    }

    /// The next message; `None` when the read timed out with nothing.
    fn receive(&mut self) -> io::Result<Option<(String, Value)>> {
        let mut len = [0u8; 4];
        match self.tls.read_exact(&mut len) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
        let len = u32::from_be_bytes(len) as usize;
        if len > 1 << 20 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message too long",
            ));
        }
        let mut body = vec![0u8; len];
        self.tls.read_exact(&mut body)?;
        let message = Message::decode(&body)?;
        let payload = serde_json::from_str(&message.payload).unwrap_or(Value::Null);
        Ok(Some((message.namespace, payload)))
    }

    /// Waits for an answer of `kind` (answering heartbeats meanwhile).
    fn expect(&mut self, kind: &str, within: Duration) -> io::Result<Value> {
        let end = Instant::now() + within;
        while Instant::now() < end {
            let Some((namespace, payload)) = self.receive()? else {
                continue;
            };
            if namespace == NS_HEARTBEAT && payload["type"] == "PING" {
                self.send("receiver-0", NS_HEARTBEAT, json!({"type": "PONG"}))?;
            } else if payload["type"] == kind {
                return Ok(payload);
            } else if matches!(
                payload["type"].as_str(),
                Some("LOAD_FAILED" | "LAUNCH_ERROR" | "INVALID_REQUEST")
            ) {
                return Err(io::Error::other(format!(
                    "the device refused: {}",
                    payload["type"]
                )));
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no {kind} from the device"),
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// Sessions

/// What a cast session is doing, for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CastState {
    Connecting,
    /// The device plays ampli's stream (or buffers it).
    Playing,
    Paused,
    /// Over: stopped by ampli, closed on the device, or failed (with why).
    Ended(Option<String>),
}

#[derive(Debug)]
enum Request {
    Pause,
    Play,
    Stop,
}

/// What the session thread reports.
#[derive(Debug)]
struct Shared {
    state: CastState,
    /// How far the device has played the stream (`currentTime`), when it said so, and whether
    /// it is moving on (playing, not paused or buffering).
    played: Option<(Duration, Instant, bool)>,
}

/// A connection to a device that plays ampli's stream; ends when dropped.
#[derive(Debug)]
pub struct CastSession {
    pub device: Device,
    requests: Sender<Request>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl CastSession {
    /// Connects to `device` and has it play `stream` (an address on this computer, whose host
    /// is filled in once it is known which of this computer's addresses the device reaches);
    /// `title` shows on the device.
    pub fn start(device: Device, stream_port: u16, title: String) -> CastSession {
        let (requests, rx) = mpsc::channel();
        let shared = Arc::new(Mutex::new(Shared {
            state: CastState::Connecting,
            played: None,
        }));
        let mine = Arc::clone(&shared);
        let address = device.address;
        let thread = thread::Builder::new()
            .name("cast".into())
            .spawn(move || {
                let end = match run(address, stream_port, &title, &rx, &mine) {
                    Ok(()) => None,
                    Err(e) => Some(e.to_string()),
                };
                lock(&mine).state = CastState::Ended(end);
            })
            .ok();
        CastSession {
            device,
            requests,
            shared,
            thread,
        }
    }
}

impl Session for CastSession {
    fn device(&self) -> &Device {
        &self.device
    }

    fn state(&self) -> CastState {
        lock(&self.shared).state.clone()
    }

    fn played(&self) -> Option<Duration> {
        let (at, when, moving) = lock(&self.shared).played?;
        Some(if moving { at + when.elapsed() } else { at })
    }

    fn pause(&self) {
        let _ = self.requests.send(Request::Pause);
    }

    fn play(&self) {
        let _ = self.requests.send(Request::Play);
    }
}

impl Drop for CastSession {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn run(
    address: IpAddr,
    stream_port: u16,
    title: &str,
    requests: &Receiver<Request>,
    shared: &Mutex<Shared>,
) -> io::Result<()> {
    let mut c = Connection::open(address)?;
    c.send("receiver-0", NS_CONNECTION, json!({"type": "CONNECT"}))?;
    c.send(
        "receiver-0",
        NS_RECEIVER,
        json!({"type": "LAUNCH", "appId": MEDIA_RECEIVER}),
    )?;
    // The receiver reports the started app: where to talk to it.
    let (transport, session) = loop {
        let status = c.expect("RECEIVER_STATUS", Duration::from_secs(20))?;
        let app = status["status"]["applications"]
            .as_array()
            .and_then(|apps| apps.iter().find(|a| a["appId"] == MEDIA_RECEIVER).cloned());
        if let Some(app) = app
            && let (Some(t), Some(s)) = (app["transportId"].as_str(), app["sessionId"].as_str())
        {
            break (t.to_owned(), s.to_owned());
        }
    };
    c.send(&transport, NS_CONNECTION, json!({"type": "CONNECT"}))?;
    let host = c.local_address()?;
    let url = format!("http://{}/ampli.wav", SocketAddr::new(host, stream_port));
    c.send(
        &transport,
        NS_MEDIA,
        json!({
            "type": "LOAD",
            "sessionId": session,
            "autoplay": true,
            "media": {
                "contentId": url,
                "contentType": "audio/wav",
                "streamType": "LIVE",
                "metadata": {"metadataType": 3, "title": title, "artist": "ampli"},
            },
        }),
    )?;
    // Short reads from here on, so requests are handled quickly.
    c.tls
        .sock
        .set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut media_session: Option<u64> = None;
    let mut last_ping = Instant::now();
    let mut last_status = Instant::now();
    loop {
        // Requests from ampli.
        loop {
            match requests.try_recv() {
                Ok(Request::Stop) | Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = c.send(
                        "receiver-0",
                        NS_RECEIVER,
                        json!({"type": "STOP", "sessionId": session}),
                    );
                    return Ok(());
                }
                Ok(request) => {
                    if let Some(id) = media_session {
                        let kind = if matches!(request, Request::Pause) {
                            "PAUSE"
                        } else {
                            "PLAY"
                        };
                        c.send(
                            &transport,
                            NS_MEDIA,
                            json!({"type": kind, "mediaSessionId": id}),
                        )?;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if last_ping.elapsed() > Duration::from_secs(5) {
            c.send("receiver-0", NS_HEARTBEAT, json!({"type": "PING"}))?;
            last_ping = Instant::now();
        }
        // The device's position, now and then, to measure how far behind ampli it plays.
        if let Some(id) = media_session
            && last_status.elapsed() > Duration::from_secs(2)
        {
            c.send(
                &transport,
                NS_MEDIA,
                json!({"type": "GET_STATUS", "mediaSessionId": id}),
            )?;
            last_status = Instant::now();
        }
        let Some((namespace, payload)) = c.receive()? else {
            continue;
        };
        match (
            namespace.as_str(),
            payload["type"].as_str().unwrap_or_default(),
        ) {
            (NS_HEARTBEAT, "PING") => {
                c.send("receiver-0", NS_HEARTBEAT, json!({"type": "PONG"}))?;
            }
            (NS_MEDIA, "MEDIA_STATUS") => {
                for entry in payload["status"].as_array().into_iter().flatten() {
                    if let Some(id) = entry["mediaSessionId"].as_u64() {
                        media_session = Some(id);
                    }
                    let player = entry["playerState"].as_str();
                    // While buffering the device says 0: only playing and paused positions count.
                    if matches!(player, Some("PLAYING" | "PAUSED"))
                        && let Some(at) = entry["currentTime"]
                            .as_f64()
                            .filter(|t| t.is_finite() && *t >= 0.0)
                    {
                        lock(shared).played = Some((
                            Duration::from_secs_f64(at),
                            Instant::now(),
                            player == Some("PLAYING"),
                        ));
                    }
                    match player {
                        Some("PLAYING" | "BUFFERING") => lock(shared).state = CastState::Playing,
                        Some("PAUSED") => lock(shared).state = CastState::Paused,
                        // IDLE without a reason comes first, before buffering starts.
                        Some("IDLE") if entry["idleReason"].is_string() => {
                            let reason = entry["idleReason"].as_str().unwrap_or_default();
                            return Err(io::Error::other(match reason {
                                "ERROR" => "the device could not play ampli's stream".to_owned(),
                                other => format!("the device stopped ({})", other.to_lowercase()),
                            }));
                        }
                        _ => {}
                    }
                }
            }
            (NS_MEDIA, "LOAD_FAILED") => {
                return Err(io::Error::other("the device could not play ampli's stream"));
            }
            (NS_RECEIVER, "RECEIVER_STATUS") => {
                // Another app took over the device (or it was stopped there).
                let ours = payload["status"]["applications"]
                    .as_array()
                    .is_some_and(|apps| apps.iter().any(|a| a["sessionId"] == session.as_str()));
                if !ours {
                    return Err(io::Error::other("casting was stopped on the device"));
                }
            }
            (NS_CONNECTION, "CLOSE") => {
                return Err(io::Error::other("the device closed the connection"));
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Discovery

/// Looks for devices to cast to on the local networks for about `wait`: SSDP searches sent from
/// each of this computer's network addresses (so they also go out where a virtual adapter has
/// the default route), for Cast devices and for DLNA media renderers. Each one's name comes from
/// its description. A device that speaks both is cast to.
pub fn discover(wait: Duration) -> Vec<Device> {
    let sources: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => Some(ip),
            _ => None,
        })
        .collect();
    let search = |target: &str| {
        format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
             MX: 1\r\nST: {target}\r\n\r\n"
        )
    };
    let searches = [
        search("urn:dial-multiscreen-org:service:dial:1"),
        search(RENDERER),
    ];
    let sockets: Vec<UdpSocket> = sources
        .iter()
        .filter_map(|&ip| {
            let socket = UdpSocket::bind((ip, 0)).ok()?;
            socket
                .set_read_timeout(Some(Duration::from_millis(100)))
                .ok()?;
            for search in &searches {
                socket
                    .send_to(search.as_bytes(), ("239.255.255.250", 1900))
                    .ok()?;
            }
            Some(socket)
        })
        .collect();
    let mut casts: Vec<(IpAddr, String)> = Vec::new();
    let mut renderers: Vec<(IpAddr, String)> = Vec::new();
    let end = Instant::now() + wait;
    let mut buf = [0u8; 2048];
    while Instant::now() < end && !sockets.is_empty() {
        for socket in &sockets {
            let Ok((n, from)) = socket.recv_from(&mut buf) else {
                continue;
            };
            let answer = String::from_utf8_lossy(&buf[..n]);
            if let Some(location) = cast_location(&answer)
                && !casts.iter().any(|(ip, _)| *ip == from.ip())
            {
                casts.push((from.ip(), location));
            } else if let Some(location) = renderer_location(&answer)
                && !renderers.iter().any(|(_, l)| *l == location)
            {
                renderers.push((from.ip(), location));
            }
        }
    }
    // DIAL is also how TVs start their YouTube or Netflix apps: only devices that answer on
    // the Cast port are Cast devices.
    casts.retain(|(address, _)| {
        TcpStream::connect_timeout(&SocketAddr::new(*address, PORT), Duration::from_millis(800))
            .is_ok()
    });
    let agent = ampli_net::agent();
    let description = |location: &str| {
        agent
            .get(location)
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok())
    };
    let mut devices: Vec<Device> = casts
        .iter()
        .map(|(address, location)| Device {
            name: description(location)
                .and_then(|xml| friendly_name(&xml))
                .unwrap_or_else(|| address.to_string()),
            address: *address,
            kind: Kind::Cast,
        })
        .collect();
    for (address, location) in renderers {
        if casts.iter().any(|(ip, _)| *ip == address) {
            continue;
        }
        if let Some((name, control)) =
            description(&location).and_then(|xml| crate::dlna::describe(&xml, &location))
        {
            devices.push(Device {
                name,
                address,
                kind: Kind::Dlna { control },
            });
        }
    }
    devices
}

/// What DLNA media renderers answer to.
const RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";

/// The description address in an SSDP answer from a DLNA media renderer.
fn renderer_location(answer: &str) -> Option<String> {
    let mut location = None;
    let mut renderer = false;
    for line in answer.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "location" => location = Some(value.trim().to_owned()),
            "st" | "nt" => renderer |= value.trim() == RENDERER,
            _ => {}
        }
    }
    location.filter(|l| renderer && l.starts_with("http://"))
}

/// The description address in an SSDP answer from a Cast device.
fn cast_location(answer: &str) -> Option<String> {
    let mut location = None;
    let mut cast = false;
    for line in answer.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "location" => location = Some(value.trim().to_owned()),
            "server" => cast |= value.contains("Chromecast") || value.contains("Cast/"),
            "st" => cast |= value.contains("dial-multiscreen"),
            _ => {}
        }
    }
    location.filter(|l| cast && l.starts_with("http://"))
}

pub(crate) fn friendly_name(xml: &str) -> Option<String> {
    let start = xml.find("<friendlyName>")? + "<friendlyName>".len();
    let end = start + xml[start..].find("</friendlyName>")?;
    let name = xml[start..end]
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&apos;", "'")
        .replace("&quot;", "\"");
    Some(name.trim().to_owned()).filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let message = Message {
            source: SENDER.into(),
            destination: "receiver-0".into(),
            namespace: NS_RECEIVER.into(),
            payload: json!({"type": "LAUNCH", "appId": MEDIA_RECEIVER, "requestId": 1, "x": "ü".repeat(80)})
                .to_string(),
        };
        let bytes = message.encode();
        // protocol_version 0, then the source as field 2.
        assert_eq!(&bytes[..4], &[0x08, 0x00, 0x12, SENDER.len() as u8]);
        assert_eq!(Message::decode(&bytes).unwrap(), message);
        assert!(Message::decode(&[0x12, 0x05, b'a']).is_err(), "cut short");
        assert!(Message::decode(&[0x0b]).is_err(), "unknown wire type");
    }

    #[test]
    fn ssdp_answers_from_cast_devices() {
        let answer = "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\n\
            LOCATION: http://192.168.1.219:8008/ssdp/device-desc.xml\r\n\
            SERVER: Linux/5.15, UPnP/1.0, Chromecast/1.6.18\r\nST: upnp:rootdevice\r\n\r\n";
        assert_eq!(
            cast_location(answer).as_deref(),
            Some("http://192.168.1.219:8008/ssdp/device-desc.xml")
        );
        let router = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.1:5000/rootDesc.xml\r\n\
            SERVER: Linux UPnP/1.0 MiniUPnPd/2.0\r\nST: upnp:rootdevice\r\n\r\n";
        assert_eq!(cast_location(router), None);
        let renderer = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.156:9197/dmr\r\n\
            SERVER: SHP, UPnP/1.0, Samsung UPnP SDK/1.0\r\n\
            ST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
        assert_eq!(cast_location(renderer), None);
        assert_eq!(
            renderer_location(renderer).as_deref(),
            Some("http://192.168.1.156:9197/dmr")
        );
        assert_eq!(renderer_location(answer), None);
        let xml = "<root><device><friendlyName>Telia TV &amp; more</friendlyName></device></root>";
        assert_eq!(friendly_name(xml).as_deref(), Some("Telia TV & more"));
        assert_eq!(friendly_name("<root/>"), None);
    }

    /// Lists what a search finds (plays nothing).
    #[test]
    #[ignore = "needs devices on the network"]
    fn live_discover() {
        for device in discover(Duration::from_secs(3)) {
            eprintln!("{device:?}");
        }
    }

    /// The real device: finds it, casts a few seconds of silence served by a test server, and
    /// stops. Set CAST_DEVICE to its address to skip discovery.
    #[test]
    #[ignore = "needs a Cast device on the network; plays (silence) on it"]
    fn live_cast() {
        let devices = discover(Duration::from_secs(3));
        eprintln!("found {devices:?}");
        let device = match std::env::var("CAST_DEVICE") {
            Ok(ip) => Device {
                name: ip.clone(),
                address: ip.parse().unwrap(),
                kind: Kind::Cast,
            },
            Err(_) => devices
                .into_iter()
                .find(|d| d.kind == Kind::Cast)
                .expect("no Cast device found"),
        };
        let server = crate::cast_server::CastServer::silence_for_tests();
        let session = CastSession::start(device, server.port(), "ampli test".into());
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end && session.state() != CastState::Playing {
            thread::sleep(Duration::from_millis(200));
        }
        eprintln!(
            "state {:?}, requests {:?}",
            session.state(),
            server.requests()
        );
        assert_eq!(session.state(), CastState::Playing);
        drop(session);
    }
}
