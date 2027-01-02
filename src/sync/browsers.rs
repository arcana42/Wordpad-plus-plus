//! Lets the Wordpad++ page in a browser reach the Syncthing on this computer.
//! A page can only open WebSockets, so this takes those and passes what comes
//! through on to Syncthing, byte for byte. The page has a Syncthing of its
//! own: the two encrypt what they say and check who the other is, so nothing
//! here can read it. Only a device that has Ditto gets through, or one with
//! the proof for a code that is being shown; any other learns nothing.
use super::{code, kept_code, network, pair, syncthing::Syncthing};
use sha1::{Digest, Sha1};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed}, Arc, LazyLock, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

pub const PORT: u16 = 22080;
/// Keeps other computers out while this Wordpad++ is open, whatever is saved:
/// they were switched off, but that couldn't be saved.
static HELD_BACK: AtomicBool = AtomicBool::new(false);
/// Goes up when the choice may have changed, to look at once.
static CHANGED: AtomicUsize = AtomicUsize::new(0);
static SERVING: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);
const MOST: usize = 64;
/// The connections of other computers, to end them when those are kept out.
static FAR: Mutex<Vec<(usize, TcpStream)>> = Mutex::new(Vec::new());

pub fn hold_back(yes: bool) {
    HELD_BACK.store(yes, Relaxed);
    CHANGED.fetch_add(1, Relaxed);
}
/// Whether other computers can connect too, not only this one. What is saved
/// counts, since any Wordpad++ window can change it, and only one of them has
/// the port.
pub(super) fn open_to_all() -> bool {
    super::network_chosen() && !HELD_BACK.load(Relaxed)
}
/// Whether a Wordpad++ on this computer takes connections from the network
/// right now, found out by making one. None without a network.
pub fn reached() -> Option<bool> {
    let all = network::addresses();
    (!all.is_empty()).then(|| all.iter().any(|at| TcpStream::connect_timeout(&(*at, PORT).into(), Duration::from_millis(400)).is_ok()))
}
fn far() -> MutexGuard<'static, Vec<(usize, TcpStream)>> {
    FAR.lock().unwrap_or_else(|e| e.into_inner())
}
/// What is wrong with the way in at an address.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fault {
    /// Nothing answers.
    Silent,
    /// Something else has the port.
    Other,
    /// It is Wordpad++, but it doesn't let the code in to Syncthing.
    Shut,
}
/// Goes in at an address of this computer, as a page with this code would, all
/// the way to Syncthing.
pub fn check(at: IpAddr, secret: &[u8]) -> Result<(), Fault> {
    let go = || -> std::io::Result<Vec<u8>> {
        let mut way = TcpStream::connect_timeout(&(at, PORT).into(), Duration::from_millis(800))?;
        way.set_read_timeout(Some(Duration::from_secs(6)))?;
        let mut word = [0; 12];
        getrandom::fill(&mut word).map_err(|e| std::io::Error::other(e.to_string()))?;
        let nonce: String = word.iter().map(|b| format!("{b:02x}")).collect();
        let stamp = super::now();
        let proof = code::proof(secret, knock(&stamp.to_string(), &nonce).as_bytes());
        way.write_all(format!("GET /{stamp}/{nonce}/{proof} HTTP/1.1\r\nHost: wordpad\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: V29yZHBhZCsrIGNoZWNrIQ==\r\n\r\n").as_bytes())?;
        let mut said = vec![0; 12];
        let _ = way.read_exact(&mut said);
        let _ = way.shutdown(Shutdown::Both);
        Ok(said)
    };
    match go() {
        Err(_) => Err(Fault::Silent),
        Ok(said) if said == b"HTTP/1.1 101" => Ok(()),
        Ok(said) if said == b"HTTP/1.1 403" => Err(Fault::Shut),
        Ok(_) => Err(Fault::Other),
    }
}
fn knock(stamp: &str, nonce: &str) -> String {
    format!("Wordpad++ Ditto knock 1\0{stamp}.{nonce}")
}

