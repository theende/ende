// Copyright 2018-2026 the Deno authors. MIT license.

//! Structured-clone support for `CryptoKey`.
//!
//! A key is written natively (see `ende_core::NativeCloneHandler`): the
//! bytes are built from the key's Rust state and read back by Rust, so no
//! property or function of a key gives its material to script, and clone
//! data can't be written from script. The bytes are still checked against
//! the shapes the constructors in this crate can produce
//! ([`validate_key_shape`]) before a key is rebuilt.

use ende_core::NativeCloneHandler;
use ende_core::OpState;
use ende_core::cppgc::try_unwrap_cppgc_object;
use ende_core::register_native_clone_handler;
use ende_core::v8;

use crate::CryptoError;
use crate::crypto_key::CryptoKey;
use crate::crypto_key::CryptoKeyType;
use crate::make_key::AlgorithmDict;
use crate::make_key::make_crypto_key;
use crate::shared::RawKeyData;

/// The handler's id in serialized bytes.
const CRYPTO_KEY_CLONE_ID: u32 = 1;

/// Registers how a `CryptoKey` is cloned. Called from the extension's
/// `state` hook.
pub fn register(state: &mut OpState) {
  register_native_clone_handler(
    state,
    NativeCloneHandler {
      id: CRYPTO_KEY_CLONE_ID,
      is_instance,
      write,
      read,
    },
  );
}

fn is_instance<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  object: v8::Local<'s, v8::Object>,
) -> bool {
  try_unwrap_cppgc_object::<CryptoKey>(scope, object.into()).is_some()
}

fn write<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  object: v8::Local<'s, v8::Object>,
) -> Option<Vec<u8>> {
  let key = try_unwrap_cppgc_object::<CryptoKey>(scope, object.into())?;
  let mut w = Writer::default();
  w.u8(match key.key_type() {
    CryptoKeyType::Public => 0,
    CryptoKeyType::Private => 1,
    CryptoKeyType::Secret => 2,
  });
  w.u8(u8::from(key.extractable_()));
  w.u32(u32::try_from(key.usage_names().len()).ok()?);
  for usage in key.usage_names() {
    w.bytes(usage.as_bytes());
  }
  let alg = key.algorithm_dict();
  w.bytes(alg.name.as_bytes());
  w.opt_u32(alg.length);
  w.opt_bytes(alg.hash_name.as_deref().map(str::as_bytes));
  w.opt_bytes(alg.named_curve.as_deref().map(str::as_bytes));
  w.opt_u32(alg.modulus_length);
  w.opt_bytes(alg.public_exponent.as_deref());
  match key.data() {
    RawKeyData::Raw(d) => {
      w.u8(0);
      w.bytes(d);
    }
    RawKeyData::Secret(d) => {
      w.u8(1);
      w.bytes(d);
    }
    RawKeyData::Private(d) => {
      w.u8(2);
      w.bytes(d);
    }
    RawKeyData::Public(d) => {
      w.u8(3);
      w.bytes(d);
    }
    RawKeyData::SeededPrivate { seed, private_key } => {
      w.u8(4);
      w.opt_bytes(seed.as_deref());
      w.bytes(private_key);
    }
  }
  Some(w.0)
}

fn read<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  bytes: &[u8],
) -> Option<v8::Local<'s, v8::Object>> {
  let (key_type, extractable, usages, alg, raw) = decode(bytes)?;
  validate_key_shape(key_type, &usages, &alg, &raw).ok()?;
  let usages: Vec<&str> = usages.iter().map(String::as_str).collect();
  Some(make_crypto_key(
    scope,
    key_type,
    extractable,
    &usages,
    alg,
    raw,
  ))
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
  fn u8(&mut self, v: u8) {
    self.0.push(v);
  }

  fn u32(&mut self, v: u32) {
    self.0.extend_from_slice(&v.to_le_bytes());
  }

  fn bytes(&mut self, v: &[u8]) {
    // Lengths of key material and names are far below 4 GiB.
    self.u32(v.len() as u32);
    self.0.extend_from_slice(v);
  }

  fn opt_u32(&mut self, v: Option<u32>) {
    self.u8(u8::from(v.is_some()));
    if let Some(v) = v {
      self.u32(v);
    }
  }

  fn opt_bytes(&mut self, v: Option<&[u8]>) {
    self.u8(u8::from(v.is_some()));
    if let Some(v) = v {
      self.bytes(v);
    }
  }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
  fn take(&mut self, n: usize) -> Option<&'a [u8]> {
    let (head, tail) = self.0.split_at_checked(n)?;
    self.0 = tail;
    Some(head)
  }

  fn u8(&mut self) -> Option<u8> {
    Some(self.take(1)?[0])
  }

  fn flag(&mut self) -> Option<bool> {
    match self.u8()? {
      0 => Some(false),
      1 => Some(true),
      _ => None,
    }
  }

  fn u32(&mut self) -> Option<u32> {
    Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
  }

  fn bytes(&mut self) -> Option<&'a [u8]> {
    let len = self.u32()? as usize;
    self.take(len)
  }

  fn string(&mut self) -> Option<String> {
    String::from_utf8(self.bytes()?.to_vec()).ok()
  }

  fn opt_u32(&mut self) -> Option<Option<u32>> {
    if self.flag()? {
      Some(Some(self.u32()?))
    } else {
      Some(None)
    }
  }

  fn opt_string(&mut self) -> Option<Option<String>> {
    if self.flag()? {
      Some(Some(self.string()?))
    } else {
      Some(None)
    }
  }

  fn opt_bytes(&mut self) -> Option<Option<Vec<u8>>> {
    if self.flag()? {
      Some(Some(self.bytes()?.to_vec()))
    } else {
      Some(None)
    }
  }
}

