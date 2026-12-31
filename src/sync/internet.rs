//! Lets the Wordpad++ page reach this computer over the internet, when the
//! user has set a STUN server. That only tells each its own address on the
//! internet: it never learns of the other, and nothing goes through it.
//!
//! A page can only speak WebRTC to a place like that, so this does the little
//! of it that is needed: it answers the page's checks (ICE lite), and takes
//! what comes through DTLS and SCTP on to Syncthing, as browsers.rs does with
//! a WebSocket. Who may come in is settled there, and what Syncthing says is
//! encrypted by itself.
//!
//! Most routers let something in only from where this computer has sent
//! something to. Then the page shows a reply, and once that is typed here,
//! this sends to the page's address until it comes in.
use super::{browsers, code::{base64url, unbase64url}, forget, keep, read};
use bytes::Bytes;
use dimpl::{Config, Dtls, DtlsCertificate, Output};
use hmac::{Hmac, KeyInit, Mac};
use p256::{ecdsa::SigningKey, pkcs8::EncodePrivateKey};
use super::ticket;
use sctp_proto::{Association, AssociationHandle, DatagramEvent, Endpoint, EndpointConfig, Event, Payload, PayloadProtocolIdentifier::Binary, ServerConfig, StreamEvent, TransportConfig};
use serde_json::json;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket},
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc::{channel, sync_channel, Receiver, SyncSender, TryRecvError, TrySendError}, Arc},
    thread,
    time::{Duration, Instant},
};

/// Where pages come in: the same number as for those on the network.
const PORT: u16 = browsers::PORT;
/// What the port was found to be reached at, for every Wordpad++ window.
const FOUND: &str = "sync-internet.json";
/// The key that pages know this computer by.
const KEY: &str = "sync-internet-key.json";
/// A reply that was typed in any window, for the one that has the port.
const REPLY: &str = "sync-reply.json";
const REPLY_PREFIX: &str = "WP5-";
const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const MOST: usize = 32;
/// What goes out in one piece, with the first byte that says what it is.
const PIECE: usize = 16 << 10;
const DATA: u8 = 0;
const WELCOME: u8 = 1;
const OVER: u8 = 2;
// A one-shot authenticated identity lookup, before a normal Syncthing knock.
const LOOKUP: u8 = 3;

// ----- The server's name

/// A STUN server as it was typed, with its port, or why it can't be one.
pub fn server(text: &str) -> Result<String, String> {
    let text = text.trim().to_ascii_lowercase();
    let text = text.strip_prefix("stun:").unwrap_or(&text).trim_start_matches('/');
    if text.is_empty() {
        return Ok(String::new());
    }
    let (host, port) = text.rsplit_once(':').unwrap_or((text, "3478"));
    let fine = !host.is_empty() && host.len() < 254 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)) && port.parse::<u16>().is_ok_and(|p| p > 0);
    if fine { Ok(format!("{host}:{}", port.trim_start_matches('0'))) } else { Err("That isn't a STUN server. It looks like stun.example.com:3478.".into()) }
}

// ----- What a page needs to find this computer

/// The rest of a code: where, this computer's key, and the STUN server, so
/// that nobody has to type it on the other device.
fn place(server: &str, at: SocketAddrV4, print: &[u8; 32]) -> String {
    base64url(&[&[2], &at.ip().octets()[..], &at.port().to_be_bytes(), print, server.as_bytes()].concat())
}
// A local WebRTC alternative for HTTPS pages that cannot use plain ws.
// No DNS lookup or STUN traffic is needed for this route.
const LAN: &str = "sync-lan.json";
fn selected() -> Option<String> {
    super::stun_chosen().or_else(|| super::browsers::open_to_all().then(String::new))
}
pub fn local(near: &str) -> Option<String> {
    let ip = near.split(',').filter_map(|a| a.parse::<Ipv4Addr>().ok()).find(|a| a.is_private())?;
    let key = unbase64url(read(LAN)?["print"].as_str()?)?;
    if key.len() != 32 {return None;}
    Some(base64url(&[&[3], &ip.octets()[..], &PORT.to_be_bytes(), &key].concat()))
}
/// That, as far as it is known now.
pub fn known() -> Option<String> {
    let server = super::stun_chosen()?;
    read(FOUND).filter(|v| v["server"] == server.as_str()).and_then(|v| v["place"].as_str().map(str::to_owned))
}
/// Why it isn't known, if something is wrong.
pub fn trouble() -> Option<String> {
    let server = super::stun_chosen()?;
    read(FOUND).filter(|v| v["server"] == server.as_str()).and_then(|v| v["why"].as_str().map(str::to_owned))
}
/// The password for the checks. It isn't a secret: everyone with this
/// computer's code has it, and it opens nothing but the way to the question
/// who they are.
fn password(print: &[u8; 32]) -> String {
    base64url(&Sha256::digest([&b"Wordpad++ checks 1\0"[..], print].concat())[..18]).replace(['-', '_'], "x")
}