/// Waits for pages, once in this program. Another Wordpad++ that is open can
/// have the port: then this takes over when that closes.
pub fn serve() {
    if SERVING.swap(true, Relaxed) {
        return;
    }
    let made = thread::Builder::new().name("browsers".into()).spawn(|| loop {
        let network = open_to_all();
        let at = if network { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
        if let Ok(listener) = TcpListener::bind((at, PORT)) {
            if listener.set_nonblocking(true).is_ok() {
                let (mut looked, mut change) = (Instant::now(), CHANGED.load(Relaxed));
                // Each IPv6 address has a listener of its own, as these come
                // and go. The one above has all IPv4 ones.
                let (mut more, mut listed) = (Vec::<(Ipv6Addr, TcpListener)>::new(), None::<Instant>);
                loop {
                    if network && listed.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                        listed = Some(Instant::now());
                        let all: Vec<Ipv6Addr> = network::addresses().iter().filter_map(|a| if let IpAddr::V6(a) = a { Some(*a) } else { None }).collect();
                        more.retain(|m| all.contains(&m.0));
                        for at in all {
                            if more.iter().all(|m| m.0 != at) {
                                more.extend(TcpListener::bind((at, PORT)).ok().filter(|l| l.set_nonblocking(true).is_ok()).map(|l| (at, l)));
                            }
                        }
                    }
                    let now = CHANGED.load(Relaxed);
                    if now != change || looked.elapsed() > Duration::from_millis(700) {
                        (looked, change) = (Instant::now(), now);
                        if open_to_all() != network {
                            break;
                        }
                        look_after();
                    }
                    match listener.accept().or_else(|e| more.iter().find_map(|m| m.1.accept().ok()).ok_or(e)) {
                        Ok((stream, _)) if CALLS.load(Relaxed) < MOST => {
                            CALLS.fetch_add(1, Relaxed);
                            let made = thread::Builder::new().spawn(move || {
                                let _ = answer(stream);
                                CALLS.fetch_sub(1, Relaxed);
                            });
                            if made.is_err() {
                                CALLS.fetch_sub(1, Relaxed);
                            }
                        }
                        Ok(_) => {}
                        Err(_) => thread::sleep(Duration::from_millis(150)),
                    }
                }
                drop((listener, more));
                if network {
                    far().drain(..).for_each(|(_, s)| drop(s.shutdown(Shutdown::Both)));
                }
                continue;
            }
        }
        thread::sleep(Duration::from_secs(3));
    });
    if made.is_err() {
        SERVING.store(false, Relaxed);
    }
}

