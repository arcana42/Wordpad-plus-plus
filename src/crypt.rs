//! Password encryption of documents.
//!
//! Saving always uses AES-256:
//!
//! * ODT: the whole package at once, as LibreOffice 24.8 and later do
//!   ("wholesome" encryption): AES-256-GCM with a key from Argon2id.
//! * DOCX: Office's agile encryption, AES-256-CBC with SHA-512 and an HMAC.
//! * PDF: the standard security handler of PDF 2.0 (revision 6), AES-256.
//!
//! Opening also takes what older programs wrote: ODF files encrypted entry by
//! entry with AES-CBC, AES-GCM or Blowfish, and DOCX files with AES-128, 192
//! or 256 in the standard or agile form. Saving such a file upgrades it.
//!
//! OneNote sections (.one) are encrypted as OneNote does, each object and file
//! on its own with a key from the same agile settings.
//!
//! Recovery copies in formats without encryption of their own (rich text) go
//! into a small envelope with the ODT cipher.
use crate::files::Result;
use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes_gcm::{aead::AeadInOut, Aes256Gcm};
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::{
    io::{Cursor, Read, Seek, Write},
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

/// Opening needs a password.
pub const LOCKED: &str = "This document is encrypted. Enter its password to open it.";
/// The password given is not the one the document was encrypted with.
pub const WRONG: &str = "That password doesn't open this document. Check it and try again.";
const DAMAGED: &str = "This encrypted document is damaged or was changed after it was saved, so it can't be opened.";
const UNKNOWN: &str = "This document uses a kind of encryption that Wordpad++ doesn't support.";

/// Unpacked documents larger than this are refused.
const MAX: u64 = 256 << 20;
/// Limits on what a file can ask the key derivation to do.
const MAX_ROUNDS: u32 = 10_000_000;
const MAX_MEMORY: u32 = 1 << 20; // KiB

const ENVELOPE: &[u8; 8] = b"WPPENC1\0";
const MANIFEST: &str = "META-INF/manifest.xml";
const PACKAGE: &str = "encrypted-package";

type Key = Zeroizing<[u8; 32]>;

/// A document's password. Copies share one text, which is wiped from memory
/// with the last of them.
#[derive(Clone)]
pub struct Password(Arc<Inner>);
struct Inner {
    text: Zeroizing<String>,
    /// The Argon2id key last made for saving and its salt. Making one takes
    /// 64 MiB and a moment, so a window reuses it; every file still gets an
    /// initialization vector of its own.
    key: Mutex<Option<([u8; 16], Key)>>,
    /// The password hashed for OneNote sections, with its salt: a notebook
    /// has many sections, and one is slow to make.
    spun: Mutex<Option<([u8; 16], Zeroizing<Vec<u8>>)>>,
}
impl Password {
    pub fn new(text: &str) -> Self {
        Self(Arc::new(Inner { text: Zeroizing::new(text.to_owned()), key: Mutex::new(None), spun: Mutex::new(None) }))
    }
    fn text(&self) -> &str {
        &self.0.text
    }
    fn saving_key(&self) -> Result<([u8; 16], Key)> {
        let mut slot = self.0.key.lock().map_err(|_| "Encryption stopped unexpectedly.")?;
        if slot.is_none() {
            let salt = random()?;
            *slot = Some((salt, argon2id(self.text(), &salt, 3, 65536, 4)?));
        }
        Ok(slot.clone().unwrap())
    }
}
impl PartialEq for Password {
    fn eq(&self, other: &Self) -> bool {
        self.text() == other.text()
    }
}
/// Never shows the password.
impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Password(…)")
    }
}

/// Whether Wordpad++ can encrypt files of this format.
pub fn supports(ext: &str) -> bool {
    matches!(ext, "odt" | "docx" | "pdf" | "one" | "onetoc2" | "onepkg")
}

/// Why a file of this format can't be saved with a password.
pub fn refusal(ext: &str) -> String {
    let kind = match ext {
        "vault" => "Obsidian vaults".into(),
        "" => "Text files".into(),
        _ => format!("{} files", ext.to_uppercase()),
    };
    let instead = if ext == "vault" { "Save the notebook as OneNote" } else { "Save the document as DOCX, ODT or OneNote" };
    format!("{kind} can't be encrypted. {instead}, or turn off Encryption in the File menu.")
}
/// The password typed twice in the Encryption window.
pub fn chosen(password: &str, again: &str) -> Result<Password> {
    if password.is_empty() {
        Err("Enter a password.".into())
    } else if password != again {
        Err("The passwords don't match. Type the same password twice.".into())
    } else {
        Ok(Password::new(password))
    }
}
/// What the Encryption window says below its fields.
pub const FORGET: &str = "Keep the password somewhere safe. Without it, no one can open the document, not even you.";

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|_| "The system could not provide random numbers for encryption.")?;
    Ok(b)
}
fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

// ----- Ciphers ------------------------------------------------------------------

/// AES with any of its key sizes.
enum Aes {
    A(aes::Aes128),
    B(aes::Aes192),
    C(aes::Aes256),
}
impl Aes {
    fn new(key: &[u8]) -> Result<Self> {
        Ok(match key.len() {
            16 => Aes::A(aes::Aes128::new_from_slice(key).map_err(e)?),
            24 => Aes::B(aes::Aes192::new_from_slice(key).map_err(e)?),
            32 => Aes::C(aes::Aes256::new_from_slice(key).map_err(e)?),
            _ => return Err(UNKNOWN.into()),
        })
    }
    fn encrypt(&self, block: &mut [u8]) {
        let b: &mut Array<u8, _> = block.try_into().expect("a whole block");
        match self {
            Aes::A(c) => c.encrypt_block(b),
            Aes::B(c) => c.encrypt_block(b),
            Aes::C(c) => c.encrypt_block(b),
        }
    }
    fn decrypt(&self, block: &mut [u8]) {
        let b: &mut Array<u8, _> = block.try_into().expect("a whole block");
        match self {
            Aes::A(c) => c.decrypt_block(b),
            Aes::B(c) => c.decrypt_block(b),
            Aes::C(c) => c.decrypt_block(b),
        }
    }
    /// CBC without padding; whole blocks only.
    fn cbc_encrypt(&self, iv: &[u8], data: &mut [u8]) {
        let mut last: [u8; 16] = iv[..16].try_into().unwrap();
        for block in data.chunks_exact_mut(16) {
            block.iter_mut().zip(last).for_each(|(b, l)| *b ^= l);
            self.encrypt(block);
            last.copy_from_slice(block);
        }
    }
    fn cbc_decrypt(&self, iv: &[u8], data: &mut [u8]) {
        let mut last: [u8; 16] = iv[..16].try_into().unwrap();
        for block in data.chunks_exact_mut(16) {
            let next: [u8; 16] = (&*block).try_into().unwrap();
            self.decrypt(block);
            block.iter_mut().zip(last).for_each(|(b, l)| *b ^= l);
            last = next;
        }
    }
}

fn gcm_encrypt(key: &[u8; 32], iv: &[u8; 12], data: &mut Vec<u8>) -> Result<()> {
    Aes256Gcm::new(key.into()).encrypt_in_place(iv.into(), b"", data).map_err(|_| "The document is too large to encrypt.".into())
}
/// Decrypts and checks `data`, which ends with its tag.
fn gcm_decrypt(key: &[u8], iv: &[u8], data: &mut Vec<u8>) -> bool {
    use aes_gcm::{aes::Aes128, aes::Aes192, AesGcm};
    let Ok(iv) = iv.try_into() else { return false };
    match key.len() {
        16 => AesGcm::<Aes128, _>::new_from_slice(key).is_ok_and(|c| c.decrypt_in_place(iv, b"", data).is_ok()),
        24 => AesGcm::<Aes192, _>::new_from_slice(key).is_ok_and(|c| c.decrypt_in_place(iv, b"", data).is_ok()),
        32 => Aes256Gcm::new_from_slice(key).is_ok_and(|c| c.decrypt_in_place(iv, b"", data).is_ok()),
        _ => false,
    }
}

