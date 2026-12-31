/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! X.509 certificates and their RSA public keys. Apps check signatures of
//! their own files with these, such as the licenses of GameSalad games.
//!
//! Resources:
//! - [RFC 8017](https://www.rfc-editor.org/rfc/rfc8017) (PKCS #1)
//! - [RFC 5280](https://www.rfc-editor.org/rfc/rfc5280) (certificates)
//! - Apple's [SecRSAKey.c](https://github.com/st3fan/osx-10.9/blob/master/Security-55471/sec/Security/SecRSAKey.c)

use super::{OSStatus, ERR_SEC_PARAM, ERR_SEC_UNIMPLEMENTED};
use sha1::{Digest, Sha1};
use std::cmp::Ordering;

pub const ERR_SSL_CRYPTO: OSStatus = -9809;

const PADDING_NONE: u32 = 0;
const PADDING_PKCS1: u32 = 1;
const PADDING_OAEP: u32 = 2;

/// Apple's limit (`kMaximumRSAKeyBits`).
const MAX_KEY_BYTES: usize = 1024;

const DER_INTEGER: u8 = 0x02;
const DER_BIT_STRING: u8 = 0x03;
const DER_OBJECT_ID: u8 = 0x06;
const DER_SEQUENCE: u8 = 0x30;
const DER_SET: u8 = 0x31;
const DER_VERSION: u8 = 0xa0;

/// `rsaEncryption`, 1.2.840.113549.1.1.1
const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];

/// Take an element with a certain tag off the front of `input`, and return its
/// contents.
fn der_element<'a>(input: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    let (&[found, length], mut rest) = input.split_first_chunk::<2>()?;
    if found != tag {
        return None;
    }
    let mut size = usize::from(length);
    if length & 0x80 != 0 {
        let count = usize::from(length & 0x7f);
        if !(1..=4).contains(&count) {
            return None;
        }
        let digits = rest.get(..count)?;
        rest = &rest[count..];
        size = digits
            .iter()
            .fold(0, |size, &digit| (size << 8) | usize::from(digit));
    }
    let contents = rest.get(..size)?;
    *input = &rest[size..];
    Some(contents)
}

fn without_leading_zeros(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|&&byte| byte == 0).count();
    &bytes[zeros..]
}

/// What is needed of a certificate.
#[derive(Clone, Default)]
pub struct Certificate {
    pub data: Vec<u8>,
    pub summary: String,
    pub key: Option<PublicKey>,
}

impl Certificate {
    /// Returns [None] if it isn't a certificate in DER format.
    pub fn parse(data: &[u8]) -> Option<Certificate> {
        let mut input = data;
        let mut certificate = der_element(&mut input, DER_SEQUENCE)?;
        let mut fields = der_element(&mut certificate, DER_SEQUENCE)?;
        let _version = der_element(&mut fields, DER_VERSION);
        let _serial_number = der_element(&mut fields, DER_INTEGER)?;
        let _signature_algorithm = der_element(&mut fields, DER_SEQUENCE)?;
        let _issuer = der_element(&mut fields, DER_SEQUENCE)?;
        let _validity = der_element(&mut fields, DER_SEQUENCE)?;
        let subject = der_element(&mut fields, DER_SEQUENCE)?;
        let key_info = der_element(&mut fields, DER_SEQUENCE)?;
        Some(Certificate {
            data: data.to_vec(),
            summary: subject_summary(subject).unwrap_or_default(),
            key: PublicKey::from_key_info(key_info),
        })
    }
}

/// The common name, or else that of the organizational unit or organization.
fn subject_summary(mut subject: &[u8]) -> Option<String> {
    let mut names: [Option<String>; 3] = Default::default();
    while let Some(mut set) = der_element(&mut subject, DER_SET) {
        while let Some(mut attribute) = der_element(&mut set, DER_SEQUENCE) {
            let id = der_element(&mut attribute, DER_OBJECT_ID)?;
            let &tag = attribute.first()?;
            let value = der_element(&mut attribute, tag)?;
            let index = match id {
                [0x55, 0x04, 3] => 0,
                [0x55, 0x04, 11] => 1,
                [0x55, 0x04, 10] => 2,
                _ => continue,
            };
            names[index] = Some(String::from_utf8_lossy(value).into_owned());
        }
    }
    names.into_iter().flatten().next()
}