fn answer(stream: TcpStream) -> std::io::Result<()> {
    match stream.peer_addr()?.ip() {
        at if at.is_loopback() => return talk(stream),
        at if !network::neighbor(at) => return Ok(()),
        _ => {}
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Relaxed);
    far().push((id, stream.try_clone()?));
    // Asked after that: it can have been switched off since it was accepted.
    let done = if open_to_all() { talk(stream) } else { Ok(()) };
    far().retain(|f| f.0 != id);
    done
}
fn talk(stream: TcpStream) -> std::io::Result<()> {
    // An accepted one can inherit that nothing waits.
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut from = BufReader::new(stream.try_clone()?);
    let mut to = stream;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if from.by_ref().take(4096).read_until(b'\n', &mut head)? == 0 || head.len() > 16 << 10 {
            return Ok(());
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    const NO: &[u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let Some((path, key)) = asked(&head) else { return to.write_all(NO) };
    let accept = base64(&Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
    let yes = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if let Some(path) = path.strip_prefix("/tiles/") {
        let Some(reply) = super::tiles::answer(path, to.peer_addr()?.ip().is_loopback()) else { return to.write_all(NO) };
        to.write_all(yes.as_bytes())?;
        let to = Mutex::new(to);
        send(&to, 2, reply.as_bytes())?;
        return send(&to, 8, &[]);
    }
    if let Some(path) = path.strip_prefix("/pair") {
        let Some(who) = introduction(path) else { return to.write_all(NO) };
        to.write_all(yes.as_bytes())?;
        let to = Mutex::new(to);
        send(&to, 2, who.as_bytes())?;
        return send(&to, 8, &[]);
    }
    if let Some(path) = path.strip_prefix("/where") {
        let Some(places) = places(path) else { return to.write_all(NO) };
        to.write_all(yes.as_bytes())?;
        let to = Mutex::new(to);
        send(&to, 2, places.as_bytes())?;
        return send(&to, 8, &[]);
    }
    let Some((way, page)) = way_in(&path, to.peer_addr()?.ip().is_loopback()) else { return to.write_all(NO) };
    let engine = TcpStream::connect_timeout(&way, Duration::from_secs(5))?;
    engine.set_nodelay(true)?;
    to.write_all(yes.as_bytes())?;
    to.set_read_timeout(None)?;
    join(from, to, engine, page)
}

/// The path and the key of a proper WebSocket request.
fn asked(head: &str) -> Option<(String, String)> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let path = (first.next()? == "GET").then(|| first.next())??.to_owned();
    let field = |name: &str| head.split("\r\n").skip(1).filter_map(|l| l.split_once(':')).find(|l| l.0.eq_ignore_ascii_case(name)).map(|l| l.1.trim());
    if !field("Upgrade")?.eq_ignore_ascii_case("websocket") || field("Sec-WebSocket-Version")? != "13" {
        return None;
    }
    let key = field("Sec-WebSocket-Key").filter(|k| k.len() == 24)?;
    Some((path, key.into()))
}

/// Where Syncthing takes connections, for a page that may have one. Its path
/// is a time, a random word and one or two proofs made with them: of the ID
/// of a device that has Ditto, or of the secret of a code that is shown. So
/// neither of these crosses the network, and a proof soon stops working. With
/// it comes the one that was right, which tells the page from others.
pub fn way_in(path: &str, local: bool) -> Option<(SocketAddr, Vec<u8>)> {
    let mut found = None;
    let key = proved(path, || {
        found = Syncthing::find().ok();
        let mut keys = found.as_ref().map(pair::sharing).unwrap_or_default();
        keys.extend(kept_code().ok().flatten().filter(|i| local || i.reach != Some(super::Reach::Here)).map(|i| i.code.secret.to_vec()));
        keys
    })?;
    Some((found?.listens()?, key))
}
/// Where this computer is now, for a page that is one of its devices: it
/// keeps that for when the address it has no longer works. And whether the
/// page's connection still is there on this side: one that was made at another
/// address of the page's own is dead, though the page may not know.
fn places(path: &str) -> Option<String> {
    let key = proved(path, || Syncthing::find().ok().as_ref().map(pair::sharing).unwrap_or_default())?;
    let all = if open_to_all() { network::places(true) } else { vec![] };
    let mut linked = false;
    for link in links().iter_mut() {
        // One that came with a code can be of any page.
        if link.page == key || link.page.len() != key.len() {
            linked = true;
            link.ask(4_000);
        }
    }
    let nonce = path.split('/').nth(2)?;
    let proof = code::proof(&key, format!("Wordpad++ Ditto places 1\0{nonce}\0{}\0{linked}", all.join(",")).as_bytes());
    Some(serde_json::json!({ "a": all, "l": linked, "m": proof }).to_string())
}
/// Who this computer is, for the page whose code was typed here. The page
/// asks for that while it shows its code.
fn introduction(path: &str) -> Option<String> {
    let page = super::page_code()?;
    if page.expired(super::now()) {
        return None;
    }
    proved(path, || vec![page.secret.to_vec()])?;
    let me = code::show_id(&pair::my_id(&Syncthing::find().ok()?).ok()?);
    let proof = code::proof(&page.secret, format!("Wordpad++ Ditto page 1\0{}\0{me}", code::show_id(&page.id)).as_bytes());
    Some(serde_json::json!({ "i": me, "m": proof }).to_string())
}
/// The key that a proof in the path was made with. The keys are only looked
/// up for a path that can be right.
fn proved(path: &str, keys: impl FnOnce() -> Vec<Vec<u8>>) -> Option<Vec<u8>> {
    let mut parts = path.trim_start_matches('/').split('/');
    let (stamp, nonce) = (parts.next()?, parts.next()?);
    let proofs: Vec<&str> = parts.take(2).collect();
    let time: u64 = stamp.parse().ok()?;
    if time.abs_diff(super::now()) > 3600 || !(16..=64).contains(&nonce.len()) || proofs.is_empty() {
        return None;
    }
    let said = knock(stamp, nonce);
    let key = keys().into_iter().find(|key| proofs.iter().any(|p| code::made_with(key, said.as_bytes(), p)))?;
    fresh(&said, Instant::now()).then_some(key)
}
/// Whether a proven knock is new. Someone on the network can read one and
/// send it again, so it works only for a moment after its first use: a page
/// tries all addresses of this computer with the same one.
fn fresh(said: &str, now: Instant) -> bool {
    const AGAIN: Duration = Duration::from_secs(30);
    static USED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    // By then its time is over, on either side of the clock here.
    used.retain(|u| now.saturating_duration_since(u.1) < Duration::from_secs(2 * 3600 + 60));
    match used.iter().find(|u| u.0 == said) {
        Some(u) => now.saturating_duration_since(u.1) < AGAIN,
        None => {
            used.push((said.to_owned(), now));
            true
        }
    }
}

// ----- Pages that are gone

/// A page that lost its network can't say so, and Syncthing would wait five
/// minutes for it and take no other connection of it meanwhile. So each is
/// asked now and then: a browser answers that by itself.
struct Link {
    page: Vec<u8>,
    to: Arc<Mutex<TcpStream>>,
    end: TcpStream,
    /// When something last came from it.
    heard: Arc<AtomicU64>,
    /// When it was asked, and how long it has.
    asked: Option<(u64, u64)>,
}
static LINKS: Mutex<Vec<Link>> = Mutex::new(Vec::new());
fn links() -> MutexGuard<'static, Vec<Link>> {
    LINKS.lock().unwrap_or_else(|e| e.into_inner())
}
/// In milliseconds.
fn clock() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}
impl Link {
    fn ask(&mut self, wait: u64) {
        let now = clock();
        if self.asked.is_none_or(|(at, had)| at + had > now + wait) {
            self.asked = Some((now, wait));
        }
        // If something is being sent, that is a question too.
        if let Ok(to) = self.to.try_lock() {
            let _ = (&*to).write_all(&[0x89, 0]);
        }
    }
}
fn look_after() {
    let now = clock();
    for link in links().iter_mut() {
        let heard = link.heard.load(Relaxed);
        match link.asked {
            Some((at, _)) if heard >= at => link.asked = None,
            Some((at, wait)) if now > at + wait => drop(link.end.shutdown(Shutdown::Both)),
            Some(_) => {}
            None if now > heard + 15_000 => link.ask(20_000),
            None => {}
        }
    }
}