/// The key Argon2id makes from the SHA-256 of the password.
fn argon2id(password: &str, salt: &[u8], rounds: u32, memory: u32, lanes: u32) -> Result<Key> {
    let start: Key = Zeroizing::new(Sha256::digest(password.as_bytes()).into());
    argon2id_raw(&*start, salt, rounds, memory, lanes, 32).map(|k| Zeroizing::new((*k)[..].try_into().unwrap()))
}
fn argon2id_raw(start: &[u8], salt: &[u8], rounds: u32, memory: u32, lanes: u32, size: usize) -> Result<Zeroizing<Vec<u8>>> {
    if rounds > 100 || memory > MAX_MEMORY || lanes > 64 {
        return Err("This document asks for far more work to open than any program should, so Wordpad++ won't open it.".into());
    }
    let params = argon2::Params::new(memory, rounds, lanes, Some(size)).map_err(|_| UNKNOWN)?;
    let mut key = Zeroizing::new(vec![0; size]);
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(start, salt, &mut key)
        .map_err(|_| DAMAGED)?;
    Ok(key)
}

/// Compares without telling by timing where two values differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |x, (a, b)| x | (a ^ b)) == 0
}

// ----- Any format ------------------------------------------------------------------

/// Whether `data` is an encrypted document.
pub fn is_locked(data: &[u8]) -> bool {
    is_locked_in(Cursor::new(data))
}
/// The same for a file, reading only what it takes to tell.
pub fn is_locked_in(mut file: impl Read + Seek) -> bool {
    let mut head = [0; 8];
    if file.read_exact(&mut head).is_err() || file.rewind().is_err() {
        return false;
    }
    match &head {
        ENVELOPE => true,
        [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] => {
            cfb::CompoundFile::open(file).is_ok_and(|f| f.exists("/EncryptionInfo") && f.exists("/EncryptedPackage"))
        }
        [b'P', b'K', 3, 4, ..] => manifest(file).is_some_and(|m| m.contains("encryption-data")),
        _ => false,
    }
}

/// The document as it was before it was encrypted. `LOCKED` and `WRONG` are
/// the errors for a missing and a wrong password.
pub fn unlock(data: Vec<u8>, password: Option<&Password>) -> Result<Vec<u8>> {
    if !is_locked(&data) {
        return Ok(data);
    }
    let Some(password) = password else { return Err(LOCKED.into()) };
    if let Some(rest) = data.strip_prefix(ENVELOPE) {
        if rest.len() < 28 + 16 {
            return Err(DAMAGED.into());
        }
        let key = argon2id(password.text(), &rest[..16], 3, 65536, 4)?;
        let mut body = rest[28..].to_vec();
        return if gcm_decrypt(&*key, &rest[16..28], &mut body) { Ok(body) } else { Err(WRONG.into()) };
    }
    if data.starts_with(b"PK") {
        odf_unlock(&data, password)
    } else {
        office_unlock(&data, password)
    }
}

/// Encrypts an ODT or DOCX package.
pub fn lock(plain: &[u8], ext: &str, password: &Password) -> Result<Vec<u8>> {
    match ext {
        "odt" => odf_lock(plain, password),
        "docx" => office_lock(plain, password),
        _ => Err(refusal(ext)),
    }
}
/// Encrypts a recovery copy or an earlier version, whatever its format.
pub fn lock_copy(plain: &[u8], ext: &str, password: &Password) -> Result<Vec<u8>> {
    if matches!(ext, "odt" | "docx") {
        return lock(plain, ext, password);
    }
    let (salt, key) = password.saving_key()?;
    let iv: [u8; 12] = random()?;
    let mut body = plain.to_vec();
    gcm_encrypt(&key, &iv, &mut body)?;
    Ok([ENVELOPE, &salt[..], &iv, &body].concat())
}

// ----- OpenDocument ------------------------------------------------------------------

fn manifest(file: impl Read + Seek) -> Option<String> {
    let mut zip = ZipArchive::new(file).ok()?;
    let mut text = String::new();
    let part = zip.by_name(MANIFEST).ok()?;
    part.take(4 << 20).read_to_string(&mut text).ok()?;
    Some(text)
}
fn entry(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>> {
    let mut out = vec![];
    zip.by_name(name).map_err(|_| DAMAGED)?.take(MAX + 1).read_to_end(&mut out).map_err(|_| DAMAGED)?;
    if out.len() as u64 > MAX {
        return Err("The unpacked document exceeds 256 MiB.".into());
    }
    Ok(out)
}
fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    flate2::read::DeflateDecoder::new(data).take(MAX + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX).then_some(out)
}
fn deflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut z = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default());
    z.write_all(data).and_then(|_| z.finish()).map_err(e)
}

