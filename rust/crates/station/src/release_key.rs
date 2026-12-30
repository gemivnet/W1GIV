//! The public half of the key that signs every release's SHA256SUMS (scripts/sign-sums.mjs; the private half is the
//! RELEASE_SIGNING_KEY Actions secret). An update is installed only when SHA256SUMS.sig verifies against it, so a
//! release file changed afterwards is refused. It is no guard against somebody who can merge to main: a merge is built
//! and signed by release.yml like any other.
//! Changing the key: ship a release with the new public key here, signed with the old key, before signing with the new.
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};

pub const RELEASE_PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMCowBQYDK2VwAyEAX0D1c6i98KBA4BaHXkT+t2XVK1b8tw5MdC1hAHPf+0M=\n-----END PUBLIC KEY-----";

/// The DER prefix of an Ed25519 SubjectPublicKeyInfo: the 32 key bytes follow.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The raw Ed25519 key of a PEM `PUBLIC KEY` block, or None when it is not one.
pub fn parse_public_key(pem: &str) -> Option<VerifyingKey> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("-----"))
        .collect();
    let der = STANDARD.decode(body).ok()?;
    if der.len() != 44 || der[..12] != SPKI_PREFIX {
        return None;
    }
    VerifyingKey::from_bytes(der[12..].try_into().ok()?).ok()
}

/// A PEM public key for raw Ed25519 key bytes (tests make their own keys).
pub fn public_key_pem(raw: &[u8; 32]) -> String {
    let mut der = SPKI_PREFIX.to_vec();
    der.extend_from_slice(raw);
    format!(
        "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
        STANDARD.encode(der)
    )
}

/// True when `sig_base64` is a valid signature of `data` by the release key (or by `key`, for tests).
pub fn release_signed(data: &[u8], sig_base64: &str, key: &str) -> bool {
    let Some(vk) = parse_public_key(key) else {
        return false;
    };
    let Ok(sig) = STANDARD.decode(sig_base64.trim()) else {
        return false;
    };
    let Ok(sig) = Signature::from_slice(&sig) else {
        return false;
    };
    vk.verify(data, &sig).is_ok()
}
