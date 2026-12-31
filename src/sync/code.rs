//! The code one computer shows and the other takes, and the proof that comes
//! back. The code holds the showing computer's device ID, a random secret and
//! when it stops working.
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// How long a code works.
pub const LIFETIME: u64 = 4 * 60 * 60;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const PREFIX: &str = "WP2";
const PAGE_PREFIX: &str = "WP3-";
/// Ends a code. The first builds of 0.9 made the computer that showed a code
/// an introducer when they read 0 here; with 1 they leave that alone.
const LAST: u8 = 1;
/// Sits between a computer's name and its proof.
const TAG: &str = " ~ditto1~";

pub type Id = [u8; 32];

#[derive(Clone, PartialEq, Debug)]
pub struct Code {
    pub id: Id,
    pub secret: [u8; 16],
    pub expires: u64,
}

fn base32(data: &[u8]) -> String {
    let (mut out, mut hold, mut bits) = (String::new(), 0u32, 0);
    for &b in data {
        hold = hold << 8 | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[(hold >> bits & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[(hold << (5 - bits) & 31) as usize] as char);
    }
    out
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut hold, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes() {
        hold = hold << 5 | ALPHABET.iter().position(|&a| a == c)? as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((hold >> bits) as u8);
        }
    }
    Some(out)
}

/// Letters and digits only, with the ones people mix up put right.
fn tidy(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| match c.to_ascii_uppercase() {
        '0' => 'O',
        '1' => 'I',
        '8' => 'B',
        c => c,
    }).collect()
}

fn check_digit(part: &[u8]) -> char {
    let (mut factor, mut sum) = (1, 0);
    for c in part {
        let point = ALPHABET.iter().position(|a| a == c).unwrap_or(0) * factor;
        factor = 3 - factor;
        sum += point / 32 + point % 32;
    }
    ALPHABET[(32 - sum % 32) % 32] as char
}

/// A device ID the way Syncthing writes it.
pub fn show_id(id: &Id) -> String {
    let plain = base32(id);
    let checked: String = plain.as_bytes().chunks(13).flat_map(|p| p.iter().map(|&b| b as char).chain([check_digit(p)])).collect();
    checked.as_bytes().chunks(7).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-")
}

pub fn read_id(text: &str) -> Option<Id> {
    let text = tidy(text);
    if text.len() != 56 {
        return None;
    }
    let mut plain = String::new();
    for part in text.as_bytes().chunks(14) {
        if check_digit(&part[..13]) != part[13] as char {
            return None;
        }
        plain.push_str(std::str::from_utf8(&part[..13]).ok()?);
    }
    unbase32(&plain)?.try_into().ok()
}

impl Code {
    pub fn new(id: Id, now: u64) -> Result<Self, String> {
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(|e| e.to_string())?;
        Ok(Self { id, secret, expires: now + LIFETIME })
    }

    pub fn show(&self) -> String {
        let mut data = [&self.id[..], &self.secret, &(self.expires as u32).to_be_bytes(), &[LAST]].concat();
        let sum = Sha256::digest(&data);
        data.extend(&sum[..3]);
        let text = base32(&data);
        let groups: Vec<&str> = text.as_bytes().chunks(8).map(|c| std::str::from_utf8(c).unwrap()).collect();
        format!("{PREFIX}-{}", groups.join("-"))
    }

    pub fn read(text: &str) -> Result<Self, String> {
        const BAD: &str = "That isn't a complete Wordpad++ code. Copy it again, all of it.";
        if text.trim().starts_with(PAGE_PREFIX) || text.trim().starts_with("WP4-") {
            return Self::of_page(text).ok_or(BAD)?;
        }
        // The prefix goes through the same tidying as the rest.
        // What comes after it says where it works.
        let text = tidy(text.split('@').next().unwrap_or(""));
        let data = text.strip_prefix(&tidy(PREFIX)).and_then(unbase32).filter(|d| d.len() == 56).ok_or(BAD)?;
        if Sha256::digest(&data[..53])[..3] != data[53..] {
            return Err(BAD.into());
        }
        Ok(Self {
            id: data[..32].try_into().unwrap(),
            secret: data[32..48].try_into().unwrap(),
            expires: u32::from_be_bytes(data[48..52].try_into().unwrap()) as u64,
        })
    }