/// Base64 as XML documents use it.
fn b64(data: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { SET[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}
fn unb64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut n, mut bits) = (vec![], 0u32, 0);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        n = n << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// How one entry of an ODF package is encrypted, from the manifest.
struct Entry {
    path: String,
    cipher: String,
    iv: Vec<u8>,
    start: String,
    kdf: String,
    salt: Vec<u8>,
    key_size: usize,
    rounds: u32,
    memory: u32,
    lanes: u32,
    checksum: Option<(String, Vec<u8>)>,
}
fn entries(xml: &str) -> Option<Vec<Entry>> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let mut out = vec![];
    for file in doc.descendants().filter(|n| n.tag_name().name() == "file-entry") {
        let child = |of: roxmltree::Node, name: &str| of.children().find(|c| c.tag_name().name() == name).map(|c| c.id());
        let Some(data) = child(file, "encryption-data").and_then(|id| doc.get_node(id)) else { continue };
        // The parameters have moved between namespaces, so go by local name.
        let get = |node: &str, name: &str| {
            let n = if node.is_empty() { data } else { doc.get_node(child(data, node)?)? };
            n.attributes().find(|a| a.name() == name).map(|a| a.value().to_owned())
        };
        let number = |names: &[&str]| names.iter().find_map(|n| get("key-derivation", n)?.parse().ok());
        let start = get("start-key-generation", "start-key-generation-name").unwrap_or_default();
        out.push(Entry {
            path: file.attributes().find(|a| a.name() == "full-path")?.value().to_owned(),
            cipher: get("algorithm", "algorithm-name")?,
            iv: unb64(&get("algorithm", "initialisation-vector")?)?,
            start,
            kdf: get("key-derivation", "key-derivation-name")?,
            salt: unb64(&get("key-derivation", "salt")?)?,
            key_size: number(&["key-size"]).unwrap_or(16) as usize,
            rounds: number(&["iteration-count", "argon2-iterations"]).unwrap_or(1024),
            memory: number(&["argon2-memory"]).unwrap_or(65536),
            lanes: number(&["argon2-lanes", "argon2-parallelism"]).unwrap_or(4),
            checksum: get("", "checksum-type").zip(get("", "checksum").and_then(|c| unb64(&c))),
        });
    }
    Some(out)
}
impl Entry {
    fn key(&self, password: &str) -> Result<Zeroizing<Vec<u8>>> {
        let start = Zeroizing::new(if self.start.ends_with("sha256") {
            Sha256::digest(password.as_bytes()).to_vec()
        } else {
            Sha1::digest(password.as_bytes()).to_vec()
        });
        if !(5..=56).contains(&self.key_size) {
            return Err(UNKNOWN.into());
        }
        if self.kdf.to_ascii_lowercase().ends_with("argon2id") {
            return argon2id_raw(&start, &self.salt, self.rounds, self.memory, self.lanes, self.key_size);
        }
        if !self.kdf.to_ascii_uppercase().ends_with("PBKDF2") || self.rounds == 0 || self.rounds > MAX_ROUNDS {
            return Err(UNKNOWN.into());
        }
        let mut key = Zeroizing::new(vec![0; self.key_size]);
        pbkdf2::pbkdf2_hmac::<Sha1>(&start, &self.salt, self.rounds, &mut key);
        Ok(key)
    }
    /// The entry's contents, or None with the wrong password.
    fn decrypt(&self, key: &[u8], mut data: Vec<u8>) -> Result<Option<Vec<u8>>> {
        let cipher = self.cipher.to_ascii_lowercase();
        if cipher.ends_with("-gcm") {
            // The initialization vector also comes first in the data.
            if data.len() < 28 || self.iv.len() != 12 || data[..12] != self.iv[..] {
                return Err(DAMAGED.into());
            }
            let mut body = data.split_off(12);
            return Ok(if gcm_decrypt(key, &self.iv, &mut body) { inflate(&body) } else { None });
        }
        if cipher.ends_with("-cbc") {
            if data.is_empty() || data.len() % 16 != 0 || self.iv.len() != 16 {
                return Err(DAMAGED.into());
            }
            Aes::new(key)?.cbc_decrypt(&self.iv, &mut data);
            let pad = *data.last().unwrap() as usize;
            if pad == 0 || pad > 16 {
                return Ok(None);
            }
            data.truncate(data.len() - pad);
        } else if cipher.contains("blowfish") {
            let cipher: blowfish::Blowfish = KeyInit::new_from_slice(key).map_err(|_| UNKNOWN)?;
            let mut last: [u8; 8] = self.iv.as_slice().try_into().map_err(|_| DAMAGED)?;
            for block in data.chunks_mut(8) {
                cipher.encrypt_block((&mut last).into());
                let next: Vec<u8> = block.to_vec();
                block.iter_mut().zip(last).for_each(|(b, l)| *b ^= l);
                last[..next.len()].copy_from_slice(&next);
            }
        } else {
            return Err(UNKNOWN.into());
        }
        if let Some((kind, sum)) = &self.checksum {
            let part = if kind.to_ascii_lowercase().ends_with("1k") { &data[..data.len().min(1024)] } else { &data[..] };
            let got = if kind.to_ascii_lowercase().contains("sha256") { Sha256::digest(part).to_vec() } else { Sha1::digest(part).to_vec() };
            if !same(&got, sum) {
                return Ok(None);
            }
        }
        Ok(inflate(&data))
    }
}
fn odf_unlock(data: &[u8], password: &Password) -> Result<Vec<u8>> {
    let xml = manifest(Cursor::new(data)).ok_or(DAMAGED)?;
    let list = entries(&xml).ok_or(DAMAGED)?;
    let mut zip = ZipArchive::new(Cursor::new(data)).map_err(|_| DAMAGED)?;
    // The whole package in one entry.
    if let Some(whole) = list.iter().find(|f| f.path == PACKAGE) {
        let key = whole.key(password.text())?;
        let plain = whole.decrypt(&key, entry(&mut zip, PACKAGE)?)?.ok_or(WRONG)?;
        return if plain.starts_with(b"PK\x03\x04") { Ok(plain) } else { Err(DAMAGED.into()) };
    }
    // One entry at a time: put together a package without encryption.
    let mut keys: Vec<(Vec<u8>, u32, Zeroizing<Vec<u8>>)> = vec![];
    let mut out = ZipWriter::new(Cursor::new(vec![]));
    let names: Vec<String> = zip.file_names().flatten().map(|n| n.into_owned()).collect();
    let mut total = 0;
    let mut opened = false;
    // The type goes first, uncompressed.
    let first = names.iter().filter(|n| *n == "mimetype");
    for name in first.chain(names.iter().filter(|n| *n != "mimetype" && *n != MANIFEST && !n.ends_with('/'))) {
        let raw = entry(&mut zip, name)?;
        let plain = match list.iter().find(|f| f.path == *name) {
            None => raw,
            Some(f) => {
                // LibreOffice 7 and earlier share one key between entries.
                let at = match keys.iter().position(|k| k.0 == f.salt && k.1 == f.rounds) {
                    Some(at) => at,
                    None => {
                        keys.push((f.salt.clone(), f.rounds, f.key(password.text())?));
                        keys.len() - 1
                    }
                };
                match f.decrypt(&keys[at].2, raw)? {
                    Some(p) => {
                        opened = true;
                        p
                    }
                    None => return Err(if opened { DAMAGED } else { WRONG }.into()),
                }
            }
        };
        total += plain.len() as u64;
        if total > MAX {
            return Err("The unpacked document exceeds 256 MiB.".into());
        }
        let stored = name == "mimetype";
        let how = if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
        out.start_file(name.as_str(), SimpleFileOptions::default().compression_method(how)).map_err(e)?;
        out.write_all(&plain).map_err(e)?;
    }
    out.start_file(MANIFEST, SimpleFileOptions::default()).map_err(e)?;
    out.write_all(without_encryption(&xml).ok_or(DAMAGED)?.as_bytes()).map_err(e)?;
    Ok(out.finish().map_err(e)?.into_inner())
}
/// The manifest without its encryption data.
fn without_encryption(xml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let mut out = String::new();
    let mut at = 0;
    for n in doc.descendants().filter(|n| n.tag_name().name() == "encryption-data") {
        out.push_str(&xml[at..n.range().start]);
        at = n.range().end;
    }
    out.push_str(&xml[at..]);
    Some(out)
}

fn odf_lock(plain: &[u8], password: &Password) -> Result<Vec<u8>> {
    let kind = ZipArchive::new(Cursor::new(plain))
        .ok()
        .and_then(|mut z| {
            let mut s = String::new();
            z.by_name("mimetype").ok()?.take(200).read_to_string(&mut s).ok()?;
            Some(s)
        })
        .filter(|s| !s.contains(['<', '&', '"']))
        .unwrap_or_else(|| "application/vnd.oasis.opendocument.text".into());
    let (salt, key) = password.saving_key()?;
    let iv: [u8; 12] = random()?;
    let mut body = deflate(plain)?;
    gcm_encrypt(&key, &iv, &mut body)?;
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.4" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0">
 <manifest:file-entry manifest:full-path="{PACKAGE}" manifest:media-type="{kind}" manifest:size="{}">
  <manifest:encryption-data>
   <manifest:algorithm manifest:algorithm-name="http://www.w3.org/2009/xmlenc11#aes256-gcm" manifest:initialisation-vector="{}"/>
   <manifest:start-key-generation manifest:start-key-generation-name="http://www.w3.org/2001/04/xmlenc#sha256" manifest:key-size="32"/>
   <manifest:key-derivation manifest:key-derivation-name="urn:org:documentfoundation:names:experimental:office:manifest:argon2id" loext:argon2-iterations="3" loext:argon2-memory="65536" loext:argon2-lanes="4" manifest:salt="{}" manifest:key-size="32"/>
  </manifest:encryption-data>
 </manifest:file-entry>
</manifest:manifest>"#,
        plain.len(),
        b64(&iv),
        b64(&salt),
    );
    let mut out = ZipWriter::new(Cursor::new(vec![]));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    out.start_file("mimetype", stored).map_err(e)?;
    out.write_all(kind.as_bytes()).map_err(e)?;
    out.start_file(PACKAGE, stored).map_err(e)?;
    out.write_all(&iv).and_then(|_| out.write_all(&body)).map_err(e)?;
    out.start_file(MANIFEST, SimpleFileOptions::default()).map_err(e)?;
    out.write_all(xml.as_bytes()).map_err(e)?;
    Ok(out.finish().map_err(e)?.into_inner())
}

// ----- Office ------------------------------------------------------------------

const VERIFIER_INPUT: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
const VERIFIER_VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
const KEY_VALUE: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];
const HMAC_KEY: [u8; 8] = [0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6];
const HMAC_VALUE: [u8; 8] = [0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33];
const SEGMENT: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}
impl Hash {
    fn named(name: &str) -> Result<Self> {
        Ok(match name.to_ascii_uppercase().replace('-', "").as_str() {
            "SHA1" => Hash::Sha1,
            "SHA256" => Hash::Sha256,
            "SHA384" => Hash::Sha384,
            "SHA512" => Hash::Sha512,
            _ => return Err(UNKNOWN.into()),
        })
    }
    fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            parts.iter().fold(D::new(), |d, p| d.chain_update(p)).finalize().to_vec()
        }
        match self {
            Hash::Sha1 => run::<Sha1>(parts),
            Hash::Sha256 => run::<Sha256>(parts),
            Hash::Sha384 => run::<Sha384>(parts),
            Hash::Sha512 => run::<Sha512>(parts),
        }
    }
    fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        macro_rules! run {
            ($d:ty) => {{
                let mut m = <Hmac<$d> as KeyInit>::new_from_slice(key).unwrap();
                m.update(data);
                m.finalize().into_bytes().to_vec()
            }};
        }
        match self {
            Hash::Sha1 => run!(Sha1),
            Hash::Sha256 => run!(Sha256),
            Hash::Sha384 => run!(Sha384),
            Hash::Sha512 => run!(Sha512),
        }
    }
    /// The password hashed `rounds` times, as every Office format does.
    fn spun(self, password: &str, salt: &[u8], rounds: u32) -> Zeroizing<Vec<u8>> {
        let text = Zeroizing::new(password.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
        let mut h = Zeroizing::new(self.of(&[salt, &text]));
        for i in 0..rounds {
            *h = self.of(&[&i.to_le_bytes(), &h]);
        }
        h
    }
}
/// Cuts a hash to `size` or fills it up with 0x36.
fn fit(mut data: Vec<u8>, size: usize) -> Zeroizing<Vec<u8>> {
    data.resize(size, 0x36);
    Zeroizing::new(data)
}

