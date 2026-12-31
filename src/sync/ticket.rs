//! Deterministic, invitation-only DTLS certificate for the metadata channel.
//! Both holders can derive it. It is never a persistent identity or a key
//! for Syncthing, and the permanent desktop private key stays on the desktop.
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use sha2::Sha256;
use zeroize::Zeroizing;

pub fn temporary_key(secret: &[u8;16]) -> Option<SigningKey> {
    let hk = hkdf::Hkdf::<Sha256>::new(Some(b"Wordpad++ invitation v1"),secret);
    let mut raw = Zeroizing::new([0u8;32]);
    hk.expand(b"bootstrap DTLS only / P-256", &mut raw[..]).ok()?;
    SigningKey::from_slice(&raw[..]).ok()
}

// Kept byte-for-byte identical to the original desktop certificate format.
pub fn certificate_der(key:&SigningKey) -> Vec<u8> {
    fn part(tag: u8, inside: &[&[u8]]) -> Vec<u8> {
        let data = inside.concat();
        let mut out = vec![tag];
        match data.len() {
            n @ 0..=127 => out.push(n as u8),
            n @ 128..=255 => out.extend([0x81, n as u8]),
            n => out.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        out.extend(data);
        out
    }
    let signed_with = part(0x30, &[&[6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2]]);
    let name = part(0x30, &[&part(0x31, &[&part(0x30, &[&[6, 3, 0x55, 4, 3], &part(12, &[b"Wordpad++"])])])]);
    let public = part(0x30, &[
        &part(0x30, &[&[6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1], &[6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7]]),
        &part(3, &[&[0], key.verifying_key().to_sec1_point(false).as_bytes()]),
    ]);
    let about = part(0x30, &[&[0xa0, 3, 2, 1, 2], &[2, 1, 1], &signed_with, &name, &part(0x30, &[&part(23, &[b"260101000000Z"]), &part(23, &[b"491231235959Z"])]), &name, &public]);
    let signature: Signature = key.sign(&about);
    part(0x30, &[&about, &signed_with, &part(3, &[&[0], signature.to_der().as_bytes()])])
}