    /// What a browser's page shows. Only one for this same computer is of use
    /// here: the page asks for this program there. On other computers nothing
    /// can reach a page that hasn't called first.
    fn of_page(text: &str) -> Option<Result<Self, String>> {
        const ELSEWHERE: &str = "This code is from a browser, for another browser. To connect that browser to this computer, choose here how, and paste the code from here there.";
        let text: String = text.split_whitespace().collect();
        let Some(data) = text.strip_prefix(PAGE_PREFIX) else { return Some(Err(ELSEWHERE.into())) };
        let data = unbase64url(data)?;
        let (data, sum) = data.split_at_checked(data.len().checked_sub(4)?)?;
        if Sha256::digest(data)[..4] != *sum {
            return None;
        }
        let said: serde_json::Value = serde_json::from_slice(data.split(|&b| b == 0).next()?).ok()?;
        if said["l"] != 1 {
            return Some(Err(ELSEWHERE.into()));
        }
        let secret = unbase64url(said["s"].as_str()?)?.try_into().ok()?;
        Some(Ok(Self { id: read_id(said["i"].as_str()?)?, secret, expires: said["x"].as_u64()? }))
    }
    pub fn is_of_page(text: &str) -> bool {
        text.trim().starts_with(PAGE_PREFIX)
    }

    pub fn expired(&self, now: u64) -> bool {
        // A clock set far back doesn't bring an old code to life.
        now >= self.expires || now + LIFETIME + 600 < self.expires
    }

    fn mac(&self, joining: &Id) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).unwrap();
        mac.update(b"Wordpad++ Ditto pairing 1\0");
        mac.update(&self.id);
        mac.update(joining);
        mac
    }

    /// The joining computer's name with the proof added. The proof is made
    /// for that computer's own ID, so it's useless to any other.
    pub fn tagged(&self, name: &str, joining: &Id) -> String {
        format!("{}{TAG}{}", plain_name(name), base32(&self.mac(joining).finalize().into_bytes()))
    }

    /// Whether a name carries the right proof for the computer that sent it.
    pub fn proves(&self, name: &str, joining: &Id) -> bool {
        name.rsplit_once(TAG).and_then(|(_, p)| unbase32(p)).is_some_and(|p| self.mac(joining).verify_slice(&p).is_ok())
    }
}

/// A code and where it works, with a few letters that tell a page whether it
/// has all of that: a part of an address is an address too.
pub fn whole(text: &str) -> String {
    format!("{text}*{}", &base32(&Sha256::digest(text)[..3])[..4])
}

/// Whether `proof` was made for `said` with this key.
pub fn made_with(key: &[u8], said: &[u8], proof: &str) -> bool {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(said);
    unbase32(proof).is_some_and(|p| mac.verify_slice(&p).is_ok())
}

pub fn proof(key: &[u8], said: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(said);
    base32(&mac.finalize().into_bytes())
}

const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
pub fn base64url(data: &[u8]) -> String {
    data.chunks(3).flat_map(|c| {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        (0..=c.len()).map(move |i| SIGNS[(n >> (18 - 6 * i) & 63) as usize] as char)
    }).collect()
}
pub fn unbase64url(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut hold, mut bits) = (vec![], 0u32, 0);
    for c in text.bytes() {
        hold = hold << 6 | SIGNS.iter().position(|&s| s == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((hold >> bits) as u8);
        }
    }
    Some(out)
}

/// A computer's name without a proof.
pub fn plain_name(name: &str) -> &str {
    name.rsplit_once(TAG).map_or(name, |(name, _)| name)
}