/// The settings of an agile encryption block.
struct Agile {
    salt: Vec<u8>,
    key_bits: usize,
    hash: Hash,
    /// The encrypted HMAC key and value.
    hmac: (Vec<u8>, Vec<u8>),
    p_salt: Vec<u8>,
    p_key_bits: usize,
    p_hash: Hash,
    rounds: u32,
    verifier: (Vec<u8>, Vec<u8>),
    key: Vec<u8>,
}
impl Agile {
    fn parse(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml.trim_end_matches('\0')).map_err(|_| DAMAGED)?;
        let node = |name: &str| doc.descendants().find(|n| n.tag_name().name() == name);
        let data = node("keyData").ok_or(DAMAGED)?;
        let integrity = node("dataIntegrity");
        let pass = node("encryptedKey").ok_or(UNKNOWN)?;
        let get = |n: roxmltree::Node, name: &str| n.attribute(name).map(str::to_owned).ok_or(DAMAGED.to_owned());
        let bytes = |n: roxmltree::Node, name: &str| get(n, name).and_then(|v| unb64(&v).ok_or(DAMAGED.into()));
        let number = |n: roxmltree::Node, name: &str| get(n, name).and_then(|v| v.parse::<usize>().map_err(|_| DAMAGED.into()));
        for n in [data, pass] {
            if get(n, "cipherAlgorithm")? != "AES" || get(n, "cipherChaining")? != "ChainingModeCBC" || number(n, "blockSize")? != 16 {
                return Err(UNKNOWN.into());
            }
        }
        let a = Agile {
            salt: bytes(data, "saltValue")?,
            key_bits: number(data, "keyBits")?,
            hash: Hash::named(&get(data, "hashAlgorithm")?)?,
            hmac: match integrity {
                Some(n) => (bytes(n, "encryptedHmacKey")?, bytes(n, "encryptedHmacValue")?),
                None => (vec![], vec![]),
            },
            p_salt: bytes(pass, "saltValue")?,
            p_key_bits: number(pass, "keyBits")?,
            p_hash: Hash::named(&get(pass, "hashAlgorithm")?)?,
            rounds: number(pass, "spinCount")? as u32,
            verifier: (bytes(pass, "encryptedVerifierHashInput")?, bytes(pass, "encryptedVerifierHashValue")?),
            key: bytes(pass, "encryptedKeyValue")?,
        };
        // Room is made for keys of this size before anything is checked.
        if ![a.key_bits, a.p_key_bits].iter().all(|bits| matches!(bits, 128 | 192 | 256)) {
            return Err(UNKNOWN.into());
        }
        let whole = |b: &[u8]| b.len() % 16 == 0;
        if a.p_salt.len() < 16 || a.rounds > MAX_ROUNDS || !whole(&a.verifier.0) || !whole(&a.verifier.1) || !whole(&a.key) || !whole(&a.hmac.0) || !whole(&a.hmac.1) {
            return Err(DAMAGED.into());
        }
        Ok(a)
    }
    /// The document's key, once the password proves right.
    fn unlock(&self, password: &str) -> Result<Zeroizing<Vec<u8>>> {
        let spun = self.p_hash.spun(password, &self.p_salt, self.rounds);
        let open = |block: &[u8], data: &[u8]| -> Result<Zeroizing<Vec<u8>>> {
            let key = fit(self.p_hash.of(&[&spun, block]), self.p_key_bits / 8);
            let mut out = Zeroizing::new(data.to_vec());
            Aes::new(&key)?.cbc_decrypt(&self.p_salt, &mut out);
            Ok(out)
        };
        let input = open(&VERIFIER_INPUT, &self.verifier.0)?;
        let value = open(&VERIFIER_VALUE, &self.verifier.1)?;
        let hash = self.p_hash.of(&[&input[..input.len().min(self.p_salt.len())]]);
        if value.len() < hash.len() || !same(&hash, &value[..hash.len()]) {
            return Err(WRONG.into());
        }
        let mut key = open(&KEY_VALUE, &self.key)?;
        if key.len() < self.key_bits / 8 {
            return Err(DAMAGED.into());
        }
        key.truncate(self.key_bits / 8);
        Ok(key)
    }
    fn iv(&self, block: &[u8]) -> Zeroizing<Vec<u8>> {
        fit(self.hash.of(&[&self.salt, block]), 16)
    }
}

fn stream(f: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>> {
    let mut out = vec![];
    f.open_stream(name).and_then(|s| s.take(MAX + 1).read_to_end(&mut out)).map_err(|_| DAMAGED)?;
    Ok(out)
}
/// Told after opening a document that `unchecked` is about.
pub const UNCHECKED: &str = "This encrypted document has no integrity check, so Wordpad++ can't tell whether someone changed it. If you didn't expect that, ask whoever sent it. Saving it adds the check.";
/// Whether an encrypted Office document lacks the part that shows it wasn't
/// changed. Anyone can take that out without the password.
pub fn unchecked(path: &std::path::Path) -> bool {
    let info = || -> Option<Vec<u8>> {
        let mut info = vec![];
        cfb::open(path).ok()?.open_stream("/EncryptionInfo").ok()?.take(1 << 20).read_to_end(&mut info).ok()?;
        Some(info)
    };
    info().is_some_and(|i| i.starts_with(&[4, 0, 4, 0]) && Agile::parse(&String::from_utf8_lossy(i.get(8..).unwrap_or_default())).is_ok_and(|a| a.hmac.0.is_empty()))
}
fn office_unlock(data: &[u8], password: &Password) -> Result<Vec<u8>> {
    let mut file = cfb::CompoundFile::open(Cursor::new(data)).map_err(|_| DAMAGED)?;
    let info = stream(&mut file, "/EncryptionInfo")?;
    let package = stream(&mut file, "/EncryptedPackage")?;
    if info.len() < 8 || package.len() < 8 {
        return Err(DAMAGED.into());
    }
    let size = u64::from_le_bytes(package[..8].try_into().unwrap());
    let mut body = package[8..].to_vec();
    if size > body.len() as u64 {
        return Err(DAMAGED.into());
    }
    body.truncate(body.len() / 16 * 16);
    match (u16::from_le_bytes([info[0], info[1]]), u16::from_le_bytes([info[2], info[3]])) {
        (4, 4) => {
            let agile = Agile::parse(std::str::from_utf8(&info[8..]).map_err(|_| DAMAGED)?)?;
            let key = agile.unlock(password.text())?;
            let aes = Aes::new(&key)?;
            if !agile.hmac.0.is_empty() {
                let (mut k, mut v) = agile.hmac.clone();
                aes.cbc_decrypt(&agile.iv(&HMAC_KEY), &mut k);
                aes.cbc_decrypt(&agile.iv(&HMAC_VALUE), &mut v);
                let size = agile.hash.of(&[]).len();
                if k.len() < size || v.len() < size || !same(&agile.hash.hmac(&k[..size], &package), &v[..size]) {
                    return Err(DAMAGED.into());
                }
            }
            for (i, part) in body.chunks_mut(SEGMENT).enumerate() {
                aes.cbc_decrypt(&agile.iv(&(i as u32).to_le_bytes()), part);
            }
        }
        (2..=4, 2) => {
            let aes = standard_key(&info, password.text())?;
            for block in body.chunks_exact_mut(16) {
                aes.decrypt(block);
            }
        }
        _ => return Err(UNKNOWN.into()),
    }
    body.truncate(size as usize);
    if !body.starts_with(b"PK") {
        return Err(DAMAGED.into());
    }
    Ok(body)
}
/// The key of Office 2007's standard encryption, once the password proves
/// right.
fn standard_key(info: &[u8], password: &str) -> Result<Aes> {
    let word = |at: usize| info.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let header = word(8).ok_or(DAMAGED)? as usize;
    let (cipher, bits) = (word(20).ok_or(DAMAGED)?, word(28).ok_or(DAMAGED)? as usize);
    if !matches!((cipher, bits), (0x660e, 128) | (0x660f, 192) | (0x6610, 256)) {
        return Err(UNKNOWN.into());
    }
    let v = info.get(12usize.checked_add(header).ok_or(DAMAGED)?..).filter(|v| v.len() >= 72).ok_or(DAMAGED)?;
    let (salt, mut verifier, mut value) = (&v[4..20], v[20..36].to_vec(), v[40..72].to_vec());
    let spun = Hash::Sha1.spun(password, salt, 50_000);
    let last = Hash::Sha1.of(&[&spun, &0u32.to_le_bytes()]);
    let mut key = Zeroizing::new(vec![]);
    for pad in [0x36u8, 0x5c] {
        let mut block = [pad; 64];
        block.iter_mut().zip(&last).for_each(|(b, l)| *b ^= l);
        key.extend(Hash::Sha1.of(&[&block]));
    }
    key.truncate(bits / 8);
    let aes = Aes::new(&key)?;
    aes.decrypt(&mut verifier);
    value.chunks_exact_mut(16).for_each(|b| aes.decrypt(b));
    if same(&Hash::Sha1.of(&[&verifier]), &value[..20]) {
        Ok(aes)
    } else {
        Err(WRONG.into())
    }
}

const ROUNDS: u32 = 100_000;
/// The EncryptionInfo of a document encrypted with `key`: the key and a
/// check of the password, under the password hashed with `p_salt`.
fn agile_info(key: &[u8], salt: &[u8; 16], integrity: &str, p_salt: &[u8; 16], spun: &[u8]) -> Result<Vec<u8>> {
    let hash = Hash::Sha512;
    let seal = |block: &[u8], data: &[u8]| -> Result<String> {
        let mut out = Zeroizing::new(data.to_vec());
        Aes::new(&fit(hash.of(&[spun, block]), key.len()))?.cbc_encrypt(p_salt, &mut out);
        Ok(b64(&out))
    };
    let verifier: [u8; 16] = random()?;
    let settings = format!(
        "saltSize=\"16\" blockSize=\"16\" keyBits=\"{}\" hashSize=\"64\" cipherAlgorithm=\"AES\" cipherChaining=\"ChainingModeCBC\" hashAlgorithm=\"SHA512\"",
        key.len() * 8
    );
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<encryption xmlns=\"http://schemas.microsoft.com/office/2006/encryption\" xmlns:p=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\" xmlns:c=\"http://schemas.microsoft.com/office/2006/keyEncryptor/certificate\"><keyData {settings} saltValue=\"{}\"/>{integrity}<keyEncryptors><keyEncryptor uri=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\"><p:encryptedKey spinCount=\"{ROUNDS}\" {settings} saltValue=\"{}\" encryptedVerifierHashInput=\"{}\" encryptedVerifierHashValue=\"{}\" encryptedKeyValue=\"{}\"/></keyEncryptor></keyEncryptors></encryption>",
        b64(salt),
        b64(p_salt),
        seal(&VERIFIER_INPUT, &verifier)?,
        seal(&VERIFIER_VALUE, &hash.of(&[&verifier]))?,
        seal(&KEY_VALUE, key)?,
    );
    Ok([&[4, 0, 4, 0, 0x40, 0, 0, 0], xml.as_bytes()].concat())
}

