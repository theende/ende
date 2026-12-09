// Copyright 2018-2026 the Deno authors. MIT license.

//! `SubtleCrypto.deriveKey()` body in Rust.
//!
//! Compose path: validates the `baseKey` algorithm match + `deriveKey`
//! usage, runs the `deriveBits` synchronously off the v8 stack via
//! [`crate::subtle_derive_bits::run`], then mints the derived `CryptoKey`
//! through the Rust `raw-secret` import path
//! ([`crate::subtle_import_key::import_raw_secret`]).

use deno_error::JsErrorBox;
use ende_core::ToV8;
use ende_core::v8;

use crate::CryptoError;
use crate::algorithm::compute_key_length;
use crate::subtle_derive_bits::SubtleDeriveBitsParams;
use crate::subtle_import_key::ImportAlgorithm;
use crate::subtle_import_key::SecretKeyParts;
use crate::subtle_import_key::import_raw_secret;
use crate::subtle_key::SubtleKey;

/// The derived key after the import step, which ran in the op body so its
/// errors keep their class. (Ende only.) Upstream imported the key while
/// converting the op result, where any error became a TypeError.
pub struct DerivedKey(SecretKeyParts);

impl<'a> ToV8<'a> for DerivedKey {
  type Error = std::convert::Infallible;

  fn to_v8(
    self,
    scope: &mut v8::PinScope<'a, '_>,
  ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
    Ok(self.0.into_crypto_key(scope).into())
  }
}

/// (Ende only.) deriveKey normalizes `derivedKeyType` for "get key length"
/// before it looks at `baseKey`. For AES that is AesDerivedKeyParams, whose
/// `length` is required, so a missing one is a Web IDL TypeError. Upstream
/// threw an OperationError, after the `baseKey` checks.
pub fn check_key_length_params(
  derived: &ImportAlgorithm,
) -> Result<(), CryptoError> {
  match derived.name.as_str() {
    "AES-CTR" | "AES-CBC" | "AES-GCM" | "AES-KW" | "AES-OCB"
      if derived.length.is_none() =>
    {
      Err(CryptoError::Other(JsErrorBox::type_error(
        "required dictionary member 'length'",
      )))
    }
    _ => Ok(()),
  }
}

/// Resolve the per-algorithm derived-key length used to feed `deriveBits`.
/// Mirrors the legacy JS `op_crypto_get_key_length(name, length, hash)`
/// call after the `normalizeAlgorithm(..., "get key length")` step.
pub fn key_length_for(
  derived: &ImportAlgorithm,
) -> Result<Option<u32>, CryptoError> {
  compute_key_length(
    &derived.name,
    derived.length,
    derived.hash_name.as_deref(),
  )
  .map_err(|e| CryptoError::Other(JsErrorBox::from_err(e)))
}

pub fn check_base_key(
  params: &SubtleDeriveBitsParams,
  base_key: &SubtleKey,
) -> Result<(), CryptoError> {
  if params.canonical_name() != base_key.algorithm_name {
    return Err(CryptoError::Other(JsErrorBox::new(
      "DOMExceptionInvalidAccessError",
      format!("Invalid algorithm name: {}", params.canonical_name()),
    )));
  }
  if !base_key.has_usage("deriveKey") {
    return Err(CryptoError::Other(JsErrorBox::new(
      "DOMExceptionInvalidAccessError",
      "'baseKey' usages does not contain 'deriveKey'",
    )));
  }
  Ok(())
}

/// The import step of deriveKey: import `bits` as "raw-secret" with the
/// derived key type, then "If the [[type]] internal slot of result is
/// "secret" or "private" and usages is empty, then throw a SyntaxError."
/// (Ende only.) Upstream skipped the usages step.
pub fn run(
  bits: Vec<u8>,
  derived_algorithm: &ImportAlgorithm,
  extractable: bool,
  usages: &[String],
) -> Result<DerivedKey, CryptoError> {
  let parts = import_raw_secret(derived_algorithm, bits, extractable, usages)?;
  if usages.is_empty() {
    return Err(CryptoError::Other(JsErrorBox::new(
      "DOMExceptionSyntaxError",
      "Invalid key usage",
    )));
  }
  Ok(DerivedKey(parts))
}
