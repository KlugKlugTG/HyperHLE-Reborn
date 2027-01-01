/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Passwords never leave the device. The server gets a key that is made from
//! one, with Argon2id, and stores only a digest of that.
//! <https://www.rfc-editor.org/rfc/rfc9106>

use super::sync::{self, Error};
use argon2::{Algorithm, Argon2, Params, Version};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

/// The server says how much work it wants. A false one must not get a key that
/// is easy to guess the password from, and not use up the device's memory.
fn parameters(kdf: &Value) -> Option<Params> {
    let number = |name: &str| u32::try_from(kdf[name].as_u64()?).ok();
    let (memory, passes) = (number("memory")?, number("passes")?);
    let is_known = kdf["name"] == "argon2id" && number("lanes")? == 1 && number("length")? == 32;
    let is_sane = (19_456..=262_144).contains(&memory) && (2..=10).contains(&passes);
    if !is_known || !is_sane {
        return None;
    }
    Params::new(memory, passes, 1, Some(32)).ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn from_hex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

fn derive(password: &str, salt: &str, kdf: &Value) -> Result<String, Error> {
    let malformed = || Error::refused("The server's answer is malformed");
    let salt = from_hex(salt).ok_or_else(malformed)?;
    let parameters = parameters(kdf).ok_or_else(malformed)?;
    // The same letters can be typed in several ways.
    let password: String = password.nfkc().collect();
    let mut key = [0; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, parameters)
        .hash_password_into(password.as_bytes(), &salt, &mut key)
        .map_err(|_| malformed())?;
    Ok(hex(&key))
}

/// Computes the key for signing in.
pub(super) fn key_for(user_name: &str, password: &str) -> Result<String, Error> {
    let body = json!({ "username": user_name });
    let answer = sync::ask_openly("POST", "/v1/auth/salt", body)?;
    derive(
        password,
        answer["salt"].as_str().unwrap_or_default(),
        &answer["kdf"],
    )
}

/// Makes a salt and a key for a new password.
pub(super) fn new_key(password: &str) -> Result<(String, String), Error> {
    let mut salt = [0; 16];
    getrandom::getrandom(&mut salt).map_err(|error| Error::refused(&error.to_string()))?;
    let salt = hex(&salt);
    let body = json!({ "username": "-" });
    let kdf = sync::ask_openly("POST", "/v1/auth/salt", body)?["kdf"].clone();
    let key = derive(password, &salt, &kdf)?;
    Ok((salt, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_the_same_everywhere() {
        let kdf = json!({
            "name": "argon2id", "memory": 19456, "passes": 2, "lanes": 1, "length": 32
        });
        let salt = "000102030405060708090a0b0c0d0e0f";
        // From Python's argon2-cffi, with the same parameters.
        let expected = "d00b90c40f918cf889780d7d3a9ec3c2b1719df87dc5e4d4d93ea6163db04e17";
        assert_eq!(derive("correct horse", salt, &kdf).unwrap(), expected);
        assert_eq!(
            derive("ﬁve\u{e9}", salt, &kdf).unwrap(),
            derive("fivee\u{301}", salt, &kdf).unwrap()
        );
        for (name, value) in [
            ("memory", 8),
            ("memory", 1 << 30),
            ("passes", 1),
            ("length", 4),
        ] {
            let mut weak = kdf.clone();
            weak[name] = value.into();
            assert!(derive("x", salt, &weak).is_err(), "{name}");
        }
        assert!(derive("x", "zz", &kdf).is_err());
    }
}