fn office_lock(plain: &[u8], password: &Password) -> Result<Vec<u8>> {
    let (salt, p_salt): ([u8; 16], [u8; 16]) = (random()?, random()?);
    let key: Key = Zeroizing::new(random()?);
    let hash = Hash::Sha512;
    let aes = Aes::new(&*key)?;
    let iv = |block: &[u8]| fit(hash.of(&[&salt, block]), 16);
    // The document in segments of 4096 bytes, after its length.
    let mut package = (plain.len() as u64).to_le_bytes().to_vec();
    package.extend_from_slice(plain);
    package.resize(8 + plain.len().div_ceil(16) * 16, 0);
    for (i, part) in package[8..].chunks_mut(SEGMENT).enumerate() {
        aes.cbc_encrypt(&iv(&(i as u32).to_le_bytes()), part);
    }
    // An HMAC tells when the file was changed.
    let hmac_key: [u8; 64] = random()?;
    let mut hmac = (hmac_key.to_vec(), hash.hmac(&hmac_key, &package));
    aes.cbc_encrypt(&iv(&HMAC_KEY), &mut hmac.0);
    aes.cbc_encrypt(&iv(&HMAC_VALUE), &mut hmac.1);
    let integrity = format!("<dataIntegrity encryptedHmacKey=\"{}\" encryptedHmacValue=\"{}\"/>", b64(&hmac.0), b64(&hmac.1));
    let info = agile_info(&key[..], &salt, &integrity, &p_salt, &hash.spun(password.text(), &p_salt, ROUNDS))?;
    // [MS-OFFCRYPTO] 2.1: streams that say how the package is encrypted.
    let wide = |s: &str| {
        let mut b = ((s.len() * 2) as u32).to_le_bytes().to_vec();
        b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        b.resize(b.len().div_ceil(4) * 4, 0);
        b
    };
    let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let versions = words(&[1, 1, 1]);
    let map = [wide("EncryptedPackage"), wide("StrongEncryptionDataSpace")].concat();
    let transform = wide("{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
    const SPACES: &str = "/\u{6}DataSpaces";
    let streams = [
        (format!("{SPACES}/Version"), [wide("Microsoft.Container.DataSpaces"), versions.clone()].concat()),
        (format!("{SPACES}/DataSpaceMap"), [words(&[8, 1, map.len() as u32 + 12, 1, 0]), map].concat()),
        (format!("{SPACES}/DataSpaceInfo/StrongEncryptionDataSpace"), [words(&[8, 1]), wide("StrongEncryptionTransform")].concat()),
        (
            format!("{SPACES}/TransformInfo/StrongEncryptionTransform/\u{6}Primary"),
            [words(&[transform.len() as u32 + 8, 1]), transform, wide("Microsoft.Container.EncryptionTransform"), versions, words(&[0, 0, 0, 4])].concat(),
        ),
        ("/EncryptionInfo".into(), info),
        ("/EncryptedPackage".into(), package),
    ];
    let mut out = cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(vec![])).map_err(e)?;
    for dir in ["", "/DataSpaceInfo", "/TransformInfo", "/TransformInfo/StrongEncryptionTransform"] {
        out.create_storage(format!("{SPACES}{dir}")).map_err(e)?;
    }
    for (name, bytes) in streams {
        out.create_stream(name).and_then(|mut s| s.write_all(&bytes)).map_err(e)?;
    }
    out.flush().map_err(e)?;
    Ok(out.into_inner().into_inner())
}

// ----- OneNote ------------------------------------------------------------------

const NOTE_HEADER: [u8; 8] = 0xFB6B_A385_DAD1_A067_u64.to_le_bytes();
const NOTE_FOOTER: [u8; 8] = 0x2649_294F_8E19_8B3C_u64.to_le_bytes();
const FILE_FOOTER: [u8; 16] = [0x22, 0xa7, 0xfb, 0x71, 0x79, 0x0f, 0x0b, 0x4a, 0xbb, 0x13, 0x89, 0x92, 0x56, 0x42, 0x6b, 0x24];

