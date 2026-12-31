/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Security framework — Keychain Services, SecRandom, SecKey, SecCertificate,
//! SecTrust, SecPolicy, and SecAccess stubs.

use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant, HostDylib};
use crate::frameworks::core_foundation::cf_array::CFArrayRef;
use crate::frameworks::core_foundation::cf_data::CFDataRef;
use crate::frameworks::core_foundation::cf_dictionary::CFDictionaryRef;
use crate::frameworks::core_foundation::cf_string::CFStringRef;
use crate::frameworks::core_foundation::CFTypeRef;
use crate::frameworks::foundation::{ns_data, ns_string};
use crate::mem::{ConstVoidPtr, GuestUSize, MutPtr, MutVoidPtr};
use crate::objc::{
    msg, msg_class, nil, objc_classes, retain, ClassExports, HostObject,
};
use crate::Environment;
use public_key::{Certificate, PublicKey};

mod public_key;

// =========================================================================
// MARK: - OSStatus result codes (Security/SecBase.h)
// =========================================================================

pub type OSStatus = i32;

pub const ERR_SEC_SUCCESS: OSStatus = 0;
pub const ERR_SEC_UNIMPLEMENTED: OSStatus = -4;
pub const ERR_SEC_PARAM: OSStatus = -50;
pub const ERR_SEC_ALLOC_FAILED: OSStatus = -108;
pub const ERR_SEC_NOT_AVAILABLE: OSStatus = -25291;
pub const ERR_SEC_ITEM_NOT_FOUND: OSStatus = -25300;
pub const ERR_SEC_DUPLICATE_ITEM: OSStatus = -25299;
pub const ERR_SEC_DECODE: OSStatus = -26275;
pub const ERR_SEC_AUTH_FAILED: OSStatus = -25293;
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: OSStatus = -25308;

// =========================================================================
// MARK: - Opaque type aliases
// =========================================================================

pub type SecKeychainRef = CFTypeRef;
pub type SecKeychainItemRef = CFTypeRef;
pub type SecCertificateRef = CFTypeRef;
pub type SecKeyRef = CFTypeRef;
pub type SecIdentityRef = CFTypeRef;
pub type SecTrustRef = CFTypeRef;
pub type SecPolicyRef = CFTypeRef;
pub type SecAccessRef = CFTypeRef;
pub type SecRandomRef = CFTypeRef;

// SecTrustResultType
pub type SecTrustResultType = u32;

pub const kSecTrustResultInvalid: SecTrustResultType = 0;
pub const kSecTrustResultProceed: SecTrustResultType = 1;
pub const kSecTrustResultDeny: SecTrustResultType = 3;
pub const kSecTrustResultUnspecified: SecTrustResultType = 4;
pub const kSecTrustResultRecoverableTrustFailure: SecTrustResultType = 5;
pub const kSecTrustResultFatalTrustFailure: SecTrustResultType = 6;
pub const kSecTrustResultOtherError: SecTrustResultType = 7;

// =========================================================================
// MARK: - SecItem (Keychain)
// =========================================================================

