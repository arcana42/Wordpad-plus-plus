//! A 128-bit secret in thirteen 10-bit symbols, with two canonical padding bits.
//! Internet invitations append IPv4 and the mapped UDP port, plus a version nibble.
//! A copied LAN invitation appends @IPv4. The old 16-symbol codes remain readable.
use super::{browsers, code, Code, Reach};
use sha2::{Digest,Sha256};
use std::{io::{Read, Write}, net::{Ipv4Addr, TcpStream}, time::Duration};
const SET: &str = include_str!("tiles.txt");
// Old spellings are input-only. The numeric slots and packed bytes never change.
const LEGACY: &str = include_str!("tiles-legacy.txt");
fn slot(ch: char) -> Option<u32> {
    static INDEX: std::sync::OnceLock<std::collections::HashMap<char, u32>> =
        std::sync::OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut map: std::collections::HashMap<_, _> = SET.trim().chars()
            .enumerate().map(|(i, c)| (c, i as u32)).collect();
        for line in LEGACY.lines() {
            let (old, number) = line.split_once(' ').expect("legacy tile row");
            let value = number.parse::<u32>().expect("legacy tile slot");
            assert!(value < 1024 && old.chars().count() == 1);
            assert!(map.insert(old.chars().next().unwrap(), value).is_none());
        }
        map
    });
    index.get(&ch).copied()
}
const BAD: &str = "Use all 13 emojis and the displayed @address, or paste the full code.";
const FULL: &str = "For this invitation use the full code or QR.";

fn encode(secret: &[u8;16]) -> String { pack(secret,0) }

fn pack(bytes: &[u8],suffix:u32) -> String {
    let table: Vec<_> = SET.trim().chars().collect();
    let mut result = String::new();
    let (mut acc, mut bits) = (0u32, 0);
    for b in bytes {
        acc = (acc << 8) | u32::from(*b);
        bits += 8;
        if bits >= 10 {
            bits -= 10;
            result.push(table[((acc >> bits) & 1023) as usize]);
        }
    }
    result.push(table[(((acc << (10-bits)) | suffix) & 1023) as usize]);
    result
}
pub fn internet_tiles(text:&str) -> Option<String> {
    let c = Code::read(text).ok()?;
    let encoded = text.split_once('@')?.1.split_once('~')?.1.split('*').next()?;
    let route = code::unbase64url(encoded)?;
    if route.len()<=39 || route[0]!=2 || route[5..7]==[0,0] {return None;}
    Some(pack(&[&c.secret[..],&route[1..7]].concat(),1))
}
fn decode(text: &str) -> Result<(Ipv4Addr,[u8;16]), &'static str> {
    let (symbols,host) = text.split_once('@').map_or((text,None),|(s,h)| (s,Some(h.trim())));
    let mut bytes = Vec::with_capacity(20);
    let (mut acc, mut bits) = (0u32, 0);
    for ch in symbols.chars().filter(|c| !c.is_whitespace() && !matches!(*c, '\u{fe0e}' | '\u{fe0f}')) {
        if bytes.len() >= 20 { return Err(BAD); }
        acc = (acc << 10) | slot(ch).ok_or(BAD)?;
        bits += 10;
        while bits >= 8 {
            bits -= 8;
            bytes.push((acc >> bits) as u8);
        }
    }
    let (ip,key) = match (bytes.len(),bits,host) {
        (16,2,host) if acc & 3 == 0 => (host.unwrap_or("127.0.0.1").parse::<Ipv4Addr>().map_err(|_|BAD)?, &bytes[..]),
        (20,0,None) => (Ipv4Addr::new(bytes[0],bytes[1],bytes[2],bytes[3]), &bytes[4..]),
        _ => return Err(BAD),
    };
    if !ip.is_private() && ip != Ipv4Addr::LOCALHOST { return Err(FULL); }
    Ok((ip,key.try_into().map_err(|_|BAD)?))
}
pub fn grid(text: &str) -> String {
    Code::read(text).map(|c| encode(&c.secret)).unwrap_or_default()
}
pub fn address(text: &str) -> Option<Ipv4Addr> {
    let at = text.split_once('@')?.1.split(['*','~']).next()?;
    if at == super::HERE { return Some(Ipv4Addr::LOCALHOST); }
    at.split(',').filter_map(|a| a.parse::<Ipv4Addr>().ok()).find(|a| a.is_private())
}