/// An RSA key. Both numbers are big-endian, without leading zeros.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicKey {
    modulus: Vec<u8>,
    exponent: Vec<u8>,
}

impl PublicKey {
    fn new(modulus: &[u8], exponent: &[u8]) -> Option<PublicKey> {
        let modulus = without_leading_zeros(modulus);
        let exponent = without_leading_zeros(exponent);
        // The shortest one that has room for PKCS #1 padding.
        let is_valid = (12..=MAX_KEY_BYTES).contains(&modulus.len())
            && (1..=modulus.len()).contains(&exponent.len());
        is_valid.then(|| PublicKey {
            modulus: modulus.to_vec(),
            exponent: exponent.to_vec(),
        })
    }

    fn from_key_info(mut key_info: &[u8]) -> Option<PublicKey> {
        let mut algorithm = der_element(&mut key_info, DER_SEQUENCE)?;
        if der_element(&mut algorithm, DER_OBJECT_ID)? != RSA_ENCRYPTION {
            return None;
        }
        let bits = der_element(&mut key_info, DER_BIT_STRING)?;
        // It starts with the number of unused bits.
        let mut bits = bits.strip_prefix(&[0])?;
        let mut key = der_element(&mut bits, DER_SEQUENCE)?;
        let modulus = der_element(&mut key, DER_INTEGER)?;
        let exponent = der_element(&mut key, DER_INTEGER)?;
        PublicKey::new(modulus, exponent)
    }

    pub fn block_size(&self) -> usize {
        self.modulus.len()
    }

    /// The RSA operation. Returns [None] if the number is too large. The
    /// result has the length of the modulus.
    fn crypt(&self, number: &[u8]) -> Option<Vec<u8>> {
        let number = without_leading_zeros(number);
        if number.len() > self.modulus.len() {
            return None;
        }
        let words = self.modulus.len().div_ceil(4);
        let modulus = to_words(&self.modulus, words);
        let base = to_words(number, words);
        if compare(&base, &modulus) != Ordering::Less {
            return None;
        }
        let mut result = vec![0; words];
        result[0] = 1;
        for bit in bits_from_highest(&self.exponent) {
            result = multiply(&result, &result, &modulus);
            if bit {
                result = multiply(&result, &base, &modulus);
            }
        }
        let bytes: Vec<u8> = result
            .iter()
            .rev()
            .flat_map(|word| word.to_be_bytes())
            .collect();
        Some(bytes[bytes.len() - self.modulus.len()..].to_vec())
    }

    /// `SecKeyRawVerify`
    pub fn verify(&self, padding: u32, signed: &[u8], signature: &[u8]) -> Result<(), OSStatus> {
        let digest_info = match padding {
            PADDING_NONE | PADDING_PKCS1 => signed.to_vec(),
            PADDING_OAEP => return Err(ERR_SEC_PARAM),
            _ => {
                let (prefix, size) = digest_info(padding).ok_or(ERR_SEC_UNIMPLEMENTED)?;
                if signed.len() != size {
                    return Err(ERR_SEC_PARAM);
                }
                [prefix, signed].concat()
            }
        };
        let block = self.crypt(signature).ok_or(ERR_SSL_CRYPTO)?;
        let is_same = if padding == PADDING_NONE {
            without_leading_zeros(&block) == without_leading_zeros(&digest_info)
                && digest_info.len() <= block.len()
        } else {
            unpad(&block, 1).is_some_and(|contents| contents == digest_info)
        };
        is_same.then_some(()).ok_or(ERR_SSL_CRYPTO)
    }

    /// `SecKeyEncrypt`. `random` fills a buffer with random bytes.
    pub fn encrypt(
        &self,
        padding: u32,
        text: &[u8],
        random: impl Fn(&mut [u8]),
    ) -> Result<Vec<u8>, OSStatus> {
        let size = self.block_size();
        let block = match padding {
            PADDING_NONE => text.to_vec(),
            PADDING_PKCS1 => {
                if text.len() + 11 > size {
                    return Err(ERR_SEC_PARAM);
                }
                let mut block = vec![0; size - text.len()];
                let end = block.len() - 1;
                block[1] = 2;
                random(&mut block[2..end]);
                for byte in &mut block[2..end] {
                    // As Apple does it.
                    if *byte == 0 {
                        *byte = 0xff;
                    }
                }
                block.extend_from_slice(text);
                block
            }
            PADDING_OAEP => oaep_encode(text, size, random).ok_or(ERR_SEC_PARAM)?,
            _ => return Err(ERR_SEC_PARAM),
        };
        self.crypt(&block).ok_or(ERR_SEC_PARAM)
    }