// ----- Replies

/// Whether this is a page's reply and not a code.
pub fn is_reply(text: &str) -> bool {
    text.trim().get(..REPLY_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(REPLY_PREFIX))
}
struct Reply {
    name: String,
    password: String,
    at: Vec<SocketAddr>,
}
/// The name and the password of the page's checks, and where it is.
fn read_reply(text: &str) -> Option<Reply> {
    let text: String = text.split_whitespace().collect();
    let data = unbase64url(text.get(REPLY_PREFIX.len()..)?)?;
    let (data, sum) = data.split_at_checked(data.len().checked_sub(4)?)?;
    if Sha256::digest(data)[..4] != *sum {
        return None;
    }
    let mut parts = data.splitn(3, |&b| b == 0);
    let word = |p: Option<&[u8]>| String::from_utf8(p?.to_vec()).ok().filter(|w| (4..=256).contains(&w.len()));
    let (name, password) = (word(parts.next())?, word(parts.next())?);
    let at: Vec<SocketAddr> = parts.next()?.chunks_exact(6).take(6).map(|c| (Ipv4Addr::new(c[0], c[1], c[2], c[3]), u16::from_be_bytes([c[4], c[5]])).into()).filter(|a: &SocketAddr| a.port() > 0 && !a.ip().is_loopback() && !a.ip().is_multicast() && !a.ip().is_unspecified()).collect();
    (!at.is_empty()).then_some(Reply { name, password, at })
}
/// Takes a page's reply, for whichever Wordpad++ has the port.
pub fn reply(text: &str) -> Result<(), String> {
    if super::stun_chosen().is_none() {
        return Err("This reply is for connecting over the internet, but there is no STUN server here now. Make a new code for the internet.".into());
    }
    read_reply(text).ok_or("That isn't a complete reply. Copy it again, all of it.")?;
    keep(REPLY, &json!({ "reply": text.trim(), "at": super::now() }))
}

// ----- The port

/// Waits for pages, once in this program, while LAN or STUN is enabled. Another Wordpad++ that is open can have the port: then this takes
/// over when that closes.
pub fn serve() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    if ONCE.swap(true, Relaxed) {
        return;
    }
    let made = thread::Builder::new().name("internet".into()).spawn(|| loop {
        if let Some(server) = selected() {
            if let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
                if let Err(why) = key().and_then(|key| Port::new(socket, server.clone(), &key).run()) {
                    let _ = keep(FOUND, &json!({ "server": server, "why": why }));
                } else {
                    let _ = forget(FOUND);
                }
            }
        }
        thread::sleep(Duration::from_secs(2));
    });
    if made.is_err() {
        ONCE.store(false, Relaxed);
    }
}
fn key() -> Result<SigningKey, String> {
    let kept_key = || SigningKey::from_slice(&unbase64url(read(KEY)?["key"].as_str()?)?).ok();
    if let Some(key) = kept_key() {
        return Ok(key);
    }
    loop {
        let mut data = [0; 32];
        getrandom::fill(&mut data).map_err(|e| e.to_string())?;
        // Nearly every number is one.
        if let Ok(key) = SigningKey::from_slice(&data) {
            keep(KEY, &json!({ "key": base64url(&data) })).map_err(|e| format!("The key for connecting over the internet can't be saved ({e})."))?;
            return Ok(key);
        }
    }
}
/// A certificate for that key. It is the same each time, so its fingerprint
/// in a code stays right.
fn certificate(key: &SigningKey) -> Option<DtlsCertificate> {
    Some(DtlsCertificate {
        certificate: ticket::certificate_der(key),
        private_key: key.to_pkcs8_der().ok()?.as_bytes().to_vec(),
    })
}