/// The key of one protected section, which encrypts its property sets and
/// files. [MS-ONESTORE] 2.5.19 names the block that holds it; how the data
/// itself is laid out was worked out from sections OneNote wrote.
pub struct Note {
    aes: Aes,
    salt: Vec<u8>,
    hash: Hash,
    /// The block the section's key nodes point to.
    pub block: Vec<u8>,
}
impl Note {
    pub fn new(password: &Password) -> Result<Self> {
        Self::sized(password, 32)
    }
    fn sized(password: &Password, bytes: usize) -> Result<Self> {
        let (p_salt, spun) = {
            let mut slot = password.0.spun.lock().map_err(|_| "Encryption stopped unexpectedly.")?;
            if slot.is_none() {
                let salt = random()?;
                *slot = Some((salt, Hash::Sha512.spun(password.text(), &salt, ROUNDS)));
            }
            slot.clone().unwrap()
        };
        let whole: Key = Zeroizing::new(random()?);
        let key = &whole[..bytes];
        let salt: [u8; 16] = random()?;
        let info = agile_info(key, &salt, "", &p_salt, &spun)?;
        let sizes = [3, info.len() as u32 + 16, 16, info.len() as u32];
        let mut block = NOTE_HEADER.to_vec();
        sizes.iter().for_each(|n| block.extend(n.to_le_bytes()));
        block.extend(info);
        block.extend(NOTE_FOOTER);
        block.resize(block.len().div_ceil(8) * 8, 0);
        Ok(Self { aes: Aes::new(key)?, salt: salt.to_vec(), hash: Hash::Sha512, block })
    }
    fn open(block: &[u8], password: &Password) -> Result<Self> {
        let word = |at: usize| block.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or(DAMAGED);
        if !block.starts_with(&NOTE_HEADER) {
            return Err(DAMAGED.into());
        }
        let start = word(16)? + 8;
        let info = start.checked_add(word(20)?).and_then(|end| block.get(start..end)).filter(|i| i.len() > 8).ok_or(DAMAGED)?;
        if info[..4] != [4, 0, 4, 0] {
            return Err(UNKNOWN.into());
        }
        let agile = Agile::parse(std::str::from_utf8(&info[8..]).map_err(|_| DAMAGED)?)?;
        let key = agile.unlock(password.text())?;
        Ok(Self { aes: Aes::new(&key)?, salt: agile.salt, hash: agile.hash, block: vec![] })
    }
    /// A stored property set, encrypted. The `clear` first bytes, its
    /// references to other objects, stay readable. Then come the length, a
    /// random initialization vector, and encrypted: the number of random
    /// bytes at the end, the properties, and those bytes.
    pub fn seal_set(&self, set: &[u8], clear: usize) -> Result<Vec<u8>> {
        let body = &set[clear..];
        let pad = (16 - (body.len() + 2) % 16) % 16;
        let mut data = (pad as u16).to_le_bytes().to_vec();
        data.extend(body);
        data.extend(&random::<16>()?[..pad]);
        let iv: [u8; 16] = random()?;
        self.aes.cbc_encrypt(&iv, &mut data);
        let mut out = set[..clear].to_vec();
        out.extend((data.len() as u32 + 16).to_le_bytes());
        out.extend(iv);
        out.extend(data);
        out.resize(out.len().div_ceil(8) * 8, 0);
        Ok(out)
    }
    /// The opposite, in place. What is left over becomes zeros.
    fn open_set(&self, set: &mut [u8]) -> Option<()> {
        let word = |at: usize| Some(u32::from_le_bytes(set.get(at..at + 4)?.try_into().ok()?));
        let mut at = 0;
        // Object IDs, then object space IDs and context IDs if there are any.
        loop {
            let head = word(at)?;
            at += 4 + 4 * (head & 0xff_ffff) as usize;
            let more = if at == 4 + 4 * (word(0)? & 0xff_ffff) as usize { head >> 31 == 0 } else { head >> 30 & 1 == 1 };
            if !more {
                break;
            }
        }
        let len = word(at)? as usize;
        let sealed = set.get(at + 4..(at + 4).checked_add(len)?)?;
        if len < 32 || len % 16 != 0 {
            return None;
        }
        let mut data = Zeroizing::new(sealed[16..].to_vec());
        self.aes.cbc_decrypt(&sealed[..16], &mut data);
        let pad = u16::from_le_bytes([data[0], data[1]]) as usize;
        let body = data.get(2..data.len().checked_sub(pad)?)?;
        set[at..].fill(0);
        set[at..at + body.len()].copy_from_slice(body);
        Some(())
    }
    /// A picture or attached file: its length, contents and random bytes, in
    /// segments as in a DOCX.
    pub fn seal_file(&self, file: &[u8]) -> Result<Vec<u8>> {
        let mut data = (file.len() as u64).to_le_bytes().to_vec();
        data.extend(file);
        let pad = (16 - data.len() % 16) % 16;
        data.extend(&random::<16>()?[..pad]);
        for (i, part) in data.chunks_mut(SEGMENT).enumerate() {
            self.aes.cbc_encrypt(&self.iv(i), part);
        }
        Ok(data)
    }
    fn open_file(&self, data: &mut [u8]) -> Option<usize> {
        if data.len() < 16 || data.len() % 16 != 0 {
            return None;
        }
        for (i, part) in data.chunks_mut(SEGMENT).enumerate() {
            self.aes.cbc_decrypt(&self.iv(i), part);
        }
        let len = u64::from_le_bytes(data[..8].try_into().ok()?) as usize;
        (len <= data.len() - 8).then_some(len)
    }
    fn iv(&self, segment: usize) -> Zeroizing<Vec<u8>> {
        fit(self.hash.of(&[&self.salt, &(segment as u32).to_le_bytes()]), 16)
    }
}

/// Whether a OneNote section may be protected: it holds the start of a key
/// block. `note_unlock` then looks for the key where it belongs.
pub fn is_note_locked(mut file: impl Read) -> bool {
    let mut buf = vec![0; 1 << 20];
    let mut kept = 0;
    loop {
        let n = match file.read(&mut buf[kept..]) {
            Ok(0) | Err(_) => return false,
            Ok(n) => kept + n,
        };
        if buf[..n].windows(8).any(|w| w == NOTE_HEADER) {
            return true;
        }
        kept = n.min(7);
        buf.copy_within(n - kept..n, 0);
    }
}

