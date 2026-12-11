// Copyright 2018-2026 the Deno authors. MIT license.

// (Ende only.) WebCrypto Ed448, from the Secure Curves in the Web
// Cryptography API draft (https://wicg.github.io/webcrypto-secure-curves/).

use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use ende_crypto_provider::ed448;
use rand::RngCore;
use rand::rngs::OsRng;
use spki::der::Encode;
use spki::der::asn1::BitString;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum Ed448Error {
  #[class("DOMExceptionOperationError")]
  #[error("Failed to export key")]
  FailedExport,
  #[class("DOMExceptionDataError")]
  #[error("Invalid key data")]
  InvalidKeyLength,
  #[class(generic)]
  #[error(transparent)]
  Der(#[from] spki::der::Error),
}

/// Generate a random 57-byte Ed448 private key into `pkey` and write its
/// 57-byte public key into `pubkey` (RFC 8032 section 5.2.5).
pub fn generate_ed448_keypair(pkey: &mut [u8], pubkey: &mut [u8]) {
  let mut rng = OsRng;
  rng.fill_bytes(pkey);
  let public_key =
    ed448::public_key(pkey).expect("Expected byteLength 57 for Ed448");
  pubkey.copy_from_slice(&public_key);
}

/// Ed448 sign. `seed` is the 57-byte raw private key. `None` if the key is
/// malformed or `context` is longer than 255 bytes.
pub(crate) fn ed448_sign(
  seed: &[u8],
  context: &[u8],
  data: &[u8],
) -> Option<Vec<u8>> {
  ed448::sign(seed, context, data).map(|signature| signature.to_vec())
}

/// Ed448 verify. `pubkey` is the raw 57-byte public key. Per the Ed448
/// verify operation, false if the public key or the point R (the first half
/// of the signature) is an invalid point or a small-order element.
pub(crate) fn ed448_verify(
  pubkey: &[u8],
  context: &[u8],
  data: &[u8],
  signature: &[u8],
) -> bool {
  ed448::verify(pubkey, context, data, signature)
}

// id-Ed448 OBJECT IDENTIFIER ::= { 1 3 101 113 }
pub const ED448_OID: const_oid::ObjectIdentifier =
  const_oid::ObjectIdentifier::new_unwrap("1.3.101.113");

pub(crate) fn export_spki_ed448(pubkey: &[u8]) -> Result<Vec<u8>, Ed448Error> {
  let key_info = spki::SubjectPublicKeyInfo {
    algorithm: spki::AlgorithmIdentifierRef {
      oid: ED448_OID,
      parameters: None,
    },
    subject_public_key: BitString::from_bytes(pubkey)?,
  };
  key_info.to_der().map_err(|_| Ed448Error::FailedExport)
}

pub(crate) fn export_pkcs8_ed448(pkey: &[u8]) -> Result<Vec<u8>, Ed448Error> {
  use spki::der::Encode;
  let pk_info = pkcs8::PrivateKeyInfoRef {
    public_key: None,
    algorithm: pkcs8::AlgorithmIdentifierRef {
      oid: ED448_OID,
      parameters: None,
    },
    private_key: spki::der::asn1::OctetStringRef::new(pkey)?,
  };
  let mut buf = Vec::new();
  pk_info.encode_to_vec(&mut buf)?;
  Ok(buf)
}

/// Base64url public key ("x", RFC 8037 section 2) for the private key `pkey`.
pub(crate) fn jwk_x_ed448(pkey: &[u8]) -> Result<String, Ed448Error> {
  use base64::Engine;
  let public_key =
    ed448::public_key(pkey).ok_or(Ed448Error::InvalidKeyLength)?;
  Ok(BASE64_URL_SAFE_NO_PAD.encode(public_key))
}