// The temporary listener accepts only one identity lookup, never a data
// stream. Its certificate is replaced on refresh and removed on cancellation.
struct Ticket {
    tag:[u8;32],
    certificate:DtlsCertificate,
    password:String,
}
struct Port {
    ticket: Option<Ticket>,
    socket: UdpSocket,
    server: String,
    certificate: Option<DtlsCertificate>,
    print: [u8; 32],
    password: String,
    dtls: Arc<Config>,
    sctp: Arc<EndpointConfig>,
    taking: Arc<ServerConfig>,
    pages: HashMap<String, Page>,
    /// Pages whose reply was typed: this sends to them for a while.
    called: Vec<(Reply, Instant, Instant)>,
    found: Option<SocketAddrV4>,
}
impl Port {
    fn new(socket: UdpSocket, server: String, key: &SigningKey) -> Self {
        let certificate = certificate(key);
        let print: [u8; 32] = Sha256::digest(certificate.as_ref().map_or(&[][..], |c| &c.certificate)).into();
        let mut sctp = EndpointConfig::default();
        sctp.max_payload_size(1100);
        let mut taking = ServerConfig::default();
        taking.transport = Arc::new(TransportConfig::default().with_max_init_retransmits(None).with_max_data_retransmits(None).with_max_receive_buffer_size(1 << 20).with_max_receive_message_size(256 << 10));
        Self {
            socket, server, certificate, print, ticket:None,
            password: password(&print),
            // The checks have shown already that the page is where it says.
            dtls: Arc::new(Config::builder().use_server_cookie(false).mtu(1200).build().unwrap_or_default()),
            sctp: Arc::new(sctp), taking: Arc::new(taking),
            pages: HashMap::new(), called: vec![], found: None,
        }
    }
    fn refresh_ticket(&mut self) {
        if self.server.is_empty() { self.ticket=None; return; }
        let active=super::kept_code().ok().flatten().filter(|i|
            i.reach==Some(super::Reach::Internet) && i.by.is_none() && !i.code.expired(super::now()));
        if let Some(i)=active {
            let tag:[u8;32]=Sha256::digest(i.code.secret).into();
            if self.ticket.as_ref().is_some_and(|old| old.tag==tag) {return;}
            self.ticket=ticket::temporary_key(&i.code.secret).and_then(|key|certificate(&key)).map(|certificate|{
                let print:[u8;32]=Sha256::digest(&certificate.certificate).into();
                Ticket {tag,certificate,password:password(&print)}
            });
        } else {
            if self.ticket.is_none() {return;}
            self.ticket=None;
        }
        self.pages.retain(|_,p|p.permanent.is_none());
    }
    /// Until the server is no longer the one that is set.
    fn run(mut self) -> Result<(), String> {
        self.certificate.as_ref().ok_or("A key for connecting over the internet can't be made.")?;
        let (tell, places) = channel::<Option<SocketAddr>>();
        let look_up = |server: String, tell: std::sync::mpsc::Sender<Option<SocketAddr>>| {
            thread::spawn(move || {
                let _ = tell.send(server.to_socket_addrs().ok().and_then(|mut a| a.find(SocketAddr::is_ipv4)));
            });
        };
        self.refresh_ticket();
        let _ = keep(LAN, &json!({"print": base64url(&self.print)}));
        if !self.server.is_empty() { look_up(self.server.clone(), tell.clone()); }
        let (mut at, mut asked, mut unanswered, mut id) = (None, None::<Instant>, 0, [0; 12]);
        let (mut looked, mut data) = (Instant::now(), vec![0; 2048]);
        loop {
            let now = Instant::now();
            if now - looked > Duration::from_millis(700) {
                looked = now;
                if selected().as_deref() != Some(&self.server) {
                    for page in self.pages.values_mut() {
                        let _ = page.dtls.close();
                        page.read(&self.socket);
                    }
                    return Ok(());
                }
                self.refresh_ticket();
                if !self.server.is_empty() { self.take_reply(now); }
            }
            if let Ok(found) = places.try_recv() {
                match found {
                    Some(place) => (at, asked) = (Some(place), None),
                    None => self.publish(Err("isn't found"))?,
                }
            }
            // Asked again and again, which also keeps the port open on a router.
            let pause = if unanswered == 0 { 20 } else if unanswered <= 4 { 1 } else { 15 };
            if !self.server.is_empty() && asked.is_none_or(|t| now - t > Duration::from_secs(pause)) {
                asked = Some(now);
                if unanswered == 4 {
                    self.publish(Err(if at.is_some() { "doesn't answer" } else { "isn't found" }))?;
                }
                if unanswered >= 4 {
                    look_up(self.server.clone(), tell.clone());
                }
                if let Some(at) = at {
                    let _ = getrandom::fill(&mut id);
                    let _ = self.socket.send_to(&message(1, &id, &[], None), at);
                }
                unanswered += 1;
            }
            self.call(now);
            for page in self.pages.values_mut() {
                page.go_on(now, &self.socket);
            }
            self.pages.retain(|_, p| !p.over(now));
            // Soon if something can come from Syncthing any moment.
            let wait = if self.pages.values().any(|p| p.busy(now)) { 2 } else if self.pages.is_empty() && self.called.is_empty() { 300 } else { 30 };
            let _ = self.socket.set_read_timeout(Some(Duration::from_millis(wait)));
            // Windows says here that something sent before didn't arrive.
            while let Ok((n, from)) = self.socket.recv_from(&mut data) {
                if self.server.is_empty() && !matches!(from.ip(), std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_loopback()) { continue; }
                let packet = &data[..n];
                match packet.first() {
                    Some(0 | 1) if n >= 20 && packet[4..8] == COOKIE => {
                        if packet[..2] == [1, 1] && packet[8..20] == id && Some(from) == at {
                            unanswered = 0;
                            if let Some(place) = mapped(packet) {
                                self.publish(Ok(place))?;
                            }
                        } else if packet[..2] == [0, 1] {
                            self.check(packet, from);
                        }
                    }
                    Some(20..=63) => {
                        if let Some(page) = self.pages.values_mut().find(|p| p.at.contains(&from)) {
                            page.take(packet, &self.socket);
                        }
                    }
                    _ => {}
                }
                // The rest that is there already, before anything else.
                let _ = self.socket.set_read_timeout(Some(Duration::from_millis(1)));
                if now.elapsed() > Duration::from_millis(20) {
                    break;
                }
            }
        }
    }
    fn publish(&mut self, place_: Result<SocketAddrV4, &str>) -> Result<(), String> {
        match place_ {
            Ok(at) if self.found == Some(at) => return Ok(()),
            Ok(at) => {
                self.found = Some(at);
                keep(FOUND, &json!({ "server": self.server, "place": place(&self.server, at, &self.print) }))
            }
            Err(why) => {
                self.found = None;
                keep(FOUND, &json!({ "server": self.server, "why": format!("The STUN server {} {why}, so nothing connects over the internet now.", self.server) }))
            }
        }
    }
    fn take_reply(&mut self, now: Instant) {
        let Some(kept_one) = read(REPLY) else { return };
        let _ = forget(REPLY);
        // One that lay there while nobody had the port is of no use.
        if super::now().abs_diff(kept_one["at"].as_u64().unwrap_or(0)) < 600 {
            if let Some(reply) = kept_one["reply"].as_str().and_then(read_reply) {
                self.called.retain(|c| c.0.name != reply.name);
                self.called.truncate(3);
                self.called.push((reply, now + Duration::from_secs(600), now));
            }
        }
    }
    /// Sends to the pages whose reply was typed, so that a router lets them in.
    fn call(&mut self, now: Instant) {
        let pages = &self.pages;
        self.called.retain(|c| now < c.1);
        for (reply, _, next) in &mut self.called {
            let mine = local_name(&reply.password);
            if now < *next {
                continue;
            }
            // Slower once it is in: it can lose its connection.
            *next = now + Duration::from_millis(if pages.contains_key(&format!("{mine}:{}", reply.name)) { 5000 } else { 500 });
            let mut id = [0; 12];
            let _ = getrandom::fill(&mut id);
            let user = format!("{}:{mine}", reply.name);
            let ask = message(1, &id, &[(6, user.as_bytes()), (0x24, &0x6e00_01ff_u32.to_be_bytes()), (0x8029, &[7; 8])], Some(&reply.password));
            for at in &reply.at {
                let _ = self.socket.send_to(&ask, at);
            }
        }
    }
    /// Answers a page's check, and knows the page from then on.
    fn check(&mut self, packet: &[u8], from: SocketAddr) {
        let SocketAddr::V4(place) = from else { return };
        let Some(user) = part(packet, 6).and_then(|u| std::str::from_utf8(u).ok()) else { return };
        let bootstrap = user.starts_with('e');
        let (pass,cert) = if bootstrap {
            let Some(ticket)=self.ticket.as_ref() else {return};
            (&ticket.password,Some(&ticket.certificate))
        } else {
            if !user.starts_with('w') {return;}
            (&self.password,self.certificate.as_ref())
        };
        if user.len() > 512 || !signed(packet, pass) {
            return;
        }
        let user = user.to_owned();
        let id: [u8; 12] = packet[8..20].try_into().unwrap();
        let port = place.port() ^ u16::from_be_bytes([COOKIE[0], COOKIE[1]]);
        let mut seen = vec![0, 1];
        seen.extend(port.to_be_bytes());
        seen.extend(place.ip().octets().iter().zip(COOKIE).map(|(a, b)| a ^ b));
        let _ = self.socket.send_to(&message(0x101, &id, &[(0x20, &seen)], Some(pass)), from);
        if !self.pages.contains_key(&user) {
            // The ones that never got further make room.
            if self.pages.len() >= MOST {
                self.pages.retain(|_, p| !p.lines.is_empty());
            }
            let Some(certificate) = cert.filter(|_| self.pages.len() < MOST).cloned() else { return };
            self.pages.insert(user.clone(), Page {
                permanent:bootstrap.then_some(self.print),
                at: vec![], to: from, heard: Instant::now(), active: Instant::now(),
                dtls: Dtls::new_auto(self.dtls.clone(), certificate, Instant::now()),
                endpoint: Endpoint::new(self.sctp.clone(), Some(self.taking.clone())),
                link: None, lines: HashMap::new(), ended: false,
            });
        }
        let Some(page) = self.pages.get_mut(&user) else { return };
        page.heard = Instant::now();
        if !page.at.contains(&from) {
            page.at.push(from);
            if page.at.len() > 8 {
                page.at.remove(0);
            }
        }
        // The page says which way it takes.
        if part(packet, 0x25).is_some() {
            page.to = from;
        }
    }
}
/// The name for a page's checks. The page puts its own password in it, which
/// this has no other way to know.
fn local_name(password: &str) -> String {
    format!("w{password}")
}