type KeyParts = (CryptoKeyType, bool, Vec<String>, AlgorithmDict, RawKeyData);

fn decode(bytes: &[u8]) -> Option<KeyParts> {
  let mut r = Reader(bytes);
  let key_type = match r.u8()? {
    0 => CryptoKeyType::Public,
    1 => CryptoKeyType::Private,
    2 => CryptoKeyType::Secret,
    _ => return None,
  };
  let extractable = r.flag()?;
  let usage_count = r.u32()? as usize;
  // Each usage takes at least its length prefix.
  if usage_count > r.0.len() / 4 {
    return None;
  }
  let mut usages = Vec::with_capacity(usage_count);
  for _ in 0..usage_count {
    usages.push(r.string()?);
  }
  let alg = AlgorithmDict {
    name: r.string()?,
    length: r.opt_u32()?,
    hash_name: r.opt_string()?,
    named_curve: r.opt_string()?,
    modulus_length: r.opt_u32()?,
    public_exponent: r.opt_bytes()?,
  };
  let raw = match r.u8()? {
    0 => RawKeyData::Raw(r.bytes()?.into()),
    1 => RawKeyData::Secret(r.bytes()?.into()),
    2 => RawKeyData::Private(r.bytes()?.into()),
    3 => RawKeyData::Public(r.bytes()?.into()),
    4 => RawKeyData::SeededPrivate {
      seed: r.opt_bytes()?.map(Vec::into_boxed_slice),
      private_key: r.bytes()?.into(),
    },
    _ => return None,
  };
  if !r.0.is_empty() {
    return None;
  }
  Some((key_type, extractable, usages, alg, raw))
}

fn data_error(msg: &str) -> CryptoError {
  crate::subtle_import_key::data_error(msg.to_string())
}

#[derive(Clone, Copy, PartialEq)]
enum Family {
  Symmetric,
  Rsa,
  Ec,
  Okp(usize),
  Composite,
}

const SIGN_VERIFY: &[&str] = &["sign", "verify"];
const SYMMETRIC_CIPHER: &[&str] =
  &["encrypt", "decrypt", "wrapKey", "unwrapKey"];
const DERIVE: &[&str] = &["deriveKey", "deriveBits"];