    /// `SecKeyDecrypt` with a public key.
    pub fn decrypt(&self, padding: u32, cipher_text: &[u8]) -> Result<Vec<u8>, OSStatus> {
        let block = self.crypt(cipher_text).ok_or(ERR_SSL_CRYPTO)?;
        match padding {
            PADDING_NONE => Ok(without_leading_zeros(&block).to_vec()),
            PADDING_PKCS1 => unpad(&block, 2).map(<[u8]>::to_vec).ok_or(ERR_SSL_CRYPTO),
            PADDING_OAEP => Err(ERR_SEC_PARAM),
            _ => Err(ERR_SSL_CRYPTO),
        }
    }
}

/// The start of a `DigestInfo` for one of the paddings with a hash, and the
/// size of the hash. See section 9.2 of RFC 8017. MD2 and MD5 are not
/// supported since iOS 5.
fn digest_info(padding: u32) -> Option<(&'static [u8], usize)> {
    Some(match padding {
        0x8001 => (
            b"\x30\x20\x30\x0c\x06\x08\x2a\x86\x48\x86\xf7\x0d\x02\x05\x05\x00\x04\x10",
            16,
        ),
        0x8002 => (
            b"\x30\x21\x30\x09\x06\x05\x2b\x0e\x03\x02\x1a\x05\x00\x04\x14",
            20,
        ),
        0x8003 => (
            b"\x30\x2d\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x04\x05\x00\x04\x1c",
            28,
        ),
        0x8004 => (
            b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20",
            32,
        ),
        0x8005 => (
            b"\x30\x41\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x02\x05\x00\x04\x30",
            48,
        ),
        0x8006 => (
            b"\x30\x51\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x03\x05\x00\x04\x40",
            64,
        ),
        _ => return None,
    })
}

/// Remove PKCS #1 padding of type 1 (signatures) or 2 (encryption).
fn unpad(block: &[u8], kind: u8) -> Option<&[u8]> {
    let rest = block.strip_prefix(&[0, kind])?;
    let end = rest.iter().position(|&byte| byte == 0)?;
    let (padding, contents) = rest.split_at(end);
    let is_valid = padding.len() >= 8 && (kind == 2 || padding.iter().all(|&byte| byte == 0xff));
    is_valid.then(|| &contents[1..])
}

/// EME-OAEP with SHA-1 and an empty label. See section 7.1.1 of RFC 8017.
fn oaep_encode(text: &[u8], size: usize, random: impl Fn(&mut [u8])) -> Option<Vec<u8>> {
    fn mask(target: &mut [u8], seed: &[u8]) {
        for (counter, chunk) in target.chunks_mut(20).enumerate() {
            let hash = Sha1::new()
                .chain_update(seed)
                .chain_update((counter as u32).to_be_bytes())
                .finalize();
            for (byte, mask) in chunk.iter_mut().zip(hash) {
                *byte ^= mask;
            }
        }
    }
    if text.len() + 42 > size {
        return None;
    }
    let mut data = vec![0; size - 21];
    data[..20].copy_from_slice(&Sha1::digest([]));
    let start = data.len() - text.len();
    data[start - 1] = 1;
    data[start..].copy_from_slice(text);
    let mut seed = [0; 20];
    random(&mut seed);
    mask(&mut data, &seed);
    mask(&mut seed, &data);
    Some([&[0], &seed[..], &data].concat())
}

/// Little-endian words of a big-endian number, which must fit.
fn to_words(bytes: &[u8], count: usize) -> Vec<u32> {
    let mut words = vec![0; count];
    for (index, &byte) in bytes.iter().rev().enumerate() {
        words[index / 4] |= u32::from(byte) << (index % 4 * 8);
    }
    words
}

fn bits_from_highest(bytes: &[u8]) -> impl DoubleEndedIterator<Item = bool> + '_ {
    bytes
        .iter()
        .flat_map(|&byte| (0..8).rev().map(move |bit| byte >> bit & 1 != 0))
}