// ----- One page

struct Page {
    /// Present only on the invitation channel, which cannot carry files.
    permanent:Option<[u8;32]>,
    /// Where it was heard from, and where to send to.
    at: Vec<SocketAddr>,
    to: SocketAddr,
    heard: Instant,
    active: Instant,
    dtls: Dtls,
    endpoint: Endpoint,
    link: Option<(AssociationHandle, Association)>,
    /// Its connections to Syncthing, each on a channel of its own.
    lines: HashMap<u16, Line>,
    ended: bool,
}
enum Line {
    /// Asking whether it may, and on to Syncthing.
    Metadata(Receiver<Option<String>>),
    Identified,
    Asked(Receiver<Option<TcpStream>>),
    Open(Open),
    Done,
}
struct Open {
    stream: TcpStream,
    from: Receiver<Vec<u8>>,
    to: SyncSender<Vec<u8>>,
    /// What Syncthing hasn't taken yet.
    held: Option<Vec<u8>>,
}
impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
/// Nobody is told where this sends to but the page, so any address does.
const NOWHERE: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 5000);

impl Page {
    fn over(&self, now: Instant) -> bool {
        self.ended || now - self.heard > Duration::from_secs(35)
    }
    fn busy(&self, now: Instant) -> bool {
        self.lines.values().any(|l| matches!(l, Line::Asked(_) | Line::Metadata(_))) || !self.lines.is_empty() && now - self.active < Duration::from_secs(3)
    }
    fn take(&mut self, packet: &[u8], socket: &UdpSocket) {
        self.heard = Instant::now();
        // It has to know the time before anything else.
        if self.dtls.handle_timeout(self.heard).is_err() || self.dtls.handle_packet(packet).is_err() {
            self.ended = true;
        }
        self.read(socket);
    }
    /// What the DTLS side has to say.
    fn read(&mut self, socket: &UdpSocket) {
        let mut data = vec![0; 4096];
        let now = Instant::now();
        loop {
            match self.dtls.poll_output(&mut data) {
                Output::Packet(p) => drop(socket.send_to(p, self.to)),
                Output::BufferTooSmall { needed } if needed <= 1 << 16 => data.resize(needed, 0),
                Output::ApplicationData(d) => {
                    let event = self.endpoint.handle(now, NOWHERE, None, None, Bytes::copy_from_slice(d));
                    match (event, &mut self.link) {
                        (Some((handle, DatagramEvent::NewAssociation(link))), None) => self.link = Some((handle, link)),
                        (Some((_, DatagramEvent::AssociationEvent(e))), Some((_, link))) => link.handle_event(e),
                        _ => {}
                    }
                }
                Output::CloseNotify | Output::BufferTooSmall { .. } => {
                    self.ended = true;
                    return;
                }
                Output::Timeout(_) => return,
                _ => {}
            }
        }
    }
    fn go_on(&mut self, now: Instant, socket: &UdpSocket) {
        if self.dtls.handle_timeout(now).is_err() {
            self.ended = true;
            return;
        }
        self.read(socket);
        self.channels(now);
        self.pass(now);
        self.write(now, socket);
        self.read(socket);
    }
    fn channels(&mut self, now: Instant) {
        let Some((handle, link)) = &mut self.link else { return };
        link.handle_timeout(now);
        while let Some(e) = link.poll_endpoint_event() {
            if let Some(e) = self.endpoint.handle_event(*handle, e) {
                link.handle_event(e);
            }
        }
        while let Some(e) = link.poll() {
            match e {
                Event::AssociationLost { .. } | Event::HandshakeFailed { .. } => self.ended = true,
                Event::Stream(StreamEvent::Finished { id }) => drop(self.lines.remove(&id)),
                _ => {}
            }
        }
        while link.accept_stream().is_some() {}
    }
    /// What came from the page goes to Syncthing, and the other way around.
    fn pass(&mut self, now: Instant) {
        let Some((_, link)) = &mut self.link else { return };
        for id in link.stream_ids() {
            let Ok(mut stream) = link.stream(id) else { continue };
            loop {
                if let Some(Line::Open(line)) = self.lines.get_mut(&id) {
                    // Nothing more is read until Syncthing has taken this. The
                    // page waits then.
                    if let Some(held) = line.held.take() {
                        match line.to.try_send(held) {
                            Err(TrySendError::Full(held)) => { line.held = Some(held); break }
                            Err(_) => { let _ = stream.write_with_ppi(&[OVER], Binary); self.lines.insert(id, Line::Done); }
                            Ok(()) => {}
                        }
                    }
                }
                let Ok(Some(chunks)) = stream.read() else { break };
                let mut data = vec![0; chunks.len()];
                if chunks.read(&mut data).is_err() || data.is_empty() {
                    break;
                }
                self.active = now;
                let room = self.lines.len() < 16;
                match self.lines.get_mut(&id) {
                    // The first thing on a channel says why it may.
                    None if room && id == 1 && data[0] == LOOKUP && data.len() <= 128 => {
                        let (tell, told) = channel();
                        let path = String::from_utf8_lossy(&data[1..]).into_owned();
                        let permanent=self.permanent;
                        thread::spawn(move || drop(tell.send(super::tiles::reply(&path, false, permanent))));
                        self.lines.insert(id, Line::Metadata(told));
                    }
                    None | Some(Line::Identified) if self.permanent.is_none() && room && data[0] == DATA => {
                        let (tell, told) = channel();
                        let path = String::from_utf8_lossy(&data[1..]).into_owned();
                        thread::spawn(move || drop(tell.send(browsers::way_in(&path, false).and_then(|(at, _)| TcpStream::connect_timeout(&at, Duration::from_secs(5)).ok()))));
                        self.lines.insert(id, Line::Asked(told));
                    }
                    Some(Line::Open(line)) if data[0] == DATA => line.held = Some(data),
                    _ => {}
                }
            }
            let over = match self.lines.get_mut(&id) {
                Some(Line::Metadata(told)) => match told.try_recv() {
                    Ok(Some(reply)) => {
                        let sent = stream.write_with_ppi(&[&[LOOKUP],reply.as_bytes()].concat(), Binary);
                        self.lines.insert(id, if self.permanent.is_some() {Line::Done} else {Line::Identified});
                        sent.is_err()
                    }
                    Err(TryRecvError::Empty) => false,
                    _ => true,
                },
                Some(Line::Asked(told)) => match told.try_recv() {
                    Ok(Some(engine)) => match open(engine) {
                        Ok(line) => {
                            self.active = now;
                            // With where this computer is now: the page keeps it.
                            let place = known().unwrap_or_default();
                            let _ = stream.write_with_ppi(&[&[WELCOME], place.as_bytes()].concat(), Binary);
                            self.lines.insert(id, Line::Open(line));
                            false
                        }
                        Err(_) => true,
                    },
                    Err(TryRecvError::Empty) => false,
                    _ => true,
                },
                Some(Line::Open(line)) => {
                    let mut over = false;
                    while stream.buffered_amount().is_ok_and(|n| n < 512 << 10) {
                        match line.from.try_recv() {
                            Ok(data) => {
                                self.active = now;
                                over = stream.write_with_ppi(&data, Binary).is_err();
                            }
                            Err(TryRecvError::Empty) => break,
                            Err(_) => over = true,
                        }
                        if over { break }
                    }
                    over
                }
                _ => false,
            };
            if over {
                let _ = stream.write_with_ppi(&[OVER], Binary);
                self.lines.insert(id, Line::Done);
            }
        }
    }
    fn write(&mut self, now: Instant, socket: &UdpSocket) {
        let mut out = vec![];
        while let Some(t) = self.endpoint.poll_transmit() {
            out.push(t);
        }
        if let Some((_, link)) = &mut self.link {
            while let Some(t) = link.poll_transmit(now) {
                out.push(t);
            }
        }
        for t in out {
            let Payload::RawEncode(list) = t.payload else { continue };
            for data in list {
                if self.dtls.send_application_data(&data).is_err() {
                    self.ended = true;
                    return;
                }
                // It keeps only a few.
                self.read(socket);
            }
        }
    }
}
/// The two ways of a connection to Syncthing, each with a thread that waits.
fn open(engine: TcpStream) -> std::io::Result<Open> {
    engine.set_nodelay(true)?;
    let (mut reads, mut writes) = (engine.try_clone()?, engine.try_clone()?);
    let (tell, from) = sync_channel(16);
    let (to, told) = sync_channel::<Vec<u8>>(64);
    thread::Builder::new().spawn(move || {
        let mut data = vec![DATA; PIECE];
        while let Ok(n @ 1..) = reads.read(&mut data[1..]) {
            if tell.send(data[..=n].to_vec()).is_err() {
                break;
            }
        }
    })?;
    thread::Builder::new().spawn(move || {
        while let Ok(data) = told.recv() {
            if writes.write_all(&data[1..]).is_err() {
                break;
            }
        }
        let _ = writes.shutdown(Shutdown::Both);
    })?;
    Ok(Open { stream: engine, from, to, held: None })
}

