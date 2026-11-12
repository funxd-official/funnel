//! Password-locked values for exported environments.
//!
//! `ENC[v1:<salt>:<nonce>:<ciphertext>]`: the key comes from the password
//! with Argon2id (one salt per export), each value is sealed with
//! XChaCha20-Poly1305, which also tells a wrong password or a changed value
//! apart from a real one.

use argon2::Argon2;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use funnel_application::ports::{Sealer, Unlock};
use std::collections::HashMap;

const PREFIX: &str = "ENC[v1:";

pub struct PasswordSealer;

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD_NO_PAD
}

fn key(password: &str, salt: &[u8]) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .ok()?;
    Some(out)
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    // An OS without randomness can't seal safely; this never happens on
    // macOS, Windows or Linux.
    getrandom::getrandom(&mut bytes).expect("the OS gives random bytes");
    bytes
}

impl Sealer for PasswordSealer {
    fn lock_with(&self, password: &str) -> Box<dyn Fn(&str) -> String> {
        let salt: [u8; 16] = random();
        let cipher = key(password, &salt).map(|k| XChaCha20Poly1305::new(&k.into()));
        Box::new(move |plain: &str| {
            let Some(cipher) = &cipher else {
                return String::new();
            };
            let nonce: [u8; 24] = random();
            let sealed = cipher
                .encrypt(XNonce::from_slice(&nonce), plain.as_bytes())
                .unwrap_or_default();
            format!(
                "{PREFIX}{}:{}:{}]",
                b64().encode(salt),
                b64().encode(nonce),
                b64().encode(sealed)
            )
        })
    }

    fn unlock_with(&self, password: &str) -> Unlock {
        let password = password.to_string();
        // One key per salt: an export has one salt, so this runs Argon2 once.
        let mut keys: HashMap<Vec<u8>, Option<XChaCha20Poly1305>> = HashMap::new();
        Box::new(move |token: &str| {
            let body = token.trim().strip_prefix(PREFIX)?.strip_suffix(']')?;
            let mut parts = body.split(':');
            let (salt, nonce, sealed) = (parts.next()?, parts.next()?, parts.next()?);
            if parts.next().is_some() {
                return None;
            }
            let salt = b64().decode(salt).ok()?;
            let nonce = b64().decode(nonce).ok()?;
            let sealed = b64().decode(sealed).ok()?;
            if nonce.len() != 24 {
                return None;
            }
            let cipher = keys
                .entry(salt.clone())
                .or_insert_with(|| key(&password, &salt).map(|k| XChaCha20Poly1305::new(&k.into())))
                .as_ref()?;
            let plain = cipher.decrypt(XNonce::from_slice(&nonce), sealed.as_slice()).ok()?;
            String::from_utf8(plain).ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_only_with_the_right_password() {
        let lock = PasswordSealer.lock_with("correct horse");
        let a = lock("s3cret value ✓");
        let b = lock("s3cret value ✓");
        assert!(a.starts_with("ENC[v1:") && a.ends_with(']'));
        assert_ne!(a, b, "a fresh nonce per value");
        assert!(!a.contains("s3cret"));

        let mut open = PasswordSealer.unlock_with("correct horse");
        assert_eq!(open(&a).as_deref(), Some("s3cret value ✓"));
        assert_eq!(open(&b).as_deref(), Some("s3cret value ✓"));
        assert_eq!(PasswordSealer.unlock_with("wrong")(&a), None);
        // A changed token is refused, not misread.
        let mut tampered = a.clone();
        // Always a different letter (replacing an `A` with `A` changes nothing).
        let at = tampered.len() - 3;
        let other = if &tampered[at..at + 1] == "A" { "B" } else { "A" };
        tampered.replace_range(at..at + 1, other);
        assert_eq!(open(&tampered), None);
        assert_eq!(open("ENC[v1:nonsense]"), None);
        assert_eq!(open("plain"), None);
    }

    #[test]
    fn empty_values_and_unicode_survive() {
        let lock = PasswordSealer.lock_with("pw");
        let mut open = PasswordSealer.unlock_with("pw");
        for v in ["", "a=b=c", "line\nbreak", "Üñíçødé"] {
            assert_eq!(open(&lock(v)).as_deref(), Some(v));
        }
    }
}