// QR alphanumeric mode. This shares the WP3 scanner's Base45 alphabet.
fn base45(data:&[u8]) -> String {
    const SIGNS:&[u8;45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
    let mut out = String::from("WP6:");
    for pair in data.chunks(2) {
        let mut value = pair.iter().fold(0usize,|v,&b| v*256 + usize::from(b));
        for _ in 0..=pair.len() {
            out.push(SIGNS[value%45] as char);
            value /= 45;
        }
    }
    out
}

// WP6 = route type, full random secret, endpoint, checksum. WebRTC routes
// retain the complete DTLS fingerprint and any explicit STUN server.
// Fetch identity and expiry with the signed challenge after initial contact.
pub fn compact(text:&str, reach:Reach) -> Option<String> {
    let code = Code::read(text).ok()?;
    let at = text.split_once('@')?.1.split('*').next()?;
    let route = match reach {
        Reach::Here => vec![0],
        Reach::Network => {
            let ip = address(text)?;
            match at.split_once('~') {
                Some((_,v)) => {
                    let bytes = code::unbase64url(v)?;
                    if bytes.len()!=39 || bytes[0]!=3 || bytes[1..5]!=ip.octets() { return None; }
                    bytes
                },
                None => [&[1][..], &ip.octets()].concat()
            }
        }
        Reach::Internet => {
            let bytes = code::unbase64url(at.split_once('~')?.1)?;
            if bytes.len()<=39 || bytes[0]!=2 {return None;}
            // The server travels with the code. Store the port in two bytes
            // and represent the common "stun." prefix with a route tag.
            let (host,port) = std::str::from_utf8(&bytes[39..]).ok()?.rsplit_once(':')?;
            let port = port.parse::<u16>().ok()?;
            let (kind,name) = host.strip_prefix("stun.").map_or((4,host),|rest| (5,rest));
            [&[kind][..],&bytes[1..39],&port.to_be_bytes(),name.as_bytes()].concat()
        }
    };
    let mut frame = [&route[..1], &code.secret, &route[1..]].concat();
    let digest = Sha256::digest(&frame);
    frame.extend(&digest[..4]);
    Some(base45(&frame))
}
fn signed(nonce:&str, id:&str, expires:u64) -> String {
    format!("Wordpad++ tiles 1\0{nonce}\0{id}\0{expires}")
}
pub fn answer(path:&str, local:bool) -> Option<String> {
    reply(path,local,None)
}
pub(super) fn reply(path:&str, local:bool, permanent:Option<[u8;32]>) -> Option<String> {
    let invite = super::kept_code().ok()??;
    if invite.by.is_some() || invite.code.expired(super::now()) || (invite.reach? == Reach::Here && !local) {return None;}
    if permanent.is_some() && invite.reach != Some(Reach::Internet) {return None;}
    let c = invite.code;
    let mut parts = path.split('/');
    let (stamp, nonce, proof) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || stamp.parse::<u64>().ok()?.abs_diff(super::now()) > 600 || nonce.len() != 32 {return None;}
    if !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {return None;}
    let version = if permanent.is_some() {2} else {1};
    if !code::made_with(&c.secret,format!("Wordpad++ tiles request {version}\0{stamp}.{nonce}").as_bytes(),proof) {return None;}
    let i = code::base64url(&c.id);
    if let Some(print) = permanent {
        let f = code::base64url(&print);
        let m = code::proof(&c.secret,format!("Wordpad++ tiles 2\0{nonce}\0{i}\0{}\0{f}",c.expires).as_bytes());
        return Some(serde_json::json!({"i":i,"x":c.expires,"f":f,"m":m}).to_string());
    }
    let m = code::proof(&c.secret,signed(nonce,&i,c.expires).as_bytes());
    Some(serde_json::json!({"i":i,"x":c.expires,"m":m}).to_string())
}
fn request(ip:Ipv4Addr, port:u16, secret:[u8;16]) -> Option<Code> {
    let timeout = Duration::from_secs(3);
    let mut socket = TcpStream::connect_timeout(&(ip,port).into(),timeout).ok()?;
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    let mut word = [0u8;16];
    getrandom::fill(&mut word).ok()?;
    let nonce:String = word.iter().map(|b|format!("{b:02x}")).collect();
    let stamp = super::now().to_string();
    let proof = code::proof(&secret,format!("Wordpad++ tiles request 1\0{stamp}.{nonce}").as_bytes());
    write!(socket,"GET /tiles/{stamp}/{nonce}/{proof} HTTP/1.1\r\nHost: {ip}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: V29yZHBhZCsrIGNoZWNrIQ==\r\n\r\n").ok()?;
    let mut data = Vec::new();
    // The one-shot endpoint closes immediately after its binary frame.
    socket.take(2048).read_to_end(&mut data).ok()?;
    if !data.starts_with(b"HTTP/1.1 101 ") {return None;}
    let start = data.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let frame = data.get(start..)?;
    if *frame.first()? != 130 {return None;}
    let (offset,len) = match *frame.get(1)? {
        n @ 0..=125 => (2, n as usize),
        126 => (4, u16::from_be_bytes(frame.get(2..4)?.try_into().ok()?) as usize),
        _ => return None
    };
    let v:serde_json::Value = serde_json::from_slice(frame.get(offset..offset+len)?).ok()?;
    let (id,expires) = (v["i"].as_str()?,v["x"].as_u64()?);
    if !code::made_with(&secret,signed(&nonce,id,expires).as_bytes(),v["m"].as_str()?) {return None;}
    Some(Code{id:code::unbase64url(id)?.try_into().ok()?,secret,expires})
}
pub fn resolve(text:&str)->Result<Code,String> {
    if text.chars().filter(|c| slot(*c).is_some()).take(18).count()==18 {
        return Err("Use this 18-emoji code in the new HTML version. For desktop pairing paste the full code.".into());
    }
    let (ip,secret) = decode(text)?;
    request(ip,browsers::PORT,secret).ok_or_else(|| if ip.is_loopback() {
        "Wordpad++ on this computer doesn't know these emojis. For another computer, paste them with the @address that it shows, or paste the full code."
    } else {
        "Could not confirm these emojis on the local network. Check the order or paste the full code."
    }.into())
}