// ----- STUN messages

/// One with these parts, signed if there is a password.
fn message(kind: u16, id: &[u8; 12], parts: &[(u16, &[u8])], password: Option<&str>) -> Vec<u8> {
    let mut out = [&kind.to_be_bytes()[..], &[0, 0], &COOKIE, id].concat();
    fn add(out: &mut Vec<u8>, kind: u16, data: &[u8]) {
        out.extend(kind.to_be_bytes());
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    fn length(out: &mut [u8], more: usize) {
        let n = (out.len() - 20 + more) as u16;
        out[2..4].copy_from_slice(&n.to_be_bytes());
    }
    for (kind, data) in parts {
        add(&mut out, *kind, data);
    }
    if let Some(password) = password {
        length(&mut out, 24);
        let sum = sign(&out, password);
        add(&mut out, 8, &sum);
        length(&mut out, 8);
        let sum = crc32fast::hash(&out) ^ 0x5354_554e;
        add(&mut out, 0x8028, &sum.to_be_bytes());
    }
    length(&mut out, 0);
    out
}
fn sign(data: &[u8], password: &str) -> [u8; 20] {
    let mut mac = Hmac::<Sha1>::new_from_slice(password.as_bytes()).expect("any length does");
    mac.update(data);
    mac.finalize().into_bytes().into()
}
/// Where each part of a message begins, up to its signature: its kind, its
/// place and its data.
fn parts(packet: &[u8]) -> impl Iterator<Item = (u16, usize, &[u8])> {
    let end = packet.len().min(20 + u16::from_be_bytes([packet[2], packet[3]]) as usize);
    let mut at = 20;
    std::iter::from_fn(move || {
        let head = packet[..end].get(at..at + 4)?;
        let n = u16::from_be_bytes([head[2], head[3]]) as usize;
        let data = packet[..end].get(at + 4..at + 4 + n)?;
        let here = at;
        at += 4 + n.next_multiple_of(4);
        Some((u16::from_be_bytes([head[0], head[1]]), here, data))
    })
}
fn part(packet: &[u8], kind: u16) -> Option<&[u8]> {
    // What comes after the signature isn't signed.
    parts(packet).take_while(|p| p.0 != 8).find(|p| p.0 == kind).map(|p| p.2)
}
fn signed(packet: &[u8], password: &str) -> bool {
    let Some((_, at, sum)) = parts(packet).find(|p| p.0 == 8) else { return false };
    let mut data = packet[..at].to_vec();
    data[2..4].copy_from_slice(&((at - 20 + 24) as u16).to_be_bytes());
    let mut mac = Hmac::<Sha1>::new_from_slice(password.as_bytes()).expect("any length does");
    mac.update(&data);
    mac.verify_slice(sum).is_ok()
}
/// This computer's address, in a STUN server's answer.
fn mapped(packet: &[u8]) -> Option<SocketAddrV4> {
    let (hidden, data) = part(packet, 0x20).map(|d| (true, d)).or_else(|| part(packet, 1).map(|d| (false, d)))?;
    let [_, 1, p @ ..] = data else { return None };
    let p: [u8; 6] = p.try_into().ok()?;
    let x = if hidden { COOKIE } else { [0; 4] };
    Some(SocketAddrV4::new(Ipv4Addr::new(p[2] ^ x[0], p[3] ^ x[1], p[4] ^ x[2], p[5] ^ x[3]), u16::from_be_bytes([p[0] ^ x[0], p[1] ^ x[1]])))
}