/// A protected section as it would be without protection. The references in
/// the file keep their place, so everything is decrypted where it is.
pub fn note_unlock(data: Vec<u8>, password: Option<&Password>) -> Result<Vec<u8>> {
    unlock_note(data, password, true)
}
/// The same, leaving the nodes that refer to the key.
pub fn note_unlock_in_place(data: Vec<u8>, password: Option<&Password>) -> Result<Vec<u8>> {
    unlock_note(data, password, false)
}
fn unlock_note(mut data: Vec<u8>, password: Option<&Password>, hide: bool) -> Result<Vec<u8>> {
    let mut found = vec![];
    Lists::new(&data).and_then(|l| encrypted(&l, l.root()?, 0, &mut found)).ok_or(DAMAGED)?;
    if !found.iter().any(|f| f.0 == 0x07c) {
        return Ok(data);
    }
    let Some(password) = password else { return Err(LOCKED.into()) };
    let mut keys: Vec<(Vec<u8>, Note)> = vec![];
    for &(id, start, end, _) in &found {
        if id == 0x07c && !keys.iter().any(|k| k.0 == data[start..end]) {
            keys.push((data[start..end].to_vec(), Note::open(&data[start..end], password)?));
        }
    }
    // Every revision of an object space uses the key its first one names;
    // OneNote gives all spaces of a section the same one.
    let mut key = 0;
    for (id, start, end, node) in found {
        if id == 0x07c {
            key = keys.iter().position(|k| k.0 == data[start..end]).unwrap_or(key);
            // An empty list of reference counts takes the key's place.
            if hide {
                data[node] = 0x84;
                data[start..end].fill(0);
            }
            continue;
        }
        let note = &keys[key].1;
        let blob = &mut data[start..end];
        let done = if id == 0x094 {
            open_stored(note, blob)
        } else {
            note.open_set(blob)
        };
        done.ok_or(DAMAGED)?;
    }
    Ok(data)
}
/// A FileDataStoreObject: header, length, 12 unused bytes, data, footer.
fn open_stored(note: &Note, blob: &mut [u8]) -> Option<()> {
    let len = u64_at(blob, 16)? as usize;
    let end = len.checked_add(36)?;
    let plain = note.open_file(blob.get_mut(36..end)?)?;
    blob.copy_within(44..44 + plain, 36);
    blob[16..24].copy_from_slice(&(plain as u64).to_le_bytes());
    let foot = (36 + plain).div_ceil(8) * 8;
    blob[36 + plain..].fill(0);
    blob.get_mut(foot..foot + 16)?.copy_from_slice(&FILE_FOOTER);
    Some(())
}
pub fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
pub fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// A file node: where it is, its ID, and what it refers to.
pub struct FileNode {
    pub id: u32,
    pub at: usize,
    /// 1: refers to data, 2: to another list.
    pub kind: u32,
    /// Offset and length; None for a nil reference.
    pub target: Option<(usize, usize)>,
    /// What follows the reference.
    pub body: std::ops::Range<usize>,
}
/// Reads a section's file node lists ([MS-ONESTORE] 2.4).
pub struct Lists<'a> {
    data: &'a [u8],
    /// Nodes per list, from the transaction log.
    counts: std::collections::HashMap<u32, u32>,
}
impl<'a> Lists<'a> {
    pub fn new(data: &'a [u8]) -> Option<Self> {
        let mut counts = std::collections::HashMap::new();
        let mut left = u32_at(data, 96)?;
        let (mut at, mut size) = (u64_at(data, 160)?, u32_at(data, 168)? as usize);
        let mut fragments = 0;
        while left > 0 && at != 0 && at != u64::MAX {
            fragments += 1;
            if fragments > 1 << 20 || size < 12 {
                return None;
            }
            let entries = (size - 12) / 8;
            for i in 0..entries {
                let list = u32_at(data, at as usize + i * 8)?;
                match list {
                    0 => {}
                    1 => left -= 1,
                    _ => {
                        counts.insert(list, u32_at(data, at as usize + i * 8 + 4)?);
                    }
                }
                if left == 0 {
                    break;
                }
            }
            let next = at as usize + entries * 8;
            (at, size) = (u64_at(data, next)?, u32_at(data, next + 8)? as usize);
        }
        Some(Self { data, counts })
    }
    pub fn root(&self) -> Option<(usize, usize)> {
        Some((u64_at(self.data, 172)? as usize, u32_at(self.data, 180)? as usize))
    }
    /// The nodes of the list starting at `first`.
    pub fn nodes(&self, first: (usize, usize)) -> Option<Vec<FileNode>> {
        let d = self.data;
        let (mut at, mut size) = first;
        let mut left = self.counts.get(&u32_at(d, at.checked_add(8)?)?).copied().unwrap_or(u32::MAX);
        let mut seen = std::collections::HashSet::new();
        let mut out = vec![];
        while left > 0 {
            // A list that loops back is damaged.
            if u64_at(d, at)? != 0xA456_7AB1_F5F7_F4C4 || size < 36 || !seen.insert(at) {
                return None;
            }
            let end = at.checked_add(size - 20)?;
            let mut p = at + 16;
            while p + 4 <= end && left > 0 {
                let head = u32_at(d, p)?;
                let (id, len, kind) = (head & 0x3ff, (head >> 10 & 0x1fff) as usize, head >> 27 & 15);
                if id == 0 || id == 0x0ff || len < 4 {
                    break;
                }
                left -= 1;
                let mut target = None;
                let mut body = p + 4;
                if matches!(kind, 1 | 2) {
                    let (stp, cb, after) = reference(d, p + 4, head >> 23 & 3, head >> 25 & 3)?;
                    body = after;
                    if stp != u64::MAX && cb > 0 {
                        d.get(stp as usize..(stp as usize).checked_add(cb as usize)?)?;
                        target = Some((stp as usize, cb as usize));
                    }
                }
                d.get(body..p + len)?;
                out.push(FileNode { id, at: p, kind, target, body: body..p + len });
                p += len;
            }
            let next = at + size - 20;
            let (stp, cb) = (u64_at(d, next)?, u32_at(d, next + 8)?);
            if stp == u64::MAX || cb == 0 {
                break;
            }
            (at, size) = (stp as usize, cb as usize);
        }
        Some(out)
    }
}
/// Whether a node's data is a property set.
pub fn is_set(id: u32) -> bool {
    matches!(id, 0x0a4 | 0x0a5 | 0x0c4 | 0x0c5 | 0x02d | 0x02e | 0x041 | 0x042)
}
/// The key blocks, property sets and stored files of a section, in order.
fn encrypted(lists: &Lists, first: (usize, usize), depth: usize, out: &mut Vec<(u32, usize, usize, usize)>) -> Option<()> {
    if depth > 8 {
        return None;
    }
    for n in lists.nodes(first)? {
        match n.target {
            Some(t) if n.kind == 2 => encrypted(lists, t, depth + 1, out)?,
            Some((at, len)) if is_set(n.id) || matches!(n.id, 0x07c | 0x094) => out.push((n.id, at, at + len, n.at)),
            _ => {}
        }
    }
    Some(())
}
/// A file node's reference, which may be compressed (multiples of 8).
fn reference(d: &[u8], at: usize, stp: u32, cb: u32) -> Option<(u64, u64, usize)> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?) as u64);
    let far = |v: u64, none: u64, times: u64| if v == none { u64::MAX } else { v * times };
    let (start, at) = match stp {
        0 => (u64_at(d, at)?, at + 8),
        1 => (far(u32_at(d, at)? as u64, u32::MAX as u64, 1), at + 4),
        2 => (far(u16_at(at)?, u16::MAX as u64, 8), at + 2),
        _ => (far(u32_at(d, at)? as u64, u32::MAX as u64, 8), at + 4),
    };
    let size = match cb {
        0 => (u32_at(d, at)? as u64, at + 4),
        1 => (u64_at(d, at)?, at + 8),
        2 => (*d.get(at)? as u64 * 8, at + 1),
        _ => (u16_at(at)? * 8, at + 2),
    };
    Some((start, size.0, size.1))
}

// ----- PDF ------------------------------------------------------------------

/// Encrypts the streams of a PDF as it is written.
pub struct Pdf {
    aes: Aes,
    /// The /Encrypt dictionary and the file's /ID.
    pub dictionary: String,
    pub id: String,
}
/// Hash 2.B of ISO 32000-2, which PDF 2.0 readers use.
fn pdf_hash(password: &[u8], salt: &[u8], user: &[u8]) -> Key {
    let mut k = Zeroizing::new(Hash::Sha256.of(&[password, salt, user]));
    let mut round = 0;
    loop {
        let one = [password, &k, user].concat();
        let mut block = Zeroizing::new(one.repeat(64));
        Aes::new(&k[..16]).ok().unwrap().cbc_encrypt(&k[16..32], &mut block);
        let last = *block.last().unwrap() as usize;
        let hash = [Hash::Sha256, Hash::Sha384, Hash::Sha512][block[..16].iter().map(|b| *b as usize).sum::<usize>() % 3];
        *k = hash.of(&[&block]);
        round += 1;
        if round >= 64 && last + 32 <= round {
            break;
        }
    }
    Zeroizing::new(k[..32].try_into().unwrap())
}
impl Pdf {
    pub fn new(password: &Password) -> Result<Self> {
        let text = password.text().as_bytes();
        let text = &text[..text.len().min(127)];
        let key: Key = Zeroizing::new(random()?);
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02X}")).collect::<String>();
        // The key under the user password, then under the owner password
        // (the same one, so it opens the file with every right).
        let seal = |user: &[u8]| -> Result<(Vec<u8>, Vec<u8>)> {
            let salts: [u8; 16] = random()?;
            let check = [&pdf_hash(text, &salts[..8], user)[..], &salts].concat();
            let mut sealed = key.to_vec();
            Aes::new(&*pdf_hash(text, &salts[8..], user))?.cbc_encrypt(&[0; 16], &mut sealed);
            Ok((check, sealed))
        };
        let (u, ue) = seal(b"")?;
        let (o, oe) = seal(&u)?;
        let aes = Aes::new(&*key)?;
        let mut perms = [0xfc, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, b'T', b'a', b'd', b'b', 0, 0, 0, 0];
        perms[12..].copy_from_slice(&random::<4>()?);
        aes.encrypt(&mut perms);
        let id = hex(&random::<16>()?);
        Ok(Pdf {
            dictionary: format!(
                "<< /Filter /Standard /V 5 /R 6 /Length 256 /P -4 /EncryptMetadata true /CF << /StdCF << /Type /CryptFilter /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> >> /StmF /StdCF /StrF /StdCF /U <{}> /UE <{}> /O <{}> /OE <{}> /Perms <{}> >>",
                hex(&u), hex(&ue), hex(&o), hex(&oe), hex(&perms)
            ),
            id: format!("[<{id}> <{id}>]"),
            aes,
        })
    }
    /// A stream's data, encrypted.
    pub fn stream(&self, data: &[u8]) -> Result<Vec<u8>> {
        let iv: [u8; 16] = random()?;
        let mut body = data.to_vec();
        let pad = 16 - data.len() % 16;
        body.resize(data.len() + pad, pad as u8);
        self.aes.cbc_encrypt(&iv, &mut body);
        Ok([&iv[..], &body].concat())
    }
}