/// Passes on what comes, both ways, until one side ends.
fn join(mut page: BufReader<TcpStream>, to: TcpStream, engine: TcpStream, who: Vec<u8>) -> std::io::Result<()> {
    let end = to.try_clone()?;
    let to = Arc::new(Mutex::new(to));
    let heard = Arc::new(AtomicU64::new(clock()));
    {
        // It has lost the one before, or tries several addresses at once.
        let mut all = links();
        all.iter_mut().filter(|l| l.page == who).for_each(|l| l.ask(4_000));
        all.push(Link { page: who, to: to.clone(), end, heard: heard.clone(), asked: None });
    }
    let done = pass_on(&mut page, &to, engine, &heard);
    links().retain(|l| !Arc::ptr_eq(&l.to, &to));
    done
}
fn pass_on(page: &mut BufReader<TcpStream>, to: &Arc<Mutex<TcpStream>>, engine: TcpStream, heard: &AtomicU64) -> std::io::Result<()> {
    let (out, mut reads) = (to.clone(), engine.try_clone()?);
    let mut writes = engine;
    let back = thread::Builder::new().spawn(move || {
        let mut data = vec![0; 32 << 10];
        while let Ok(n @ 1..) = reads.read(&mut data) {
            if send(&out, 2, &data[..n]).is_err() {
                break;
            }
        }
        let _ = send(&out, 8, &[]);
        let _ = reads.shutdown(Shutdown::Both);
        let _ = out.lock().unwrap_or_else(|e| e.into_inner()).shutdown(Shutdown::Both);
    })?;
    let done = take(page, to, &mut writes, heard);
    let _ = writes.shutdown(Shutdown::Both);
    let _ = to.lock().unwrap_or_else(|e| e.into_inner()).shutdown(Shutdown::Both);
    let _ = back.join();
    done
}
fn send(to: &Mutex<TcpStream>, kind: u8, data: &[u8]) -> std::io::Result<()> {
    let mut frame = vec![0x80 | kind];
    match data.len() {
        n @ 0..=125 => frame.push(n as u8),
        n @ 126..=0xffff => {
            frame.push(126);
            frame.extend((n as u16).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend((n as u64).to_be_bytes());
        }
    }
    frame.extend(data);
    to.lock().unwrap_or_else(|e| e.into_inner()).write_all(&frame)
}
/// Reads the page's frames: what is in them goes on to Syncthing.
fn take(page: &mut impl Read, back: &Mutex<TcpStream>, on: &mut impl Write, heard: &AtomicU64) -> std::io::Result<()> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    loop {
        let mut head = [0; 2];
        page.read_exact(&mut head)?;
        heard.store(clock(), Relaxed);
        let kind = head[0] & 15;
        let mut left = (head[1] & 127) as u64;
        // A page always masks what it sends.
        if head[0] & 0x70 != 0 || head[1] & 0x80 == 0 || kind >= 8 && left > 125 {
            return Err(bad());
        }
        if left == 126 {
            let mut n = [0; 2];
            page.read_exact(&mut n)?;
            left = u16::from_be_bytes(n) as u64;
        } else if left == 127 {
            let mut n = [0; 8];
            page.read_exact(&mut n)?;
            left = u64::from_be_bytes(n);
        }
        let mut mask = [0; 4];
        page.read_exact(&mut mask)?;
        let mut data = vec![0; left.min(32 << 10) as usize];
        let mut whole = vec![];
        while left > 0 {
            let part = &mut data[..left.min(32 << 10) as usize];
            page.read_exact(part)?;
            heard.store(clock(), Relaxed);
            part.iter_mut().zip(mask.iter().cycle()).for_each(|(b, m)| *b ^= m);
            if part.len() % 4 != 0 && left > part.len() as u64 {
                return Err(bad());
            }
            left -= part.len() as u64;
            match kind {
                0 | 2 => on.write_all(part)?,
                _ => whole.extend_from_slice(part),
            }
        }
        match kind {
            0 | 2 | 10 => {}
            9 => send(back, 10, &whole)?,
            8 => return Ok(()),
            _ => return Err(bad()),
        }
    }
}
fn base64(data: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    data.chunks(3).flat_map(|c| {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        (0..4).map(move |i| if i <= c.len() { SIGNS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' })
    }).collect()
}

#[cfg(test)]
pub fn check_knocks() {
    let now = Instant::now();
    let after = |s| now + Duration::from_secs(s);
    assert!(fresh("a", now) && fresh("a", after(5)) && fresh("b", after(40)));
    assert!(!fresh("a", after(40)) && !fresh("a", after(3600)));
}