fn compare(a: &[u32], b: &[u32]) -> Ordering {
    a.iter().rev().cmp(b.iter().rev())
}

/// Returns `a * b % modulus`. `a` must be less than `modulus`.
fn multiply(a: &[u32], b: &[u32], modulus: &[u32]) -> Vec<u32> {
    /// Finish an addition that may have become too large.
    fn reduce(number: &mut [u32], carry: bool, modulus: &[u32]) {
        if !carry && compare(number, modulus) == Ordering::Less {
            return;
        }
        let mut borrow = false;
        for (word, &other) in number.iter_mut().zip(modulus) {
            let (difference, first) = word.overflowing_sub(other);
            let (difference, second) = difference.overflowing_sub(borrow.into());
            *word = difference;
            borrow = first || second;
        }
    }
    fn add(number: &mut [u32], other: impl Iterator<Item = u32>, modulus: &[u32]) {
        let mut carry = 0;
        for (word, other) in number.iter_mut().zip(other) {
            let sum = u64::from(*word) + u64::from(other) + carry;
            *word = sum as u32;
            carry = sum >> 32;
        }
        reduce(number, carry != 0, modulus);
    }
    let mut result = vec![0; modulus.len()];
    for word in b.iter().rev() {
        for bit in (0..32).rev() {
            let mut carry = 0;
            for word in result.iter_mut() {
                (*word, carry) = (*word << 1 | carry, *word >> 31);
            }
            reduce(&mut result, carry != 0, modulus);
            if word >> bit & 1 != 0 {
                add(&mut result, a.iter().copied(), modulus);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frameworks::foundation::ns_data::base64_decode;

    // Made with "openssl req -x509" and "openssl dgst -sign".
    const CERTIFICATE: &str = "MIICUjCCAbugAwIBAgIUCxsTzLAMb8ppvg5fpsj1XnOtG4EwDQYJKoZIhvcNAQEFBQAwOz \
        ELMAkGA1UEBhMCVVMxETAPBgNVBAoMCEh5cGVySExFMRkwFwYDVQQDDBBUZXN0IGNlcnRp \
        ZmljYXRlMB4XDTI2MTIzMTA3MTMxNloXDTM2MTIyODA3MTMxNlowOzELMAkGA1UEBhMCVV \
        MxETAPBgNVBAoMCEh5cGVySExFMRkwFwYDVQQDDBBUZXN0IGNlcnRpZmljYXRlMIGfMA0G \
        CSqGSIb3DQEBAQUAA4GNADCBiQKBgQCnxb3j+a0rFm7GLhQd4E4TT0Wb7CPcOZOv0UwPbA \
        b8jBLPqQ4sMLWS0wh3Tx80ggu/a68vmKIWz4A735zHDq2u1Yf7rvF8LjteeopgcIlQNYvN \
        zmTBBqo+8BkSLuTMFNh+sUREqs0PCevkiRcHTfpj6oqMnIuugv+vz5AFjsC6hwIDAQABo1 \
        MwUTAdBgNVHQ4EFgQU5TZvRpgQ4vQlHcwcm0gRff1ZxwgwHwYDVR0jBBgwFoAU5TZvRpgQ \
        4vQlHcwcm0gRff1ZxwgwDwYDVR0TAQH/BAUwAwEB/zANBgkqhkiG9w0BAQUFAAOBgQAkfp \
        YVjL4fTOOvC3T8kMATS7fgSepKaTWdAbB6suzQ4El3Awfy3+jDp50PhiO0HnleBBlGcBrN \
        QYW0M5xcep6/QaKPLIdL7hbouYERr1yM5QdDDdJWdASzQYP5Kloc4bx+PnhGZo/jq+nFMy \
        GIRweJfVesuI+ki1m2VV5PSxLOBA==";
    const PRIVATE_EXPONENT: &str = "Y3EcjY0G7Dweqo7TU6YJAP8CllnQI49pD1QyDg4M0hJAcB+XC/BPH1jAct9N8rSGPA6axs \
        5kfLq/Gj3/UilMHhg2LpNudI5TCpLue7wZPYzriIJZDmNMIztikJW1krmj9/W0MYaM3LIX \
        D3bZFUN6Tx7WYfWtOl784PXwdGlxTLE=";
    const SHA1_SIGNATURE: &str = "bsJELd2MDD0GCaD5PtJusB3qxcpc5jGEpajgUuAdz31AucgPHRhFRkKBn1MyuIyzM8pc6x \
        QGbmf/mHsEw8zXhCOoyFrImrigm4uc2VQS7cD/qiqe1+kVaz6/n55EsrMvvJ4yIV3gtUxV \
        UHtLuPnkVHUCD/bJLN4p7mx/rrtuxlU=";
    const SHA256_SIGNATURE: &str = "A4ITPk0lBGQo1IKFfFxpHxeFID4NnsxPpaOs80Pnd0s+66XaskTOvdQelmsDuIiOVssYQ9 \
        5aADioHh+xKinsSVFjd7OO0eqZvKHfiKiprmCMP7DTLFzQPr/tdCKbdACcJRc8G9bBjANg \
        b17heqbEnyoR4e9MXVxBRC8BDGQzKRI=";

    fn decode(text: &str) -> Vec<u8> {
        base64_decode(text.as_bytes(), true).unwrap()
    }

    #[test]
    fn certificates_have_a_name_and_a_key() {
        let data = decode(CERTIFICATE);
        let certificate = Certificate::parse(&data).unwrap();
        assert_eq!(certificate.summary, "Test certificate");
        assert_eq!(certificate.key.unwrap().block_size(), 128);
        assert!(Certificate::parse(b"not a certificate").is_none());
        for length in 0..data.len() {
            assert!(Certificate::parse(&data[..length]).is_none());
        }
    }

    #[test]
    fn signatures_are_verified() {
        let key = Certificate::parse(&decode(CERTIFICATE)).unwrap().key.unwrap();
        let hash = Sha1::digest(b"license");
        let mut signature = decode(SHA1_SIGNATURE);
        assert_eq!(key.verify(0x8002, &hash, &signature), Ok(()));
        let digest_info = [digest_info(0x8002).unwrap().0, &hash].concat();
        assert_eq!(key.verify(PADDING_PKCS1, &digest_info, &signature), Ok(()));
        let other = Sha1::digest(b"License");
        assert_eq!(key.verify(0x8002, &other, &signature), Err(ERR_SSL_CRYPTO));
        assert_eq!(key.verify(0x8004, &hash, &signature), Err(ERR_SEC_PARAM));
        assert_eq!(key.verify(0x8002, &hash, &[0xff; 128]), Err(ERR_SSL_CRYPTO));
        assert_eq!(key.verify(0x8002, &hash, &[]), Err(ERR_SSL_CRYPTO));
        signature[60] ^= 1;
        assert_eq!(key.verify(0x8002, &hash, &signature), Err(ERR_SSL_CRYPTO));

        let hash = sha2::Sha256::digest(b"license");
        assert_eq!(key.verify(0x8004, &hash, &decode(SHA256_SIGNATURE)), Ok(()));
    }

    #[test]
    fn encrypted_text_can_be_read_with_the_private_key() {
        let key = Certificate::parse(&decode(CERTIFICATE)).unwrap().key.unwrap();
        let private = PublicKey::new(&key.modulus, &decode(PRIVATE_EXPONENT)).unwrap();
        let random = |bytes: &mut [u8]| bytes.fill(0);
        let encrypted = key.encrypt(PADDING_PKCS1, b"secret", random).unwrap();
        assert_eq!(encrypted.len(), 128);
        assert_eq!(private.decrypt(PADDING_PKCS1, &encrypted).unwrap(), b"secret");
        let encrypted = key.encrypt(PADDING_NONE, b"secret", random).unwrap();
        assert_eq!(private.decrypt(PADDING_NONE, &encrypted).unwrap(), b"secret");
        assert!(key.encrypt(PADDING_PKCS1, &[1; 117], random).is_ok());
        assert!(key.encrypt(PADDING_PKCS1, &[1; 118], random).is_err());
        assert!(key.encrypt(PADDING_OAEP, &[1; 87], random).is_err());
        // Its first byte is always zero, and the message ends the block after
        // the mask is removed.
        let encrypted = key.encrypt(PADDING_OAEP, b"secret", random).unwrap();
        assert_eq!(private.crypt(&encrypted).unwrap()[0], 0);
    }
}