/// Encrypts and decrypts the parts of an existing PDF, in the way it has.
#[derive(Clone)]
pub struct PdfKey {
    key: Zeroizing<Vec<u8>>,
    streams: PdfWay,
    strings: PdfWay,
    /// What its author allows, unless it was opened with the owner's password.
    pub rights: Option<i64>,
    /// Whether what the file says about itself is encrypted too.
    pub metadata: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum PdfWay {
    Plain,
    Rc4,
    Aes128,
    Aes256,
}
fn md5(parts: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    let mut hash = <md5::Md5 as md5::Digest>::new();
    parts.iter().for_each(|p| md5::Digest::update(&mut hash, p));
    Zeroizing::new(md5::Digest::finalize(hash).to_vec())
}
fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|b| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[i as usize]);
            s.swap(i as usize, j as usize);
            b ^ s[s[i as usize].wrapping_add(s[j as usize]) as usize]
        })
        .collect()
}
/// What a short password is filled up with.
const PDF_PAD: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08, 0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe,
    0x64, 0x53, 0x69, 0x7a,
];
impl PdfKey {
    /// Opens a PDF with its /Encrypt dictionary and the first part of its /ID.
    /// Many files need no password, just to be read.
    pub fn open(how: &crate::pdf::object::Dict, id: &[u8], password: Option<&Password>) -> Result<Self> {
        let int = |key: &str| how.get(key).int();
        let (v, r) = (int("V").unwrap_or(0), int("R").unwrap_or(0));
        if how.get("Filter").as_name() != "Standard" || !matches!((v, r), (1 | 2, 2 | 3) | (4, 4) | (5, 5 | 6)) {
            return Err(UNKNOWN.into());
        }
        let way = |key: &str| {
            Ok(match v {
                1 | 2 => PdfWay::Rc4,
                _ => match (how.get(key).as_name(), how.get("CF").dict().get(how.get(key).as_name()).dict().get("CFM").as_name()) {
                    ("Identity" | "", _) => PdfWay::Plain,
                    (_, "V2") => PdfWay::Rc4,
                    (_, "AESV2") => PdfWay::Aes128,
                    (_, "AESV3") if v == 5 => PdfWay::Aes256,
                    _ => return Err(UNKNOWN.to_owned()),
                },
            })
        };
        let (streams, strings) = (way("StmF")?, way("StrF")?);
        let given = password.map_or("", Password::text);
        let mut key = None;
        for text in [given, ""] {
            key = key.or_else(|| if v == 5 { Self::newer(how, r, text) } else { Self::older(how, v, r, id, text) });
        }
        match key {
            Some((key, owner)) => Ok(Self { key, streams, strings, rights: int("P").filter(|_| !owner), metadata: *how.get("EncryptMetadata") != crate::pdf::object::Obj::Bool(false) }),
            None => Err(if password.is_some() { WRONG } else { LOCKED }.into()),
        }
    }
    /// Algorithms 2, 6 and 7 of ISO 32000-1.
    fn older(how: &crate::pdf::object::Dict, v: i64, r: i64, id: &[u8], text: &str) -> Option<(Zeroizing<Vec<u8>>, bool)> {
        let size = if v == 1 { 5 } else { (how.get("Length").int().unwrap_or(if v == 4 { 128 } else { 40 }).clamp(40, 128) / 8) as usize };
        let (o, u) = (how.get("O").bytes().get(..32)?, how.get("U").bytes().get(..16)?);
        let pad = |p: &[u8]| -> Zeroizing<Vec<u8>> { Zeroizing::new(p.iter().chain(&PDF_PAD).take(32).copied().collect()) };
        let latin: Zeroizing<Vec<u8>> = Zeroizing::new(text.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect());
        let again = |mut hash: Zeroizing<Vec<u8>>| {
            if r > 2 {
                for _ in 0..50 {
                    hash = md5(&[&hash[..size]]);
                }
            }
            hash.truncate(size);
            hash
        };
        let xor = |key: &[u8], n: u8| key.iter().map(|b| b ^ n).collect::<Vec<u8>>();
        let try_user = |padded: &[u8]| {
            let rights = (how.get("P").int().unwrap_or(0) as i32).to_le_bytes();
            let open = r > 3 && *how.get("EncryptMetadata") == crate::pdf::object::Obj::Bool(false);
            let key = again(md5(&[padded, o, &rights, id, if open { &[0xff; 4] } else { &[] }]));
            let check = if r == 2 {
                rc4(&key, &PDF_PAD)
            } else {
                (1..20).fold(rc4(&key, &md5(&[&PDF_PAD, id])), |d, n| rc4(&xor(&key, n), &d))
            };
            same(check.get(..16)?, u).then_some(key)
        };
        // With the owner's password, the user's can be read.
        let key = again(md5(&[&pad(&latin)]));
        let user = if r == 2 { rc4(&key, o) } else { (0..20).rev().fold(o.to_vec(), |d, n| rc4(&xor(&key, n), &d)) };
        try_user(&user).map(|k| (k, true)).or_else(|| Some((try_user(&pad(&latin))?, false)))
    }
    /// Algorithm 2.A of ISO 32000-2.
    fn newer(how: &crate::pdf::object::Dict, r: i64, text: &str) -> Option<(Zeroizing<Vec<u8>>, bool)> {
        let text = &text.as_bytes()[..text.len().min(127)];
        let (o, u) = (how.get("O").bytes().get(..48)?, how.get("U").bytes().get(..48)?);
        let hash = |salt: &[u8], user: &[u8]| if r == 5 { Zeroizing::new(Hash::Sha256.of(&[text, salt, user]).try_into().unwrap()) } else { pdf_hash(text, salt, user) };
        for (check, sealed, user) in [(o, "OE", u), (u, "UE", &[][..])] {
            if same(&hash(&check[32..40], user)[..], &check[..32]) {
                let mut key = Zeroizing::new(how.get(sealed).bytes().get(..32)?.to_vec());
                Aes::new(&*hash(&check[40..48], user)).ok()?.cbc_decrypt(&[0; 16], &mut key);
                return Some((key, sealed == "OE"));
            }
        }
        None
    }
    /// The key for one object.
    fn of(&self, (n, gen): (u32, u16), way: PdfWay) -> Zeroizing<Vec<u8>> {
        if way == PdfWay::Aes256 {
            return self.key.clone();
        }
        let salt: &[u8] = if way == PdfWay::Aes128 { b"sAlT" } else { b"" };
        let mut key = md5(&[&self.key, &n.to_le_bytes()[..3], &gen.to_le_bytes(), salt]);
        key.truncate((self.key.len() + 5).min(16));
        key
    }
    pub fn decrypt(&self, id: (u32, u16), data: &[u8], string: bool) -> Vec<u8> {
        let way = if string { self.strings } else { self.streams };
        match way {
            PdfWay::Plain => data.to_vec(),
            PdfWay::Rc4 => rc4(&self.of(id, way), data),
            _ => {
                let Some((iv, body)) = data.split_at_checked(16) else { return vec![] };
                let mut body = body[..body.len() / 16 * 16].to_vec();
                if let Ok(aes) = Aes::new(&self.of(id, way)) {
                    aes.cbc_decrypt(iv, &mut body);
                }
                let pad = body.last().map_or(0, |p| *p as usize);
                if (1..=16).contains(&pad) {
                    body.truncate(body.len() - pad);
                }
                body
            }
        }
    }
    pub fn encrypt(&self, id: (u32, u16), data: &[u8], string: bool) -> Vec<u8> {
        let way = if string { self.strings } else { self.streams };
        match way {
            PdfWay::Plain | PdfWay::Rc4 => self.decrypt(id, data, string),
            _ => {
                // Without random numbers nothing could be saved safely.
                let iv: [u8; 16] = random().expect("random numbers");
                let mut body = data.to_vec();
                let pad = 16 - data.len() % 16;
                body.resize(data.len() + pad, pad as u8);
                if let Ok(aes) = Aes::new(&self.of(id, way)) {
                    aes.cbc_encrypt(&iv, &mut body);
                }
                [&iv[..], &body].concat()
            }
        }
    }
}
