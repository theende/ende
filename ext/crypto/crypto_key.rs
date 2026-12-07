// Copyright 2018-2026 the Deno authors. MIT license.

//! WebCrypto `CryptoKey` as a cppgc-wrapped Rust object.
//!
//! The class identity (`CryptoKey`, `CryptoKey.prototype`) and the per-key
//! state -- `type`, `extractable`, `algorithm`, `usages` and the key
//! material -- all live on this Rust struct. The JS shim only attaches the
//! inspector hook to the prototype. Every decision the crate makes about a
//! key reads this Rust state, never the `algorithm` and `usages` objects
//! script can see. Structured clone is native, see [`crate::key_clone`]:
//! nothing on a key gives its material to script.

use std::ffi::CStr;

use ende_core::GarbageCollected;
use ende_core::op2;
use ende_core::v8;
use ende_core::webidl::WebIdlInterfaceConverter;

use crate::make_key::AlgorithmDict;
use crate::shared::RawKeyData;
use crate::shared::SharedError;

/// `CryptoKey.type` — the lowercase string returned by the `type` getter.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CryptoKeyType {
  Public,
  Private,
  Secret,
}

impl CryptoKeyType {
  fn as_str(self) -> &'static str {
    match self {
      Self::Public => "public",
      Self::Private => "private",
      Self::Secret => "secret",
    }
  }
}

pub struct CryptoKey {
  key_type: CryptoKeyType,
  extractable: bool,
  /// The frozen-array of `KeyUsage` strings returned by the `usages` getter.
  /// Stored as `v8::Global` so the getter satisfies `SameObject` per spec.
  usages: v8::Global<v8::Value>,
  /// The algorithm dictionary returned by the `algorithm` getter (also
  /// `SameObject`).
  algorithm: v8::Global<v8::Value>,
  /// What `usages` and `algorithm` hold. Operations and structured clone
  /// read these, not the objects above.
  usage_names: Vec<String>,
  algorithm_dict: AlgorithmDict,
  /// The key material. No JS object refers to it.
  data: RawKeyData,
}

impl WebIdlInterfaceConverter for CryptoKey {
  const NAME: &'static str = "CryptoKey";
}

// SAFETY: All v8 values are stored in `v8::Global`, which is its own
// strong root for V8's GC; cppgc has no Rust-side fields to trace.
unsafe impl GarbageCollected for CryptoKey {
  fn trace(&self, _visitor: &mut v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static CStr {
    c"CryptoKey"
  }
}

#[op2]
impl CryptoKey {
  /// `new CryptoKey()` is illegal per the WebCrypto spec.
  #[constructor]
  #[cppgc]
  fn constructor(_: bool) -> Result<CryptoKey, SharedError> {
    Err(SharedError::IllegalConstructor)
  }

  #[getter]
  #[string]
  #[rename("type")]
  fn r#type(&self) -> &'static str {
    self.key_type.as_str()
  }

  #[getter]
  fn extractable(&self) -> bool {
    self.extractable
  }

  #[getter]
  fn usages<'s>(
    &self,
    scope: &mut v8::PinScope<'s, '_>,
  ) -> v8::Local<'s, v8::Value> {
    v8::Local::new(scope, &self.usages)
  }

  #[getter]
  fn algorithm<'s>(
    &self,
    scope: &mut v8::PinScope<'s, '_>,
  ) -> v8::Local<'s, v8::Value> {
    v8::Local::new(scope, &self.algorithm)
  }
}

#[allow(
  dead_code,
  reason = "wired up incrementally as each SubtleCrypto method moves into Rust"
)]
impl CryptoKey {
  pub fn key_type(&self) -> CryptoKeyType {
    self.key_type
  }

  pub fn extractable_(&self) -> bool {
    self.extractable
  }

  pub fn usage_names(&self) -> &[String] {
    &self.usage_names
  }

  pub fn algorithm_dict(&self) -> &AlgorithmDict {
    &self.algorithm_dict
  }

  pub fn data(&self) -> &RawKeyData {
    &self.data
  }

  /// Membership test for the usages. Spec callers use this to enforce the
  /// "valid usage" InvalidAccessError throw on every method that takes a
  /// key.
  pub fn has_usage(&self, usage: &str) -> bool {
    self.usage_names.iter().any(|u| u == usage)
  }
}

impl CryptoKey {
  /// Construct a `CryptoKey` from its slot values. Used by the Rust-side
  /// `make_crypto_key` helper that replaces the legacy JS `constructKey`.
  #[allow(
    clippy::too_many_arguments,
    reason = "one argument per slot of the key"
  )]
  pub fn from_parts(
    scope: &mut v8::PinScope<'_, '_>,
    key_type: CryptoKeyType,
    extractable: bool,
    usages: v8::Local<v8::Value>,
    algorithm: v8::Local<v8::Value>,
    usage_names: Vec<String>,
    algorithm_dict: AlgorithmDict,
    data: RawKeyData,
  ) -> Self {
    Self {
      key_type,
      extractable,
      usages: v8::Global::new(scope, usages),
      algorithm: v8::Global::new(scope, algorithm),
      usage_names,
      algorithm_dict,
      data,
    }
  }
}
