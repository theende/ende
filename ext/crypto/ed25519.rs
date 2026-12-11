// Copyright 2018-2026 the Deno authors. MIT license.

use aws_lc_rs::signature::Ed25519KeyPair;
use aws_lc_rs::signature::KeyPair;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use curve25519_dalek::edwards::CompressedEdwardsY;
use rand::RngCore;
use rand::rngs::OsRng;
use spki::der::Encode;
use spki::der::asn1::BitString;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum Ed25519Error {
  #[class("DOMExceptionOperationError")]
  #[error("Failed to export key")]
  FailedExport,
  #[class(generic)]
  #[error(transparent)]
  Der(#[from] spki::der::Error),
  #[class(generic)]
  #[error(transparent)]
  KeyRejected(#[from] aws_lc_rs::error::KeyRejected),
}

/// Rust-callable wrapper for [`op_crypto_generate_ed25519_keypair`]. Fills
/// the provided 32-byte buffers with a random Ed25519 keypair.
pub fn generate_ed25519_keypair(pkey: &mut [u8], pubkey: &mut [u8]) -> bool {
  let mut rng = OsRng;
  rng.fill_bytes(pkey);
  let pair = match Ed25519KeyPair::from_seed_unchecked(pkey) {
    Ok(p) => p,
    Err(_) => return false,
  };
  pubkey.copy_from_slice(pair.public_key().as_ref());
  true
}

/// Ed25519 raw sign. `seed` is the 32-byte raw private key,
/// `signature` is the 64-byte destination buffer. Returns `false` if
/// the seed is malformed. Called from
/// [`crate::subtle_sign::run`].
pub(crate) fn ed25519_sign_into(
  seed: &[u8],
  data: &[u8],
  signature: &mut [u8],
) -> bool {
  let pair = match Ed25519KeyPair::from_seed_unchecked(seed) {
    Ok(p) => p,
    Err(_) => return false,
  };
  signature.copy_from_slice(pair.sign(data).as_ref());
  true
}

/// Ed25519 verify. `pubkey` is the raw 32-byte public key. Called from
/// [`crate::subtle_verify::run`].
pub(crate) fn ed25519_verify(
  pubkey: &[u8],
  data: &[u8],
  signature: &[u8],
) -> bool {
  // (Ende only.) Per the Ed25519 verify operation of WebCrypto, return false
  // if the public key or the point R (the first half of the signature) is an
  // invalid point or a small-order element. A non-canonical encoding counts
  // as invalid, as for Ed448. Mixed-order points still verify, as the spec
  // and WPT require; Ed448 rejects those too (see libs/crypto/ed448.rs).
  if is_invalid_or_small_order(pubkey)
    || is_invalid_or_small_order(signature.get(..32).unwrap_or_default())
  {
    return false;
  }
  aws_lc_rs::signature::UnparsedPublicKey::new(
    &aws_lc_rs::signature::ED25519,
    pubkey,
  )
  .verify(data, signature)
  .is_ok()
}

/// Whether `point` doesn't decode to a point of the Ed25519 curve, or decodes
/// to one of its eight small-order points. curve25519-dalek decodes y modulo
/// p; RFC 8032 section 5.1.3 says decoding fails when y >= p, or when x is 0
/// and its sign bit is set, so an encoding that doesn't round-trip is invalid.
fn is_invalid_or_small_order(point: &[u8]) -> bool {
  let Ok(compressed) = CompressedEdwardsY::from_slice(point) else {
    return true;
  };
  compressed.decompress().is_none_or(|decoded| {
    decoded.is_small_order() || decoded.compress() != compressed
  })
}

// id-Ed25519 OBJECT IDENTIFIER ::= { 1 3 101 112 }
pub const ED25519_OID: const_oid::ObjectIdentifier =
  const_oid::ObjectIdentifier::new_unwrap("1.3.101.112");

pub(crate) fn export_spki_ed25519(
  pubkey: &[u8],
) -> Result<Vec<u8>, Ed25519Error> {
  let key_info = spki::SubjectPublicKeyInfo {
    algorithm: spki::AlgorithmIdentifierOwned {
      oid: ED25519_OID,
      parameters: None,
    },
    subject_public_key: BitString::from_bytes(pubkey)?,
  };
  key_info.to_der().map_err(|_| Ed25519Error::FailedExport)
}

pub(crate) fn export_pkcs8_ed25519(
  pkey: &[u8],
) -> Result<Vec<u8>, Ed25519Error> {
  use spki::der::Encode;
  let pk_info = pkcs8::PrivateKeyInfoRef {
    public_key: None,
    algorithm: pkcs8::AlgorithmIdentifierRef {
      oid: ED25519_OID,
      parameters: None,
    },
    private_key: spki::der::asn1::OctetStringRef::new(pkey)?,
  };
  let mut buf = Vec::new();
  pk_info.encode_to_vec(&mut buf)?;
  Ok(buf)
}

pub(crate) fn jwk_x_ed25519(pkey: &[u8]) -> Result<String, Ed25519Error> {
  let pair = Ed25519KeyPair::from_seed_unchecked(pkey)?;
  Ok(BASE64_URL_SAFE_NO_PAD.encode(pair.public_key().as_ref()))
}

// 'x' from Section 2 of RFC 8037
// https://www.rfc-editor.org/rfc/rfc8037#section-2

#[cfg(test)]
mod tests {
  use super::*;

  fn from_hex(value: &str) -> Vec<u8> {
    (0..value.len())
      .step_by(2)
      .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
      .collect()
  }

  // y = 3 is a point of the curve outside the small-order subgroup; encoded
  // as y + p, as RFC 8032 section 5.1.3 forbids, it decodes to the same point.
  #[test]
  fn rejects_non_canonical_encodings() {
    let canonical = from_hex(
      "0300000000000000000000000000000000000000000000000000000000000000",
    );
    let non_canonical = from_hex(
      "f0ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f",
    );
    assert!(!is_invalid_or_small_order(&canonical));
    assert!(is_invalid_or_small_order(&non_canonical));
  }

  // Every encoding with y >= p, with either sign bit.
  #[test]
  fn rejects_every_encoding_with_y_at_least_p() {
    for offset in 0u8..19 {
      for sign in [0x00, 0x80] {
        let mut point = [0xff; 32];
        point[0] = 0xed + offset;
        point[31] = 0x7f | sign;
        assert!(is_invalid_or_small_order(&point), "{offset} {sign}");
      }
    }
  }
}