/// Check that the decoded clone data describes a key that the constructors
/// in this crate can produce: the algorithm, key type, key data variant,
/// fixed lengths and usages must all agree. Anything else is rejected.
fn validate_key_shape(
  key_type: crate::crypto_key::CryptoKeyType,
  usages: &[String],
  alg: &AlgorithmDict,
  raw: &RawKeyData,
) -> Result<(), CryptoError> {
  use crate::crypto_key::CryptoKeyType as T;
  let name = alg.name.as_str();
  let (family, allowed): (Family, &[&str]) = match (name, key_type) {
    ("HMAC" | "KMAC128" | "KMAC256", T::Secret) => {
      (Family::Symmetric, SIGN_VERIFY)
    }
    ("AES-CBC" | "AES-CTR" | "AES-GCM" | "AES-OCB", T::Secret)
    | ("ChaCha20-Poly1305", T::Secret) => (Family::Symmetric, SYMMETRIC_CIPHER),
    ("AES-KW", T::Secret) => (Family::Symmetric, &["wrapKey", "unwrapKey"]),
    ("HKDF" | "PBKDF2" | "Argon2d" | "Argon2i" | "Argon2id", T::Secret) => {
      (Family::Symmetric, DERIVE)
    }
    ("RSASSA-PKCS1-v1_5" | "RSA-PSS", T::Private) => (Family::Rsa, &["sign"]),
    ("RSASSA-PKCS1-v1_5" | "RSA-PSS", T::Public) => (Family::Rsa, &["verify"]),
    ("RSA-OAEP", T::Private) => (Family::Rsa, &["decrypt", "unwrapKey"]),
    ("RSA-OAEP", T::Public) => (Family::Rsa, &["encrypt", "wrapKey"]),
    ("ECDSA", T::Private) => (Family::Ec, &["sign"]),
    ("ECDSA", T::Public) => (Family::Ec, &["verify"]),
    ("ECDH", T::Private | T::Public) => (Family::Ec, DERIVE),
    ("Ed25519", T::Private) => (Family::Okp(32), &["sign"]),
    ("Ed25519", T::Public) => (Family::Okp(32), &["verify"]),
    ("Ed448", T::Private) => (Family::Okp(57), &["sign"]),
    ("Ed448", T::Public) => (Family::Okp(57), &["verify"]),
    ("X25519", T::Private | T::Public) => (Family::Okp(32), DERIVE),
    ("X448", T::Private | T::Public) => (Family::Okp(56), DERIVE),
    (n, T::Private) if is_ml_dsa(n) || is_slh_dsa(n) => {
      (Family::Composite, &["sign"])
    }
    (n, T::Public) if is_ml_dsa(n) || is_slh_dsa(n) => {
      (Family::Composite, &["verify"])
    }
    (n, T::Private) if is_ml_kem(n) => {
      (Family::Composite, &["decapsulateKey", "decapsulateBits"])
    }
    (n, T::Public) if is_ml_kem(n) => {
      (Family::Composite, &["encapsulateKey", "encapsulateBits"])
    }
    _ => {
      return Err(data_error("Unsupported algorithm or key type"));
    }
  };
  if !usages.iter().all(|u| allowed.contains(&u.as_str())) {
    return Err(data_error("Invalid key usages"));
  }
  let ok = match (family, raw) {
    (Family::Symmetric, RawKeyData::Secret(d) | RawKeyData::Raw(d)) => {
      match name {
        "AES-CBC" | "AES-CTR" | "AES-GCM" | "AES-OCB" | "AES-KW" => {
          matches!(d.len(), 16 | 24 | 32)
            && alg.length == u32::try_from(d.len() * 8).ok()
        }
        "ChaCha20-Poly1305" => d.len() == 32,
        "HMAC" => matches!(
          alg.hash_name.as_deref(),
          Some(
            "SHA-1"
              | "SHA-256"
              | "SHA-384"
              | "SHA-512"
              | "SHA3-256"
              | "SHA3-384"
              | "SHA3-512"
          )
        ),
        _ => true,
      }
    }
    // A public key holds only public data, a private key private data.
    (Family::Rsa, RawKeyData::Private(_)) => key_type == T::Private,
    (Family::Rsa, RawKeyData::Public(_)) => key_type == T::Public,
    (Family::Ec, RawKeyData::Private(_)) => {
      key_type == T::Private && is_ec_curve(alg)
    }
    (Family::Ec, RawKeyData::Public(_)) => {
      key_type == T::Public && is_ec_curve(alg)
    }
    (
      Family::Okp(len),
      RawKeyData::Raw(d) | RawKeyData::Private(d) | RawKeyData::Public(d),
    ) => d.len() == len,
    (Family::Composite, RawKeyData::SeededPrivate { .. }) => {
      key_type == T::Private
    }
    (Family::Composite, RawKeyData::Raw(_) | RawKeyData::Public(_)) => {
      key_type == T::Public
    }
    _ => false,
  };
  if ok {
    Ok(())
  } else {
    Err(data_error("Invalid key data"))
  }
}

fn is_ec_curve(alg: &AlgorithmDict) -> bool {
  matches!(
    alg.named_curve.as_deref(),
    Some("P-256" | "P-384" | "P-521")
  )
}

fn is_ml_kem(name: &str) -> bool {
  matches!(name, "ML-KEM-512" | "ML-KEM-768" | "ML-KEM-1024")
}

fn is_ml_dsa(name: &str) -> bool {
  matches!(name, "ML-DSA-44" | "ML-DSA-65" | "ML-DSA-87")
}

fn is_slh_dsa(name: &str) -> bool {
  crate::slhdsa::variant_from_name(name).is_some()
}