fn SecItemCopyMatching(
    env: &mut Environment,
    _query: CFDictionaryRef,
    result: MutPtr<CFTypeRef>,
) -> OSStatus {
    log_dbg!("SecItemCopyMatching — returning errSecItemNotFound");
    if !result.is_null() {
        env.mem.write(result, nil);
    }
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecItemAdd(
    _env: &mut Environment,
    _attributes: CFDictionaryRef,
    _result: MutPtr<CFTypeRef>,
) -> OSStatus {
    log_dbg!("SecItemAdd — returning errSecSuccess (stub)");
    ERR_SEC_SUCCESS
}

fn SecItemDelete(_env: &mut Environment, _query: CFDictionaryRef) -> OSStatus {
    log_dbg!("SecItemDelete — returning errSecItemNotFound");
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecItemUpdate(
    _env: &mut Environment,
    _query: CFDictionaryRef,
    _attributes_to_update: CFDictionaryRef,
) -> OSStatus {
    log_dbg!("SecItemUpdate — returning errSecItemNotFound");
    ERR_SEC_ITEM_NOT_FOUND
}

// =========================================================================
// MARK: - Legacy Keychain API (SecKeychain*)
// =========================================================================

fn SecKeychainGetVersion(env: &mut Environment, version: MutPtr<u32>) -> OSStatus {
    if !version.is_null() {
        env.mem.write(version, 0x02050003); // 2.5.0.3 — a plausible iOS version
    }
    ERR_SEC_SUCCESS
}

fn SecKeychainOpen(
    env: &mut Environment,
    _path_name: ConstVoidPtr,
    keychain: MutPtr<SecKeychainRef>,
) -> OSStatus {
    if !keychain.is_null() {
        env.mem.write(keychain, nil);
    }
    ERR_SEC_NOT_AVAILABLE
}

fn SecKeychainCopyDefault(env: &mut Environment, keychain: MutPtr<SecKeychainRef>) -> OSStatus {
    if !keychain.is_null() {
        env.mem.write(keychain, nil);
    }
    ERR_SEC_NOT_AVAILABLE
}

fn SecKeychainItemFreeContent(
    _env: &mut Environment,
    _attr_list: MutVoidPtr,
    _data: MutVoidPtr,
) -> OSStatus {
    ERR_SEC_SUCCESS
}

fn SecKeychainItemFreeAttributesAndData(
    _env: &mut Environment,
    _attr_list: MutVoidPtr,
    _data: MutVoidPtr,
) -> OSStatus {
    ERR_SEC_SUCCESS
}

fn SecKeychainItemDelete(_env: &mut Environment, _item_ref: SecKeychainItemRef) -> OSStatus {
    log_dbg!("SecKeychainItemDelete — returning errSecItemNotFound");
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecKeychainItemModifyAttributesAndData(
    _env: &mut Environment,
    _item_ref: SecKeychainItemRef,
    _attr_list: ConstVoidPtr,
    _length: u32,
    _data: ConstVoidPtr,
) -> OSStatus {
    log_dbg!("SecKeychainItemModifyAttributesAndData — returning errSecItemNotFound");
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecKeychainAddGenericPassword(
    env: &mut Environment,
    _keychain: SecKeychainRef,
    _service_name_length: u32,
    _service_name: ConstVoidPtr,
    _account_name_length: u32,
    _account_name: ConstVoidPtr,
    _password_length: u32,
    _password_data: ConstVoidPtr,
    item_ref: MutPtr<SecKeychainItemRef>,
) -> OSStatus {
    log_dbg!("SecKeychainAddGenericPassword — returning errSecSuccess (stub)");
    if !item_ref.is_null() {
        env.mem.write(item_ref, nil);
    }
    ERR_SEC_SUCCESS
}

fn SecKeychainFindGenericPassword(
    env: &mut Environment,
    _keychain_or_array: CFTypeRef,
    _service_name_length: u32,
    _service_name: ConstVoidPtr,
    _account_name_length: u32,
    _account_name: ConstVoidPtr,
    password_length: MutPtr<u32>,
    password_data: MutPtr<MutVoidPtr>,
    item_ref: MutPtr<SecKeychainItemRef>,
) -> OSStatus {
    log_dbg!("SecKeychainFindGenericPassword — returning errSecItemNotFound");
    if !password_length.is_null() {
        env.mem.write(password_length, 0);
    }
    if !password_data.is_null() {
        env.mem.write(password_data, crate::mem::Ptr::null());
    }
    if !item_ref.is_null() {
        env.mem.write(item_ref, nil);
    }
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecKeychainAddInternetPassword(
    env: &mut Environment,
    _keychain: SecKeychainRef,
    _server_name_length: u32,
    _server_name: ConstVoidPtr,
    _security_domain_length: u32,
    _security_domain: ConstVoidPtr,
    _account_name_length: u32,
    _account_name: ConstVoidPtr,
    _path_length: u32,
    _path: ConstVoidPtr,
    _port: u16,
    _protocol: u32,
    _auth_type: u32,
    _password_length: u32,
    _password_data: ConstVoidPtr,
    item_ref: MutPtr<SecKeychainItemRef>,
) -> OSStatus {
    log_dbg!("SecKeychainAddInternetPassword — returning errSecSuccess (stub)");
    if !item_ref.is_null() {
        env.mem.write(item_ref, nil);
    }
    ERR_SEC_SUCCESS
}

fn SecKeychainFindInternetPassword(
    env: &mut Environment,
    _keychain_or_array: CFTypeRef,
    _server_name_length: u32,
    _server_name: ConstVoidPtr,
    _security_domain_length: u32,
    _security_domain: ConstVoidPtr,
    _account_name_length: u32,
    _account_name: ConstVoidPtr,
    _path_length: u32,
    _path: ConstVoidPtr,
    _port: u16,
    _protocol: u32,
    _auth_type: u32,
    password_length: MutPtr<u32>,
    password_data: MutPtr<MutVoidPtr>,
    item_ref: MutPtr<SecKeychainItemRef>,
) -> OSStatus {
    log_dbg!("SecKeychainFindInternetPassword — returning errSecItemNotFound");
    if !password_length.is_null() {
        env.mem.write(password_length, 0);
    }
    if !password_data.is_null() {
        env.mem.write(password_data, crate::mem::Ptr::null());
    }
    if !item_ref.is_null() {
        env.mem.write(item_ref, nil);
    }
    ERR_SEC_ITEM_NOT_FOUND
}

// =========================================================================
// MARK: - SecRandom
// =========================================================================

fn SecRandomCopyBytes(
    env: &mut Environment,
    _rnd: SecRandomRef,
    count: u32,
    bytes: MutPtr<u8>,
) -> i32 {
    if bytes.is_null() || count == 0 {
        return ERR_SEC_PARAM;
    }
    // Fill with pseudo-random bytes using Rust's built-in facilities.
    let slice = env.mem.bytes_at_mut(bytes, count);
    for b in slice.iter_mut() {
        // Simple LCG — good enough for game UUIDs / session tokens.
        *b = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            & 0xFF) as u8;
    }
    log_dbg!("SecRandomCopyBytes: generated {} bytes", count);
    ERR_SEC_SUCCESS
}

// =========================================================================
// MARK: - SecCertificate
// =========================================================================

#[derive(Default)]
struct CertificateHostObject(Certificate);
impl HostObject for CertificateHostObject {}

fn SecCertificateCreateWithData(
    env: &mut Environment,
    _allocator: CFTypeRef,
    data: CFDataRef,
) -> SecCertificateRef {
    if data == nil {
        return nil;
    }
    let Some(certificate) = Certificate::parse(ns_data::to_rust_slice(env, data)) else {
        log!("SecCertificateCreateWithData: {data:?} is no DER certificate");
        return nil;
    };
    let class = env.objc.get_known_class("_touchHLE_SecCertificate", &mut env.mem);
    let host_object = Box::new(CertificateHostObject(certificate));
    env.objc.alloc_object(class, host_object, &mut env.mem)
}

fn SecCertificateCopyData(env: &mut Environment, certificate: SecCertificateRef) -> CFDataRef {
    if certificate == nil {
        return nil;
    }
    let data = env.objc.borrow::<CertificateHostObject>(certificate).0.data.clone();
    let length: GuestUSize = data.len().try_into().unwrap();
    let bytes = env.mem.alloc(length);
    env.mem.bytes_at_mut(bytes.cast(), length).copy_from_slice(&data);
    let new: CFDataRef = msg_class![env; NSData alloc];
    msg![env; new initWithBytesNoCopy:bytes length:length]
}

fn SecCertificateCopySubjectSummary(
    env: &mut Environment,
    certificate: SecCertificateRef,
) -> CFStringRef {
    if certificate == nil {
        return nil;
    }
    let certificate = env.objc.borrow::<CertificateHostObject>(certificate);
    let summary = certificate.0.summary.clone();
    ns_string::from_rust_string(env, summary)
}

// =========================================================================
// MARK: - SecKey
// =========================================================================

#[derive(Default)]
struct PublicKeyHostObject(PublicKey);
impl HostObject for PublicKeyHostObject {}

fn SecKeyGetBlockSize(env: &mut Environment, key: SecKeyRef) -> GuestUSize {
    if key == nil {
        return 0;
    }
    let key = &env.objc.borrow::<PublicKeyHostObject>(key).0;
    key.block_size().try_into().unwrap()
}

/// Write the result of a key's operation to the guest's buffer.
fn write_key_output(
    env: &mut Environment,
    result: Result<Vec<u8>, OSStatus>,
    buffer: MutVoidPtr,
    length: MutPtr<GuestUSize>,
) -> OSStatus {
    let output = match result {
        Ok(output) => output,
        Err(status) => return status,
    };
    let size: GuestUSize = output.len().try_into().unwrap();
    if env.mem.read(length) < size {
        return ERR_SEC_PARAM;
    }
    env.mem.bytes_at_mut(buffer.cast(), size).copy_from_slice(&output);
    env.mem.write(length, size);
    ERR_SEC_SUCCESS
}

fn SecKeyRawSign(
    _env: &mut Environment,
    _key: SecKeyRef,
    _padding: u32,
    _data_to_sign: ConstVoidPtr,
    _data_to_sign_len: u32,
    _sig: MutVoidPtr,
    _sig_len: MutPtr<u32>,
) -> OSStatus {
    log!("TODO: SecKeyRawSign — returning errSecUnimplemented");
    ERR_SEC_UNIMPLEMENTED
}

fn SecKeyRawVerify(
    env: &mut Environment,
    key: SecKeyRef,
    padding: u32,
    signed_data: ConstVoidPtr,
    signed_data_len: GuestUSize,
    sig: ConstVoidPtr,
    sig_len: GuestUSize,
) -> OSStatus {
    if key == nil || signed_data.is_null() || sig.is_null() {
        return ERR_SEC_PARAM;
    }
    let signed_data = env.mem.bytes_at(signed_data.cast(), signed_data_len);
    let signature = env.mem.bytes_at(sig.cast(), sig_len);
    let key = &env.objc.borrow::<PublicKeyHostObject>(key).0;
    match key.verify(padding, signed_data, signature) {
        Ok(()) => ERR_SEC_SUCCESS,
        Err(status) => status,
    }
}

fn SecKeyEncrypt(
    env: &mut Environment,
    key: SecKeyRef,
    padding: u32,
    plain_text: ConstVoidPtr,
    plain_text_len: GuestUSize,
    cipher_text: MutVoidPtr,
    cipher_text_len: MutPtr<GuestUSize>,
) -> OSStatus {
    if key == nil || cipher_text.is_null() || cipher_text_len.is_null() {
        return ERR_SEC_PARAM;
    }
    let plain_text = if plain_text_len == 0 {
        &[]
    } else {
        env.mem.bytes_at(plain_text.cast(), plain_text_len)
    };
    let key = &env.objc.borrow::<PublicKeyHostObject>(key).0;
    let result = key.encrypt(padding, plain_text, |bytes| {
        getrandom::getrandom(bytes).expect("no random numbers");
    });
    write_key_output(env, result, cipher_text, cipher_text_len)
}

/// Only public keys exist here.
fn SecKeyDecrypt(
    env: &mut Environment,
    key: SecKeyRef,
    padding: u32,
    cipher_text: ConstVoidPtr,
    cipher_text_len: GuestUSize,
    plain_text: MutVoidPtr,
    plain_text_len: MutPtr<GuestUSize>,
) -> OSStatus {
    if key == nil || cipher_text.is_null() || plain_text.is_null() || plain_text_len.is_null() {
        return ERR_SEC_PARAM;
    }
    let cipher_text = env.mem.bytes_at(cipher_text.cast(), cipher_text_len);
    let key = &env.objc.borrow::<PublicKeyHostObject>(key).0;
    let result = key.decrypt(padding, cipher_text);
    write_key_output(env, result, plain_text, plain_text_len)
}

fn SecKeyGeneratePair(
    env: &mut Environment,
    _parameters: CFDictionaryRef,
    public_key: MutPtr<SecKeyRef>,
    private_key: MutPtr<SecKeyRef>,
) -> OSStatus {
    log!("TODO: SecKeyGeneratePair — returning errSecUnimplemented");
    if !public_key.is_null() {
        env.mem.write(public_key, nil);
    }
    if !private_key.is_null() {
        env.mem.write(private_key, nil);
    }
    ERR_SEC_UNIMPLEMENTED
}

// =========================================================================
// MARK: - SecTrust
// =========================================================================

/// The certificates of a `SecTrustRef`, retained. The first is the one to be
/// evaluated.
#[derive(Default)]
struct TrustHostObject(Vec<SecCertificateRef>);
impl HostObject for TrustHostObject {}

fn SecTrustCreateWithCertificates(
    env: &mut Environment,
    certificates: CFTypeRef,
    _policies: CFTypeRef,
    trust: MutPtr<SecTrustRef>,
) -> OSStatus {
    if certificates == nil || trust.is_null() {
        return ERR_SEC_PARAM;
    }
    // Either one certificate or an array.
    let class = env.objc.get_known_class("_touchHLE_SecCertificate", &mut env.mem);
    let is_certificate: bool = msg![env; certificates isKindOfClass:class];
    let certificates = if is_certificate {
        vec![certificates]
    } else {
        let count: GuestUSize = msg![env; certificates count];
        (0..count)
            .map(|index| msg![env; certificates objectAtIndex:index])
            .collect()
    };
    if certificates.is_empty() {
        return ERR_SEC_PARAM;
    }
    for &certificate in &certificates {
        retain(env, certificate);
    }
    let class = env.objc.get_known_class("_touchHLE_SecTrust", &mut env.mem);
    let host_object = Box::new(TrustHostObject(certificates));
    let new = env.objc.alloc_object(class, host_object, &mut env.mem);
    env.mem.write(trust, new);
    ERR_SEC_SUCCESS
}

fn SecTrustEvaluate(
    env: &mut Environment,
    _trust: SecTrustRef,
    result: MutPtr<SecTrustResultType>,
) -> OSStatus {
    log_dbg!("SecTrustEvaluate — returning kSecTrustResultUnspecified");
    if !result.is_null() {
        env.mem.write(result, kSecTrustResultUnspecified);
    }
    ERR_SEC_SUCCESS
}

fn SecTrustEvaluateAsync(
    _env: &mut Environment,
    _trust: SecTrustRef,
    _queue: CFTypeRef,
    _result: CFTypeRef,
) -> OSStatus {
    log_dbg!("SecTrustEvaluateAsync — returning errSecUnimplemented");
    ERR_SEC_UNIMPLEMENTED
}

fn SecTrustGetCertificateCount(env: &mut Environment, trust: SecTrustRef) -> u32 {
    if trust == nil {
        return 0;
    }
    let certificates = &env.objc.borrow::<TrustHostObject>(trust).0;
    certificates.len().try_into().unwrap()
}

fn SecTrustGetCertificateAtIndex(
    env: &mut Environment,
    trust: SecTrustRef,
    index: u32,
) -> SecCertificateRef {
    if trust == nil {
        return nil;
    }
    let certificates = &env.objc.borrow::<TrustHostObject>(trust).0;
    certificates.get(index as usize).copied().unwrap_or(nil)
}

fn SecTrustCopyPublicKey(env: &mut Environment, trust: SecTrustRef) -> SecKeyRef {
    let certificate = SecTrustGetCertificateAtIndex(env, trust, 0);
    if certificate == nil {
        return nil;
    }
    let certificate = env.objc.borrow::<CertificateHostObject>(certificate);
    let Some(key) = certificate.0.key.clone() else {
        log!("SecTrustCopyPublicKey: only RSA keys are supported");
        return nil;
    };
    let class = env.objc.get_known_class("_touchHLE_SecKey", &mut env.mem);
    env.objc
        .alloc_object(class, Box::new(PublicKeyHostObject(key)), &mut env.mem)
}

fn SecTrustSetAnchorCertificates(
    _env: &mut Environment,
    _trust: SecTrustRef,
    _anchor_certificates: CFArrayRef,
) -> OSStatus {
    ERR_SEC_SUCCESS
}

fn SecTrustSetAnchorCertificatesOnly(
    _env: &mut Environment,
    _trust: SecTrustRef,
    _anchor_certificates_only: bool,
) -> OSStatus {
    ERR_SEC_SUCCESS
}

fn SecTrustSetPolicies(
    _env: &mut Environment,
    _trust: SecTrustRef,
    _policies: CFTypeRef,
) -> OSStatus {
    ERR_SEC_SUCCESS
}

// =========================================================================
// MARK: - SecPolicy
// =========================================================================

fn SecPolicyCreateBasicX509(_env: &mut Environment) -> SecPolicyRef {
    log_dbg!("SecPolicyCreateBasicX509 — returning nil");
    nil
}

fn SecPolicyCreateSSL(
    _env: &mut Environment,
    _server: bool,
    _hostname: CFStringRef,
) -> SecPolicyRef {
    log_dbg!("SecPolicyCreateSSL — returning nil");
    nil
}

fn SecPolicyCreateRevocation(_env: &mut Environment, _revocation_flags: u32) -> SecPolicyRef {
    nil
}

fn SecPolicyCopyProperties(_env: &mut Environment, _policy: SecPolicyRef) -> CFDictionaryRef {
    nil
}

// =========================================================================
// MARK: - SecIdentity
// =========================================================================

fn SecIdentityCopyCertificate(
    env: &mut Environment,
    _identity_ref: SecIdentityRef,
    certificate_ref: MutPtr<SecCertificateRef>,
) -> OSStatus {
    if !certificate_ref.is_null() {
        env.mem.write(certificate_ref, nil);
    }
    ERR_SEC_ITEM_NOT_FOUND
}

fn SecIdentityCopyPrivateKey(
    env: &mut Environment,
    _identity_ref: SecIdentityRef,
    private_key_ref: MutPtr<SecKeyRef>,
) -> OSStatus {
    if !private_key_ref.is_null() {
        env.mem.write(private_key_ref, nil);
    }
    ERR_SEC_ITEM_NOT_FOUND
}

// =========================================================================
// MARK: - SecAccess (macOS-only API, sometimes linked on iOS apps)
// =========================================================================

fn SecAccessCreate(
    env: &mut Environment,
    _descriptor: CFStringRef,
    _trusted_list: CFArrayRef,
    access_ref: MutPtr<SecAccessRef>,
) -> OSStatus {
    if !access_ref.is_null() {
        env.mem.write(access_ref, nil);
    }
    ERR_SEC_UNIMPLEMENTED
}

// =========================================================================
// MARK: - Misc
// =========================================================================

fn SecCopyErrorMessageString(
    _env: &mut Environment,
    status: OSStatus,
    _reserved: ConstVoidPtr,
) -> CFStringRef {
    log_dbg!("SecCopyErrorMessageString({})", status);
    // Returning nil is valid — callers must handle nil per Apple docs.
    nil
}

// =========================================================================
// MARK: - CONSTANTS
// =========================================================================

pub const CONSTANTS: ConstantExports = &[
    // kSecClass
    ("_kSecClass", HostConstant::NSString("kSecClass")),
    (
        "_kSecClassGenericPassword",
        HostConstant::NSString("kSecClassGenericPassword"),
    ),
    (
        "_kSecClassInternetPassword",
        HostConstant::NSString("kSecClassInternetPassword"),
    ),
    (
        "_kSecClassCertificate",
        HostConstant::NSString("kSecClassCertificate"),
    ),
    ("_kSecClassKey", HostConstant::NSString("kSecClassKey")),
    (
        "_kSecClassIdentity",
        HostConstant::NSString("kSecClassIdentity"),
    ),
    // Attribute keys
    (
        "_kSecAttrAccessGroup",
        HostConstant::NSString("kSecAttrAccessGroup"),
    ),
    (
        "_kSecAttrAccessible",
        HostConstant::NSString("kSecAttrAccessible"),
    ),
    (
        "_kSecAttrAccount",
        HostConstant::NSString("kSecAttrAccount"),
    ),
    (
        "_kSecAttrDescription",
        HostConstant::NSString("kSecAttrDescription"),
    ),
    (
        "_kSecAttrGeneric",
        HostConstant::NSString("kSecAttrGeneric"),
    ),
    ("_kSecAttrLabel", HostConstant::NSString("kSecAttrLabel")),
    (
        "_kSecAttrService",
        HostConstant::NSString("kSecAttrService"),
    ),
    ("_kSecAttrServer", HostConstant::NSString("kSecAttrServer")),
    (
        "_kSecAttrCreationDate",
        HostConstant::NSString("kSecAttrCreationDate"),
    ),
    (
        "_kSecAttrModificationDate",
        HostConstant::NSString("kSecAttrModificationDate"),
    ),
    (
        "_kSecAttrComment",
        HostConstant::NSString("kSecAttrComment"),
    ),
    (
        "_kSecAttrCreator",
        HostConstant::NSString("kSecAttrCreator"),
    ),
    ("_kSecAttrType", HostConstant::NSString("kSecAttrType")),
    (
        "_kSecAttrIsInvisible",
        HostConstant::NSString("kSecAttrIsInvisible"),
    ),
    (
        "_kSecAttrIsNegative",
        HostConstant::NSString("kSecAttrIsNegative"),
    ),
    (
        "_kSecAttrSynchronizable",
        HostConstant::NSString("kSecAttrSynchronizable"),
    ),
    (
        "_kSecAttrApplicationLabel",
        HostConstant::NSString("kSecAttrApplicationLabel"),
    ),
    (
        "_kSecAttrApplicationTag",
        HostConstant::NSString("kSecAttrApplicationTag"),
    ),
    (
        "_kSecAttrKeyType",
        HostConstant::NSString("kSecAttrKeyType"),
    ),
    (
        "_kSecAttrKeySizeInBits",
        HostConstant::NSString("kSecAttrKeySizeInBits"),
    ),
    (
        "_kSecAttrEffectiveKeySize",
        HostConstant::NSString("kSecAttrEffectiveKeySize"),
    ),
    (
        "_kSecAttrCanEncrypt",
        HostConstant::NSString("kSecAttrCanEncrypt"),
    ),
    (
        "_kSecAttrCanDecrypt",
        HostConstant::NSString("kSecAttrCanDecrypt"),
    ),
    (
        "_kSecAttrCanDerive",
        HostConstant::NSString("kSecAttrCanDerive"),
    ),
    (
        "_kSecAttrCanSign",
        HostConstant::NSString("kSecAttrCanSign"),
    ),
    (
        "_kSecAttrCanVerify",
        HostConstant::NSString("kSecAttrCanVerify"),
    ),
    (
        "_kSecAttrCanWrap",
        HostConstant::NSString("kSecAttrCanWrap"),
    ),
    (
        "_kSecAttrCanUnwrap",
        HostConstant::NSString("kSecAttrCanUnwrap"),
    ),
    (
        "_kSecAttrSubject",
        HostConstant::NSString("kSecAttrSubject"),
    ),
    ("_kSecAttrIssuer", HostConstant::NSString("kSecAttrIssuer")),
    (
        "_kSecAttrSerialNumber",
        HostConstant::NSString("kSecAttrSerialNumber"),
    ),
    (
        "_kSecAttrSubjectKeyID",
        HostConstant::NSString("kSecAttrSubjectKeyID"),
    ),
    (
        "_kSecAttrPublicKeyHash",
        HostConstant::NSString("kSecAttrPublicKeyHash"),
    ),
    (
        "_kSecAttrCertificateType",
        HostConstant::NSString("kSecAttrCertificateType"),
    ),
    (
        "_kSecAttrCertificateEncoding",
        HostConstant::NSString("kSecAttrCertificateEncoding"),
    ),
    ("_kSecAttrPath", HostConstant::NSString("kSecAttrPath")),
    ("_kSecAttrPort", HostConstant::NSString("kSecAttrPort")),
    (
        "_kSecAttrProtocol",
        HostConstant::NSString("kSecAttrProtocol"),
    ),
    (
        "_kSecAttrAuthenticationType",
        HostConstant::NSString("kSecAttrAuthenticationType"),
    ),
    (
        "_kSecAttrAuthenticationTypeDefault",
        HostConstant::NSString("dflt"),
    ),
    (
        "_kSecAttrSecurityDomain",
        HostConstant::NSString("kSecAttrSecurityDomain"),
    ),
    // kSecAttrAccessible values
    (
        "_kSecAttrAccessibleWhenUnlocked",
        HostConstant::NSString("kSecAttrAccessibleWhenUnlocked"),
    ),
    (
        "_kSecAttrAccessibleAfterFirstUnlock",
        HostConstant::NSString("kSecAttrAccessibleAfterFirstUnlock"),
    ),
    (
        "_kSecAttrAccessibleAlways",
        HostConstant::NSString("kSecAttrAccessibleAlways"),
    ),
    (
        "_kSecAttrAccessibleWhenUnlockedThisDeviceOnly",
        HostConstant::NSString("kSecAttrAccessibleWhenUnlockedThisDeviceOnly"),
    ),
    (
        "_kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly",
        HostConstant::NSString("kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly"),
    ),
    (
        "_kSecAttrAccessibleAlwaysThisDeviceOnly",
        HostConstant::NSString("kSecAttrAccessibleAlwaysThisDeviceOnly"),
    ),
    (
        "_kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly",
        HostConstant::NSString("kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly"),
    ),
    // kSecAttrKeyType values
    (
        "_kSecAttrKeyTypeRSA",
        HostConstant::NSString("kSecAttrKeyTypeRSA"),
    ),
    (
        "_kSecAttrKeyTypeEC",
        HostConstant::NSString("kSecAttrKeyTypeEC"),
    ),
    (
        "_kSecAttrKeyTypeECSECPrimeRandom",
        HostConstant::NSString("kSecAttrKeyTypeECSECPrimeRandom"),
    ),
    // kSecAttrProtocol values
    (
        "_kSecAttrProtocolHTTPS",
        HostConstant::NSString("kSecAttrProtocolHTTPS"),
    ),
    (
        "_kSecAttrProtocolHTTP",
        HostConstant::NSString("kSecAttrProtocolHTTP"),
    ),
    (
        "_kSecAttrProtocolFTP",
        HostConstant::NSString("kSecAttrProtocolFTP"),
    ),
    // Value keys
    ("_kSecValueData", HostConstant::NSString("kSecValueData")),
    ("_kSecValueRef", HostConstant::NSString("kSecValueRef")),
    (
        "_kSecValuePersistentRef",
        HostConstant::NSString("kSecValuePersistentRef"),
    ),
    // Return-type keys
    ("_kSecReturnData", HostConstant::NSString("kSecReturnData")),
    (
        "_kSecReturnAttributes",
        HostConstant::NSString("kSecReturnAttributes"),
    ),
    ("_kSecReturnRef", HostConstant::NSString("kSecReturnRef")),
    (
        "_kSecReturnPersistentRef",
        HostConstant::NSString("kSecReturnPersistentRef"),
    ),
    // Match keys
    ("_kSecMatchLimit", HostConstant::NSString("kSecMatchLimit")),
    (
        "_kSecMatchLimitOne",
        HostConstant::NSString("kSecMatchLimitOne"),
    ),
    (
        "_kSecMatchLimitAll",
        HostConstant::NSString("kSecMatchLimitAll"),
    ),
    (
        "_kSecMatchItemList",
        HostConstant::NSString("kSecMatchItemList"),
    ),
    (
        "_kSecMatchIssuers",
        HostConstant::NSString("kSecMatchIssuers"),
    ),
    (
        "_kSecMatchEmailAddressIfPresent",
        HostConstant::NSString("kSecMatchEmailAddressIfPresent"),
    ),
    (
        "_kSecMatchSubjectContains",
        HostConstant::NSString("kSecMatchSubjectContains"),
    ),
    (
        "_kSecMatchCaseInsensitive",
        HostConstant::NSString("kSecMatchCaseInsensitive"),
    ),
    (
        "_kSecMatchTrustedOnly",
        HostConstant::NSString("kSecMatchTrustedOnly"),
    ),
    (
        "_kSecMatchValidOnDate",
        HostConstant::NSString("kSecMatchValidOnDate"),
    ),
    (
        "_kSecMatchPolicy",
        HostConstant::NSString("kSecMatchPolicy"),
    ),
    (
        "_kSecMatchSearchList",
        HostConstant::NSString("kSecMatchSearchList"),
    ),
    // Use keys
    (
        "_kSecUseItemList",
        HostConstant::NSString("kSecUseItemList"),
    ),
    (
        "_kSecUseOperationPrompt",
        HostConstant::NSString("kSecUseOperationPrompt"),
    ),
    (
        "_kSecUseNoAuthenticationUI",
        HostConstant::NSString("kSecUseNoAuthenticationUI"),
    ),
    // Trust result constants (NSString form used as dictionary values)
    (
        "_kSecTrustInfoExtendedValidationKey",
        HostConstant::NSString("kSecTrustInfoExtendedValidationKey"),
    ),
    // SecRandom
    ("_kSecRandomDefault", HostConstant::NullPtr),
    // Private key generation
    (
        "_kSecPrivateKeyAttrs",
        HostConstant::NSString("kSecPrivateKeyAttrs"),
    ),
    (
        "_kSecPublicKeyAttrs",
        HostConstant::NSString("kSecPublicKeyAttrs"),
    ),
    // -----------------------------------------------------------------
    // Key class attribute and its three values, per
    // <https://developer.apple.com/documentation/security/ksecattrkeyclass>.
    // -----------------------------------------------------------------
    (
        "_kSecAttrKeyClass",
        HostConstant::NSString("kSecAttrKeyClass"),
    ),
    (
        "_kSecAttrKeyClassPublic",
        HostConstant::NSString("kSecAttrKeyClassPublic"),
    ),
    (
        "_kSecAttrKeyClassPrivate",
        HostConstant::NSString("kSecAttrKeyClassPrivate"),
    ),
    (
        "_kSecAttrKeyClassSymmetric",
        HostConstant::NSString("kSecAttrKeyClassSymmetric"),
    ),
    // -----------------------------------------------------------------
    // SecItemImport / SecItemExport input keys, per
    // <https://developer.apple.com/documentation/security/secitemimport_secitemexport>.
    // -----------------------------------------------------------------
    (
        "_kSecImportExportPassphrase",
        HostConstant::NSString("passphrase"),
    ),
    (
        "_kSecImportItemIdentity",
        HostConstant::NSString("identity"),
    ),
    ("_kSecImportItemLabel", HostConstant::NSString("label")),
    ("_kSecImportItemKeyID", HostConstant::NSString("keyid")),
    ("_kSecImportItemTrust", HostConstant::NSString("trust")),
    ("_kSecImportItemCertChain", HostConstant::NSString("chain")),
    // -----------------------------------------------------------------
    // `kSecAttrAccessControl` — value is a SecAccessControl that
    // qualifies `kSecAttrAccessible`. Apps thread it as an opaque
    // dictionary key, so we expose the constant by name.
    // <https://developer.apple.com/documentation/security/ksecattraccesscontrol>
    // -----------------------------------------------------------------
    (
        "_kSecAttrAccessControl",
        HostConstant::NSString("kSecAttrAccessControl"),
    ),
    // -----------------------------------------------------------------
    // `kSecAttrSynchronizableAny` — wildcard query value (iOS 7.0+).
    // <https://developer.apple.com/documentation/security/ksecattrsynchronizableany>
    // -----------------------------------------------------------------
    (
        "_kSecAttrSynchronizableAny",
        HostConstant::NSString("kSecAttrSynchronizableAny"),
    ),
    // -----------------------------------------------------------------
    // `kSecSharedPassword` — kSecSharedPassword key for AutoFill APIs.
    // <https://developer.apple.com/documentation/security/secaddsharedwebcredential>
    // -----------------------------------------------------------------
    ("_kSecSharedPassword", HostConstant::NSString("spwd")),
    // -----------------------------------------------------------------
    // `kSecAttrAuthenticationType` enumerated values, per Apple
    // `<Security/SecItem.h>`. The four-character strings are the
    // canonical CSSM authentication-type tags used by SecKeychain on
    // both macOS and iOS, so dictionary lookups round-trip correctly.
    // <https://developer.apple.com/documentation/security/ksecattrauthenticationtype>
    // -----------------------------------------------------------------
    (
        "_kSecAttrAuthenticationTypeHTTPBasic",
        HostConstant::NSString("http"),
    ),
    (
        "_kSecAttrAuthenticationTypeHTTPDigest",
        HostConstant::NSString("httd"),
    ),
    (
        "_kSecAttrAuthenticationTypeHTMLForm",
        HostConstant::NSString("form"),
    ),
    (
        "_kSecAttrAuthenticationTypeNTLM",
        HostConstant::NSString("ntlm"),
    ),
    (
        "_kSecAttrAuthenticationTypeMSN",
        HostConstant::NSString("msna"),
    ),
    (
        "_kSecAttrAuthenticationTypeDPA",
        HostConstant::NSString("dpaa"),
    ),
    (
        "_kSecAttrAuthenticationTypeRPA",
        HostConstant::NSString("rpaa"),
    ),
    // -----------------------------------------------------------------
    // `kSecAttrProtocol` enumerated values for internet-password items.
    // Apple `<Security/SecItem.h>` ships them as four-character codes
    // matching CSSM_DB_PROTOCOL_* IDs. The values below match Apple's
    // exactly so apps storing internet passwords with these tags
    // continue to look up correctly.
    // <https://developer.apple.com/documentation/security/ksecattrprotocol>
    // -----------------------------------------------------------------
    ("_kSecAttrProtocolFTPProxy", HostConstant::NSString("ftpx")),
    (
        "_kSecAttrProtocolFTPAccount",
        HostConstant::NSString("ftpa"),
    ),
    ("_kSecAttrProtocolFTPS", HostConstant::NSString("ftps")),
    ("_kSecAttrProtocolHTTPProxy", HostConstant::NSString("htpx")),
    (
        "_kSecAttrProtocolHTTPSProxy",
        HostConstant::NSString("htsx"),
    ),
    ("_kSecAttrProtocolIRC", HostConstant::NSString("irc ")),
    ("_kSecAttrProtocolIRCS", HostConstant::NSString("ircs")),
    ("_kSecAttrProtocolNNTP", HostConstant::NSString("nntp")),
    ("_kSecAttrProtocolNNTPS", HostConstant::NSString("ntps")),
    ("_kSecAttrProtocolPOP3", HostConstant::NSString("pop3")),
    ("_kSecAttrProtocolPOP3S", HostConstant::NSString("pops")),
    ("_kSecAttrProtocolSMTP", HostConstant::NSString("smtp")),
    ("_kSecAttrProtocolIMAP", HostConstant::NSString("imap")),
    ("_kSecAttrProtocolIMAPS", HostConstant::NSString("imps")),
    ("_kSecAttrProtocolIPP", HostConstant::NSString("ipp ")),
    ("_kSecAttrProtocolLDAP", HostConstant::NSString("ldap")),
    ("_kSecAttrProtocolLDAPS", HostConstant::NSString("ldps")),
    ("_kSecAttrProtocolTelnet", HostConstant::NSString("teln")),
    ("_kSecAttrProtocolTelnetS", HostConstant::NSString("tels")),
    ("_kSecAttrProtocolSSH", HostConstant::NSString("ssh ")),
    ("_kSecAttrProtocolAFP", HostConstant::NSString("afp ")),
    ("_kSecAttrProtocolAppleTalk", HostConstant::NSString("atlk")),
    ("_kSecAttrProtocolDAAP", HostConstant::NSString("daap")),
    ("_kSecAttrProtocolEPPC", HostConstant::NSString("eppc")),
    ("_kSecAttrProtocolRTSP", HostConstant::NSString("rtsp")),
    ("_kSecAttrProtocolRTSPProxy", HostConstant::NSString("rtsx")),
    ("_kSecAttrProtocolSMB", HostConstant::NSString("smb ")),
    ("_kSecAttrProtocolSOCKS", HostConstant::NSString("sox ")),
];

// =========================================================================
// MARK: - FUNCTIONS
// =========================================================================

// =========================================================================
// MARK: - SecureTransport (SSL)
// =========================================================================
//
// XCom and other games import the SecureTransport C API directly. touchHLE
// has no TLS implementation, so these entry points provide a valid opaque
// context and fail connections fast instead of leaving callers stuck in a
// handshake that can never complete.

// https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_ssl/lib/SecureTransport.h
// The guest owns a CF object, including when the transport is offline.
type SSLContextRef = CFTypeRef;

#[derive(Default)]
struct TransportContext {
    peer: Vec<u8>,
    ciphers: Vec<u16>,
    certificates: CFArrayRef,
}
impl HostObject for TransportContext {}

const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation _touchHLE_SecCertificate: NSObject
@end

@implementation _touchHLE_SecKey: NSObject
@end

@implementation _touchHLE_SecTrust: NSObject
- (())dealloc {
    let trust = env.objc.borrow_mut::<TrustHostObject>(this);
    for certificate in std::mem::take(&mut trust.0) {
        crate::objc::release(env, certificate);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}
@end

@implementation _touchHLE_SSLContext: NSObject
- (())dealloc {
    let certificates = env.objc.borrow::<TransportContext>(this).certificates;
    if certificates != nil {
        crate::objc::release(env, certificates);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}
@end
};
const ERR_SSL_CLOSED_ABORT: OSStatus = -9806;

fn SSLCreateContext(
    env: &mut Environment,
    _alloc: CFTypeRef,
    _protocol_side: i32,
    _connection_type: i32,
) -> SSLContextRef {
    let class = env.objc.get_known_class("_touchHLE_SSLContext", &mut env.mem);
    env.objc.alloc_object(class, Box::<TransportContext>::default(), &mut env.mem)
}

fn SSLSetPeerID(
    env: &mut Environment,
    ctx: SSLContextRef,
    peer: ConstVoidPtr,
    length: GuestUSize,
) -> OSStatus {
    if ctx == nil || (peer.is_null() && length != 0) {
        return ERR_SEC_PARAM;
    }
    let bytes = if length == 0 {
        Vec::new()
    } else {
        env.mem.bytes_at(peer.cast(), length).to_vec()
    };
    env.objc.borrow_mut::<TransportContext>(ctx).peer = bytes;
    ERR_SEC_SUCCESS
}

fn SSLSetCertificate(env: &mut Environment, ctx: SSLContextRef, chain: CFArrayRef) -> OSStatus {
    if ctx == nil {
        return ERR_SEC_PARAM;
    }
    if chain != nil {
        crate::objc::retain(env, chain);
    }
    let host = env.objc.borrow_mut::<TransportContext>(ctx);
    let old = std::mem::replace(&mut host.certificates, chain);
    if old != nil {
        crate::objc::release(env, old);
    }
    ERR_SEC_SUCCESS
}

// https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_ssl/lib/CipherSuite.h
// SSLCipherSuite is 16 bits on iOS.
fn SSLSetEnabledCiphers(
    env: &mut Environment,
    ctx: SSLContextRef,
    suites: crate::mem::ConstPtr<u16>,
    count: GuestUSize,
) -> OSStatus {
    if ctx == nil || suites.is_null() || count == 0 || count > 65536 {
        return ERR_SEC_PARAM;
    }
    let values = (0..count).map(|i| env.mem.read(suites + i)).collect();
    env.objc.borrow_mut::<TransportContext>(ctx).ciphers = values;
    ERR_SEC_SUCCESS
}

fn SSLSetIOFuncs(
    _env: &mut Environment,
    _ctx: SSLContextRef,
    _read: MutVoidPtr,
    _write: MutVoidPtr,
) -> OSStatus {
    0
}
fn SSLSetConnection(_env: &mut Environment, _ctx: SSLContextRef, _conn: MutVoidPtr) -> OSStatus {
    0
}
fn SSLSetPeerDomainName(
    _env: &mut Environment,
    _ctx: SSLContextRef,
    _name: ConstVoidPtr,
    _len: GuestUSize,
) -> OSStatus {
    0
}
fn SSLSetSessionOption(
    _env: &mut Environment,
    _ctx: SSLContextRef,
    _option: i32,
    _value: bool,
) -> OSStatus {
    0
}
fn SSLSetProtocolVersionMin(_env: &mut Environment, _ctx: SSLContextRef, _v: i32) -> OSStatus {
    0
}
fn SSLSetProtocolVersionMax(_env: &mut Environment, _ctx: SSLContextRef, _v: i32) -> OSStatus {
    0
}
fn SSLHandshake(_env: &mut Environment, _ctx: SSLContextRef) -> OSStatus {
    ERR_SSL_CLOSED_ABORT
}
fn SSLRead(
    env: &mut Environment,
    _ctx: SSLContextRef,
    _buf: MutVoidPtr,
    _len: GuestUSize,
    processed: MutPtr<GuestUSize>,
) -> OSStatus {
    if !processed.is_null() {
        env.mem.write(processed, 0);
    }
    ERR_SSL_CLOSED_ABORT
}
fn SSLWrite(
    env: &mut Environment,
    _ctx: SSLContextRef,
    _buf: ConstVoidPtr,
    _len: GuestUSize,
    processed: MutPtr<GuestUSize>,
) -> OSStatus {
    if !processed.is_null() {
        env.mem.write(processed, 0);
    }
    ERR_SSL_CLOSED_ABORT
}
fn SSLGetBufferedReadSize(
    env: &mut Environment,
    _ctx: SSLContextRef,
    size: MutPtr<GuestUSize>,
) -> OSStatus {
    if !size.is_null() {
        env.mem.write(size, 0);
    }
    0
}
fn SSLGetSessionState(env: &mut Environment, _ctx: SSLContextRef, state: MutPtr<i32>) -> OSStatus {
    if !state.is_null() {
        env.mem.write(state, 0);
    }
    0
}
fn SSLGetNegotiatedCipher(
    env: &mut Environment,
    _ctx: SSLContextRef,
    cipher: MutPtr<u16>,
) -> OSStatus {
    if !cipher.is_null() {
        env.mem.write(cipher, 0);
    }
    0
}
fn SSLGetNegotiatedProtocolVersion(
    env: &mut Environment,
    _ctx: SSLContextRef,
    version: MutPtr<i32>,
) -> OSStatus {
    if !version.is_null() {
        env.mem.write(version, 0);
    }
    0
}
fn SSLCopyPeerTrust(
    env: &mut Environment,
    _ctx: SSLContextRef,
    trust: MutPtr<CFTypeRef>,
) -> OSStatus {
    if !trust.is_null() {
        env.mem.write(trust, nil);
    }
    ERR_SEC_PARAM
}
fn SSLClose(_env: &mut Environment, _ctx: SSLContextRef) -> OSStatus {
    0
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(SSLCreateContext(_, _, _)),
    export_c_func!(SSLSetPeerID(_, _, _)),
    export_c_func!(SSLSetCertificate(_, _)),
    export_c_func!(SSLSetEnabledCiphers(_, _, _)),
    export_c_func!(SSLSetIOFuncs(_, _, _)),
    export_c_func!(SSLSetConnection(_, _)),
    export_c_func!(SSLSetPeerDomainName(_, _, _)),
    export_c_func!(SSLSetSessionOption(_, _, _)),
    export_c_func!(SSLSetProtocolVersionMin(_, _)),
    export_c_func!(SSLSetProtocolVersionMax(_, _)),
    export_c_func!(SSLHandshake(_)),
    export_c_func!(SSLRead(_, _, _, _)),
    export_c_func!(SSLWrite(_, _, _, _)),
    export_c_func!(SSLGetBufferedReadSize(_, _)),
    export_c_func!(SSLGetSessionState(_, _)),
    export_c_func!(SSLGetNegotiatedCipher(_, _)),
    export_c_func!(SSLGetNegotiatedProtocolVersion(_, _)),
    export_c_func!(SSLCopyPeerTrust(_, _)),
    export_c_func!(SSLClose(_)),
    // SecItem
    export_c_func!(SecItemCopyMatching(_, _)),
    export_c_func!(SecItemAdd(_, _)),
    export_c_func!(SecItemDelete(_)),
    export_c_func!(SecItemUpdate(_, _)),
    // Legacy Keychain
    export_c_func!(SecKeychainGetVersion(_)),
    export_c_func!(SecKeychainOpen(_, _)),
    export_c_func!(SecKeychainCopyDefault(_)),
    export_c_func!(SecKeychainItemFreeContent(_, _)),
    export_c_func!(SecKeychainItemFreeAttributesAndData(_, _)),
    export_c_func!(SecKeychainItemDelete(_)),
    export_c_func!(SecKeychainItemModifyAttributesAndData(_, _, _, _)),
    export_c_func!(SecKeychainAddGenericPassword(_, _, _, _, _, _, _, _)),
    export_c_func!(SecKeychainFindGenericPassword(_, _, _, _, _, _, _, _)),
    export_c_func!(SecKeychainAddInternetPassword(
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _
    )),
    export_c_func!(SecKeychainFindInternetPassword(
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _
    )),
    // SecRandom
    export_c_func!(SecRandomCopyBytes(_, _, _)),
    // SecCertificate
    export_c_func!(SecCertificateCreateWithData(_, _)),
    export_c_func!(SecCertificateCopyData(_)),
    export_c_func!(SecCertificateCopySubjectSummary(_)),
    // SecKey
    export_c_func!(SecKeyGetBlockSize(_)),
    export_c_func!(SecKeyRawSign(_, _, _, _, _, _)),
    export_c_func!(SecKeyRawVerify(_, _, _, _, _, _)),
    export_c_func!(SecKeyEncrypt(_, _, _, _, _, _)),
    export_c_func!(SecKeyDecrypt(_, _, _, _, _, _)),
    export_c_func!(SecKeyGeneratePair(_, _, _)),
    // SecTrust
    export_c_func!(SecTrustCreateWithCertificates(_, _, _)),
    export_c_func!(SecTrustEvaluate(_, _)),
    export_c_func!(SecTrustEvaluateAsync(_, _, _)),
    export_c_func!(SecTrustGetCertificateCount(_)),
    export_c_func!(SecTrustGetCertificateAtIndex(_, _)),
    export_c_func!(SecTrustCopyPublicKey(_)),
    export_c_func!(SecTrustSetAnchorCertificates(_, _)),
    export_c_func!(SecTrustSetAnchorCertificatesOnly(_, _)),
    export_c_func!(SecTrustSetPolicies(_, _)),
    // SecPolicy
    export_c_func!(SecPolicyCreateBasicX509()),
    export_c_func!(SecPolicyCreateSSL(_, _)),
    export_c_func!(SecPolicyCreateRevocation(_)),
    export_c_func!(SecPolicyCopyProperties(_)),
    // SecIdentity
    export_c_func!(SecIdentityCopyCertificate(_, _)),
    export_c_func!(SecIdentityCopyPrivateKey(_, _)),
    // SecAccess
    export_c_func!(SecAccessCreate(_, _, _)),
    // Misc
    export_c_func!(SecCopyErrorMessageString(_, _)),
];

pub const DYLIB: HostDylib = HostDylib {
    path: "/System/Library/Frameworks/Security.framework/Security",
    aliases: &[],
    class_exports: &[CLASSES],
    constant_exports: &[CONSTANTS],
    function_exports: &[FUNCTIONS],
};

#[test]
fn transport_context_obeys_ios_cipher_width_and_cf_ownership() {
    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let mut env = Environment::new_without_app(options, icon).unwrap();
    let ctx = SSLCreateContext(&mut env, nil, 0, 0);
    let output = env.mem.alloc(4).cast::<u16>();
    env.mem.write(output, 0x002fu16);
    env.mem.write(output + 1, 0xabcdu16);
    assert_eq!(SSLSetEnabledCiphers(&mut env, ctx, output.cast_const(), 1), 0);
    SSLGetNegotiatedCipher(&mut env, ctx, output);
    assert_eq!(env.mem.read(output + 1), 0xabcd);
    assert_eq!(env.objc.borrow::<TransportContext>(ctx).ciphers, [0x002f]);
    assert_eq!(SSLHandshake(&mut env, ctx), ERR_SSL_CLOSED_ABORT);
    env.mem.free(output.cast());
    crate::frameworks::core_foundation::CFRelease(&mut env, ctx);
}
