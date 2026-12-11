// Copyright 2018-2026 the Deno authors. MIT license.

use std::num::NonZeroU32;

use aws_lc_rs::hkdf;
use aws_lc_rs::hmac::Algorithm as HmacAlgorithm;
use aws_lc_rs::hmac::Key as HmacKey;
use aws_lc_rs::pbkdf2;
use deno_error::JsErrorBox;
use ende_core::OpState;
use ende_core::convert::Uint8Array;
use ende_core::op2;
use p256::ecdsa::Signature as P256Signature;
use p256::ecdsa::SigningKey as P256SigningKey;
use p256::ecdsa::VerifyingKey as P256VerifyingKey;
use p256::elliptic_curve::sec1::FromSec1Point;
use p384::ecdsa::Signature as P384Signature;
use p384::ecdsa::SigningKey as P384SigningKey;
use p384::ecdsa::VerifyingKey as P384VerifyingKey;
use p521::ecdsa::Signature as P521Signature;
use p521::ecdsa::SigningKey as P521SigningKey;
use p521::ecdsa::VerifyingKey as P521VerifyingKey;
use pkcs8::DecodePrivateKey;
pub use rand;
use rand::SeedableRng;
use rand::rngs::StdRng;
use rsa::PrivateKey as RsaPrivateKey;
use rsa::Pss;
use rsa::PublicKey as RsaPublicKey;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::sha2::Digest as RsaDigest;
use rsa::signature::SignatureEncoding;
use rsa::signature::Verifier;
use rsa::traits::SignatureScheme;
use serde::Deserialize;
use sha2::Digest;
use sha3::Sha3_256;
use sha3::Sha3_384;
use sha3::Sha3_512;
use signature::hazmat::PrehashSigner;
use signature::hazmat::PrehashVerifier;

mod aes_ctr;
mod algorithm;
mod crypto;
mod crypto_key;
mod decrypt;
mod digest;
mod ed25519;
mod ed448;
mod encrypt;
mod export_key;
mod gcm;
mod generate_key;
mod import_key;
mod key;
mod key_clone;
mod make_key;
mod mldsa;
mod mlkem;
mod shared;
mod slhdsa;
mod subtle_crypto;
mod subtle_decrypt;
mod subtle_derive_bits;
mod subtle_derive_key;
mod subtle_encapsulate;
mod subtle_encapsulate_key;
mod subtle_encrypt;
mod subtle_export_key;
mod subtle_generate_key;
mod subtle_get_public_key;
mod subtle_import_key;
mod subtle_key;
mod subtle_sign;
mod subtle_verify;
mod subtle_wrap_key;
mod x25519;
mod x448;

pub use crate::decrypt::DecryptError;
pub use crate::ed448::Ed448Error;
pub use crate::ed25519::Ed25519Error;
pub use crate::encrypt::EncryptError;
pub use crate::export_key::ExportKeyError;
pub use crate::generate_key::GenerateKeyError;
pub use crate::import_key::ImportKeyError;
use crate::key::Algorithm;
use crate::key::CryptoHash;
use crate::key::CryptoNamedCurve;
use crate::key::HkdfOutput;
pub use crate::mldsa::MlDsaError;
pub use crate::mlkem::MlKemError;
pub use crate::shared::RawKeyData;
pub use crate::shared::SharedError;
use crate::shared::rsa_hash_dispatch;
pub use crate::x448::X448Error;
pub use crate::x25519::X25519Error;

#[op2(fast)]
fn op_crypto_is_seeded(state: &OpState) -> bool {
  state.try_borrow::<StdRng>().is_some()
}

// WebCrypto entry points are implemented as methods on the
// `Crypto`/`SubtleCrypto`/`CryptoKey` cppgc classes registered below under
// `objects`. The standalone ops select the seeded `randomUUID` path once when
// the runtime mints its Crypto singleton and refill the normal path's UUID
// batch. The per-algorithm helpers
// (`subtle_*::run`, `import_key_inner`, `export_key_inner`, etc.) are
// pure-Rust and called directly from those method bodies.
ende_core::extension!(ende_crypto,
  deps = [ ende_webidl, ende_web ],
  ops = [
    crypto::op_crypto_random_uuid_batch,
    op_crypto_is_seeded,
  ],
  objects = [
    crypto::Crypto,
    subtle_crypto::SubtleCrypto,
    crypto_key::CryptoKey,
  ],
  lazy_loaded_js = [ "00_crypto.js" ],
  options = {
    maybe_seed: Option<u64>,
  },
  state = |state, options| {
    if let Some(seed) = options.maybe_seed {
      state.put(StdRng::seed_from_u64(seed));
    }
    key_clone::register(state);
  },
);

fn signature_error_source(error: &signature::Error) -> String {
  std::error::Error::source(error)
    .map(|source| format!(": {source}"))
    .unwrap_or_default()
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum CryptoError {
  #[class(inherit)]
  #[error(transparent)]
  General(
    #[from]
    #[inherit]
    SharedError,
  ),
  #[class(inherit)]
  #[error(transparent)]
  JoinError(
    #[from]
    #[inherit]
    tokio::task::JoinError,
  ),
  #[class(generic)]
  #[error(transparent)]
  Der(#[from] rsa::pkcs1::der::Error),
  #[class(type)]
  #[error("Missing argument hash")]
  MissingArgumentHash,
  #[class(type)]
  #[error("Missing argument saltLength")]
  MissingArgumentSaltLength,
  // (Ende only.) NotSupportedError, not TypeError: an algorithm the operation
  // doesn't implement.
  #[class("DOMExceptionNotSupportedError")]
  #[error("unsupported algorithm")]
  UnsupportedAlgorithm,
  #[class(generic)]
  #[error(transparent)]
  KeyRejected(#[from] aws_lc_rs::error::KeyRejected),
  // (Ende only.) The variants from here to `DecodePrivateKey` are failures
  // while performing an operation, which WebCrypto makes an OperationError
  // ("If performing the operation results in an error, then throw an
  // OperationError"), not a plain Error or TypeError.
  #[class("DOMExceptionOperationError")]
  #[error(transparent)]
  RSA(#[from] rsa::Error),
  #[class("DOMExceptionOperationError")]
  #[error(transparent)]
  Pkcs1(#[from] rsa::pkcs1::Error),
  // (Ende only.) `signature` 3 no longer prints its source ("message too
  // long"), so the message adds it back. RSA and ECDSA share this error.
  #[class("DOMExceptionOperationError")]
  #[error("signature error{}", signature_error_source(.0))]
  Signature(#[from] signature::Error),
  #[class("DOMExceptionOperationError")]
  #[error(transparent)]
  Unspecified(#[from] aws_lc_rs::error::Unspecified),
  #[class("DOMExceptionOperationError")]
  #[error("Invalid key format")]
  InvalidKeyFormat,
  #[class("DOMExceptionOperationError")]
  #[error("Unexpected error decoding private key")]
  DecodePrivateKey,
  #[class(type)]
  #[error("Missing argument publicKey")]
  MissingArgumentPublicKey,
  #[class(type)]
  #[error("Missing argument namedCurve")]
  MissingArgumentNamedCurve,
  #[class(type)]
  #[error("Missing argument info")]
  MissingArgumentInfo,
  #[class("DOMExceptionOperationError")]
  #[error("The length provided for HKDF is too large")]
  HKDFLengthTooLarge,
  #[class(generic)]
  #[error(transparent)]
  Base64Decode(#[from] base64::DecodeError),
  // (Ende only.) AES-KW "wrap key": "If plaintext is not a multiple of 64
  // bits in length, then throw an OperationError."
  #[class("DOMExceptionOperationError")]
  #[error("Data must be multiple of 8 bytes")]
  DataInvalidSize,
  // (Ende only.) OperationError, as for the variants above.
  #[class("DOMExceptionOperationError")]
  #[error("Invalid key length")]
  InvalidKeyLength,
  #[class("DOMExceptionOperationError")]
  #[error("encryption error")]
  EncryptionError,
  #[class("DOMExceptionOperationError")]
  #[error("decryption error - integrity check failed")]
  DecryptionError,
  #[class("DOMExceptionOperationError")]
  #[error("Invalid XOF parameters")]
  InvalidXofParameters,
  #[class("DOMExceptionQuotaExceededError")]
  #[error(
    "The ArrayBufferView's byte length ({0}) exceeds the number of bytes of entropy available via this API (65536)"
  )]
  ArrayBufferViewLengthExceeded(usize),
  #[class("DOMExceptionTypeMismatchError")]
  #[error("The provided value is not an integer-type TypedArray")]
  TypedArrayNotInteger,
  #[class("DOMExceptionNotSupportedError")]
  #[error("Algorithm '{0}' is not supported")]
  UnsupportedDigestAlgorithm(String),
  #[class(generic)]
  #[error("failed to allocate UUID string")]
  UuidStringAllocation,
  #[class(inherit)]
  #[error(transparent)]
  Other(
    #[from]
    #[inherit]
    JsErrorBox,
  ),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyFormat {
  Raw,
  Pkcs8,
  Spki,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyType {
  Secret,
  Private,
  Public,
}

/// Owned key material handed to the sign/verify/derive ops after being looked
/// up from the Rust-side [`KeyStore`] by handle. Previously the key bytes were
/// serialized and passed from JavaScript on every operation.
pub struct KeyData {
  r#type: KeyType,
  data: Box<[u8]>,
}

impl From<&RawKeyData> for KeyData {
  fn from(raw: &RawKeyData) -> Self {
    let (r#type, data) = match raw {
      RawKeyData::Secret(d) => (KeyType::Secret, d),
      RawKeyData::Private(d) => (KeyType::Private, d),
      RawKeyData::Public(d) => (KeyType::Public, d),
      RawKeyData::Raw(d) => (KeyType::Secret, d),
      // Composite (ML-KEM/ML-DSA) keys are never handed to these ops; the
      // expanded bytes are used as-is and rejected by the key parsers.
      RawKeyData::SeededPrivate { private_key, .. } => {
        (KeyType::Private, private_key)
      }
    };
    KeyData {
      r#type,
      data: data.as_ref().into(),
    }
  }
}

#[derive(ende_core::FromV8)]
pub struct SignArg {
  #[from_v8(serde)]
  algorithm: Algorithm,
  salt_length: Option<u32>,
  #[from_v8(serde)]
  hash: Option<CryptoHash>,
  #[from_v8(serde)]
  named_curve: Option<CryptoNamedCurve>,
}

impl SignArg {
  pub(crate) fn new(
    algorithm: Algorithm,
    salt_length: Option<u32>,
    hash: Option<CryptoHash>,
    named_curve: Option<CryptoNamedCurve>,
  ) -> Self {
    Self {
      algorithm,
      salt_length,
      hash,
      named_curve,
    }
  }
}

/// Synchronous per-algorithm sign dispatch. Called from
/// [`crate::subtle_sign::run`] inside `spawn_blocking`; the op-layer
/// wrapper that previously fronted this for the JS shim has been
/// retired alongside the JS `SubtleCrypto.prototype.sign` body.
pub(crate) fn sign_key_sync(
  key: KeyData,
  args: SignArg,
  data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  {
    let algorithm = args.algorithm;

    let signature = match algorithm {
      Algorithm::RsassaPkcs1v15 => {
        let private_key = RsaPrivateKey::from_pkcs1_der(&key.data)?;
        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        rsa_sign_pkcs1v15(private_key, &mut getrandom::SysRng, hash, data)?
      }
      Algorithm::RsaPss => {
        let private_key = RsaPrivateKey::from_pkcs1_der(&key.data)?;

        let salt_len = args
          .salt_length
          .ok_or_else(|| CryptoError::MissingArgumentSaltLength)?
          as usize;
        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        rsa_sign_pss(
          &private_key,
          &mut getrandom::SysRng,
          hash,
          salt_len,
          data,
        )?
      }
      Algorithm::Ecdsa => {
        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        let named_curve =
          args.named_curve.ok_or_else(JsErrorBox::not_supported)?;
        match named_curve {
          CryptoNamedCurve::P256 => {
            // Decode PKCS#8 private key.
            let secret_key = p256::SecretKey::from_pkcs8_der(&key.data)
              .map_err(|_| CryptoError::InvalidKeyFormat)?;
            let signing_key = P256SigningKey::from(secret_key);
            let prehash = match hash {
              CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
              CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
              CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
              CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
              CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
              CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
              CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
            };
            // Sign the prehashed message, producing a raw r||s signature.
            let signature: P256Signature =
              signing_key.sign_prehash(&prehash)?;
            signature.to_bytes().to_vec()
          }
          CryptoNamedCurve::P384 => {
            let secret_key = p384::SecretKey::from_pkcs8_der(&key.data)
              .map_err(|_| CryptoError::InvalidKeyFormat)?;
            let signing_key = P384SigningKey::from(secret_key);
            let prehash = match hash {
              CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
              CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
              CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
              CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
              CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
              CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
              CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
            };
            // (Ende only.) P-384 field size is 48 bytes; bits2field requires
            // at least half that (24 bytes), so a SHA-1 digest is left-padded
            // like the P-521 case below.
            let prehash = if prehash.len() < 24 {
              let mut padded = vec![0u8; 24 - prehash.len()];
              padded.extend_from_slice(&prehash);
              padded
            } else {
              prehash
            };
            let signature: P384Signature =
              signing_key.sign_prehash(&prehash)?;
            signature.to_bytes().to_vec()
          }
          CryptoNamedCurve::P521 => {
            let secret_key = p521::SecretKey::from_pkcs8_der(&key.data)
              .map_err(|_| CryptoError::InvalidKeyFormat)?;
            let signing_key =
              P521SigningKey::from_bytes(&secret_key.to_bytes())
                .map_err(|_| CryptoError::InvalidKeyFormat)?;
            let prehash = match hash {
              CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
              CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
              CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
              CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
              CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
              CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
              CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
            };
            // P-521 field size is 66 bytes; bits2field requires at least
            // half that (33 bytes). Left-pad shorter hashes to meet the
            // minimum.
            let prehash = if prehash.len() < 33 {
              let mut padded = vec![0u8; 33 - prehash.len()];
              padded.extend_from_slice(&prehash);
              padded
            } else {
              prehash
            };
            let signature: P521Signature =
              signing_key.sign_prehash(&prehash)?;
            signature.to_bytes().to_vec()
          }
        }
      }
      Algorithm::Hmac => {
        let hash = args.hash.ok_or_else(JsErrorBox::not_supported)?;

        match hash {
          CryptoHash::Sha3_256 => {
            hmac_sign::<hmac::Hmac<Sha3_256>>(&key.data, data)?
          }
          CryptoHash::Sha3_384 => {
            hmac_sign::<hmac::Hmac<Sha3_384>>(&key.data, data)?
          }
          CryptoHash::Sha3_512 => {
            hmac_sign::<hmac::Hmac<Sha3_512>>(&key.data, data)?
          }
          _ => {
            let hash: HmacAlgorithm = hash.into();
            let key = HmacKey::new(hash, &key.data);
            let signature = aws_lc_rs::hmac::sign(&key, data);
            signature.as_ref().to_vec()
          }
        }
      }
      _ => return Err(CryptoError::UnsupportedAlgorithm),
    };

    Ok(signature)
  }
}

fn hmac_sign<M: hmac::Mac + hmac::digest::KeyInit>(
  key: &[u8],
  data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  let mut mac = <M as hmac::Mac>::new_from_slice(key)
    .map_err(|_| CryptoError::InvalidKeyLength)?;
  mac.update(data);
  Ok(mac.finalize().into_bytes().to_vec())
}

fn hmac_verify<M: hmac::Mac + hmac::digest::KeyInit>(
  key: &[u8],
  data: &[u8],
  signature: &[u8],
) -> Result<bool, CryptoError> {
  let mut mac = <M as hmac::Mac>::new_from_slice(key)
    .map_err(|_| CryptoError::InvalidKeyLength)?;
  mac.update(data);
  Ok(mac.verify_slice(signature).is_ok())
}

#[derive(ende_core::FromV8)]
pub struct VerifyArg {
  #[from_v8(serde)]
  algorithm: Algorithm,
  salt_length: Option<u32>,
  #[from_v8(serde)]
  hash: Option<CryptoHash>,
  signature: Uint8Array,
  #[from_v8(serde)]
  named_curve: Option<CryptoNamedCurve>,
}

impl VerifyArg {
  pub(crate) fn new(
    algorithm: Algorithm,
    salt_length: Option<u32>,
    hash: Option<CryptoHash>,
    signature: Vec<u8>,
    named_curve: Option<CryptoNamedCurve>,
  ) -> Self {
    Self {
      algorithm,
      salt_length,
      hash,
      signature: signature.into(),
      named_curve,
    }
  }
}

/// Synchronous per-algorithm verify dispatch. Called from
/// [`crate::subtle_verify::run`] inside `spawn_blocking`; the op-layer
/// wrapper that previously fronted this for the JS shim has been
/// retired alongside the JS `SubtleCrypto.prototype.verify` body.
pub(crate) fn verify_key_sync(
  key: KeyData,
  args: VerifyArg,
  data: &[u8],
) -> Result<bool, CryptoError> {
  {
    let algorithm = args.algorithm;

    let verification = match algorithm {
      Algorithm::RsassaPkcs1v15 => {
        use rsa::pkcs1v15::Signature;
        use rsa::pkcs1v15::VerifyingKey;
        let public_key = read_rsa_public_key(key)?;
        // (Ende only.) `Signature::try_from` refuses more than 1024 bytes
        // (8192-bit keys); Ende takes keys up to `RSA_MAX_MODULUS_BITS`.
        // A signature too long to be one is a failed verification, as under
        // `rsa` 0.9, not an error.
        let Ok(signature) = Signature::from_bytes_with_max_len(
          &args.signature,
          crate::shared::RSA_MAX_MODULUS_BITS.div_ceil(8),
        ) else {
          return Ok(false);
        };
        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        rsa_hash_dispatch!(CryptoHash, hash, D => {
          VerifyingKey::<D>::new(public_key)
            .verify(data, &signature)
            .is_ok()
        })
      }
      Algorithm::RsaPss => {
        let public_key = read_rsa_public_key(key)?;
        let signature = args.signature.as_ref();

        let salt_len = args
          .salt_length
          .ok_or_else(|| CryptoError::MissingArgumentSaltLength)?
          as usize;

        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        rsa_hash_dispatch!(CryptoHash, hash, D => {
          let hashed = <D as RsaDigest>::digest(data);
          Pss::<D>::new_with_salt(salt_len)
            .verify(&public_key, &hashed, signature)
            .is_ok()
        })
      }
      Algorithm::Hmac => {
        let hash = args.hash.ok_or_else(JsErrorBox::not_supported)?;
        match hash {
          CryptoHash::Sha3_256 => hmac_verify::<hmac::Hmac<Sha3_256>>(
            &key.data,
            data,
            &args.signature,
          )?,
          CryptoHash::Sha3_384 => hmac_verify::<hmac::Hmac<Sha3_384>>(
            &key.data,
            data,
            &args.signature,
          )?,
          CryptoHash::Sha3_512 => hmac_verify::<hmac::Hmac<Sha3_512>>(
            &key.data,
            data,
            &args.signature,
          )?,
          _ => {
            let hash: HmacAlgorithm = hash.into();
            let key = HmacKey::new(hash, &key.data);
            aws_lc_rs::hmac::verify(&key, data, &args.signature).is_ok()
          }
        }
      }
      Algorithm::Ecdsa => {
        let hash = args.hash.ok_or_else(|| CryptoError::MissingArgumentHash)?;
        let named_curve =
          args.named_curve.ok_or_else(JsErrorBox::not_supported)?;
        match named_curve {
          CryptoNamedCurve::P256 => {
            let verifying_key = match key.r#type {
              KeyType::Public => P256VerifyingKey::from_sec1_bytes(&key.data)
                .map_err(|_| CryptoError::InvalidKeyFormat)?,
              KeyType::Private => {
                let secret_key = p256::SecretKey::from_pkcs8_der(&key.data)
                  .map_err(|_| CryptoError::InvalidKeyFormat)?;
                let signing_key = P256SigningKey::from(secret_key);
                *signing_key.verifying_key()
              }
              _ => return Err(CryptoError::InvalidKeyFormat),
            };
            match P256Signature::from_slice(&args.signature) {
              Ok(signature) => {
                let prehash = match hash {
                  CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
                  CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
                  CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
                  CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
                  CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
                  CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
                  CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
                };
                verifying_key.verify_prehash(&prehash, &signature).is_ok()
              }
              _ => false,
            }
          }
          CryptoNamedCurve::P384 => {
            let verifying_key = match key.r#type {
              KeyType::Public => P384VerifyingKey::from_sec1_bytes(&key.data)
                .map_err(|_| CryptoError::InvalidKeyFormat)?,
              KeyType::Private => {
                let secret_key = p384::SecretKey::from_pkcs8_der(&key.data)
                  .map_err(|_| CryptoError::InvalidKeyFormat)?;
                let signing_key = P384SigningKey::from(secret_key);
                *signing_key.verifying_key()
              }
              _ => return Err(CryptoError::InvalidKeyFormat),
            };
            match P384Signature::from_slice(&args.signature) {
              Ok(signature) => {
                let prehash = match hash {
                  CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
                  CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
                  CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
                  CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
                  CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
                  CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
                  CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
                };
                // (Ende only.) P-384 field size is 48 bytes; bits2field
                // requires at least half that (24 bytes). Left-pad shorter
                // hashes (SHA-1) to meet the minimum.
                let prehash = if prehash.len() < 24 {
                  let mut padded = vec![0u8; 24 - prehash.len()];
                  padded.extend_from_slice(&prehash);
                  padded
                } else {
                  prehash
                };
                verifying_key.verify_prehash(&prehash, &signature).is_ok()
              }
              _ => false,
            }
          }
          CryptoNamedCurve::P521 => {
            let verifying_key = match key.r#type {
              KeyType::Public => P521VerifyingKey::from_sec1_bytes(&key.data)
                .map_err(|_| CryptoError::InvalidKeyFormat)?,
              KeyType::Private => {
                let secret_key = p521::SecretKey::from_pkcs8_der(&key.data)
                  .map_err(|_| CryptoError::InvalidKeyFormat)?;
                // Construct inner ecdsa signing key to get verifying key
                let inner_signing_key =
                  ecdsa::SigningKey::<p521::NistP521>::from(secret_key);
                P521VerifyingKey::from(*inner_signing_key.verifying_key())
              }
              _ => return Err(CryptoError::InvalidKeyFormat),
            };
            match P521Signature::from_slice(&args.signature) {
              Ok(signature) => {
                let prehash = match hash {
                  CryptoHash::Sha1 => sha1::Sha1::digest(data).to_vec(),
                  CryptoHash::Sha256 => sha2::Sha256::digest(data).to_vec(),
                  CryptoHash::Sha384 => sha2::Sha384::digest(data).to_vec(),
                  CryptoHash::Sha512 => sha2::Sha512::digest(data).to_vec(),
                  CryptoHash::Sha3_256 => Sha3_256::digest(data).to_vec(),
                  CryptoHash::Sha3_384 => Sha3_384::digest(data).to_vec(),
                  CryptoHash::Sha3_512 => Sha3_512::digest(data).to_vec(),
                };
                // P-521 field size is 66 bytes; bits2field requires at least
                // half that (33 bytes). Left-pad shorter hashes to meet the
                // minimum.
                let prehash = if prehash.len() < 33 {
                  let mut padded = vec![0u8; 33 - prehash.len()];
                  padded.extend_from_slice(&prehash);
                  padded
                } else {
                  prehash
                };
                verifying_key.verify_prehash(&prehash, &signature).is_ok()
              }
              _ => false,
            }
          }
        }
      }
      _ => return Err(CryptoError::UnsupportedAlgorithm),
    };

    Ok(verification)
  }
}

/// Synchronous body of the old `op_crypto_derive_bits`; called directly
/// from [`crate::subtle_derive_bits::run`] inside `spawn_blocking`. The
/// `salt` is `Some` for PBKDF2 / HKDF and `None` for ECDH.
#[allow(
  clippy::too_many_arguments,
  reason = "internal sync dispatch lifted out of op_crypto_derive_bits; \
  the per-algorithm DeriveKeyArg fields are unpacked rather than \
  reintroduced as a struct just for this lint"
)]
pub(crate) fn derive_bits_sync(
  key: KeyData,
  public_key: Option<KeyData>,
  algorithm: Algorithm,
  hash: Option<CryptoHash>,
  length: usize,
  iterations: Option<u32>,
  named_curve: Option<CryptoNamedCurve>,
  info: Option<Vec<u8>>,
  salt: Option<Vec<u8>>,
) -> Result<Vec<u8>, CryptoError> {
  match algorithm {
    Algorithm::Pbkdf2 => {
      let salt = salt.ok_or_else(JsErrorBox::not_supported)?;
      assert!(length > 0);
      assert!(length.is_multiple_of(8));

      let iterations =
        NonZeroU32::new(iterations.ok_or_else(JsErrorBox::not_supported)?)
          .unwrap();
      let secret = key.data;
      let mut out = vec![0; length / 8];
      let algorithm = match hash.ok_or_else(JsErrorBox::not_supported)? {
        CryptoHash::Sha1 => pbkdf2::PBKDF2_HMAC_SHA1,
        CryptoHash::Sha256 => pbkdf2::PBKDF2_HMAC_SHA256,
        CryptoHash::Sha384 => pbkdf2::PBKDF2_HMAC_SHA384,
        CryptoHash::Sha512 => pbkdf2::PBKDF2_HMAC_SHA512,
        // (Ende only.) aws-lc has no SHA-3 PBKDF2.
        CryptoHash::Sha3_256 => {
          pbkdf2_hmac::<hmac::Hmac<Sha3_256>>(
            &secret, &salt, iterations, &mut out,
          );
          return Ok(out);
        }
        CryptoHash::Sha3_384 => {
          pbkdf2_hmac::<hmac::Hmac<Sha3_384>>(
            &secret, &salt, iterations, &mut out,
          );
          return Ok(out);
        }
        CryptoHash::Sha3_512 => {
          pbkdf2_hmac::<hmac::Hmac<Sha3_512>>(
            &secret, &salt, iterations, &mut out,
          );
          return Ok(out);
        }
      };
      pbkdf2::derive(algorithm, iterations, &salt, &secret, &mut out);
      Ok(out)
    }
    Algorithm::Ecdh => {
      let named_curve =
        named_curve.ok_or(CryptoError::MissingArgumentNamedCurve)?;

      let public_key =
        public_key.ok_or(CryptoError::MissingArgumentPublicKey)?;

      match named_curve {
        CryptoNamedCurve::P256 => {
          let secret_key = p256::SecretKey::from_pkcs8_der(&key.data)
            .map_err(|_| CryptoError::DecodePrivateKey)?;

          let public_key = match public_key.r#type {
            KeyType::Private => {
              p256::SecretKey::from_pkcs8_der(&public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?
                .public_key()
            }
            KeyType::Public => {
              let point = p256::Sec1Point::from_bytes(public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?;

              let pk = p256::PublicKey::from_sec1_point(&point);
              // pk is a constant time Option.
              if pk.is_some().into() {
                pk.unwrap()
              } else {
                return Err(CryptoError::DecodePrivateKey);
              }
            }
            KeyType::Secret => return Err(CryptoError::DecodePrivateKey),
          };

          let shared_secret = p256::elliptic_curve::ecdh::diffie_hellman(
            secret_key.to_nonzero_scalar(),
            public_key.as_affine(),
          );

          // raw serialized x-coordinate of the computed point
          Ok(shared_secret.raw_secret_bytes().to_vec())
        }
        CryptoNamedCurve::P384 => {
          let secret_key = p384::SecretKey::from_pkcs8_der(&key.data)
            .map_err(|_| CryptoError::DecodePrivateKey)?;

          let public_key = match public_key.r#type {
            KeyType::Private => {
              p384::SecretKey::from_pkcs8_der(&public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?
                .public_key()
            }
            KeyType::Public => {
              let point = p384::Sec1Point::from_bytes(public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?;

              let pk = p384::PublicKey::from_sec1_point(&point);
              // pk is a constant time Option.
              if pk.is_some().into() {
                pk.unwrap()
              } else {
                return Err(CryptoError::DecodePrivateKey);
              }
            }
            KeyType::Secret => return Err(CryptoError::DecodePrivateKey),
          };

          let shared_secret = p384::elliptic_curve::ecdh::diffie_hellman(
            secret_key.to_nonzero_scalar(),
            public_key.as_affine(),
          );

          // raw serialized x-coordinate of the computed point
          Ok(shared_secret.raw_secret_bytes().to_vec())
        }
        CryptoNamedCurve::P521 => {
          let secret_key = p521::SecretKey::from_pkcs8_der(&key.data)
            .map_err(|_| CryptoError::DecodePrivateKey)?;

          let public_key = match public_key.r#type {
            KeyType::Private => {
              p521::SecretKey::from_pkcs8_der(&public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?
                .public_key()
            }
            KeyType::Public => {
              let point = p521::Sec1Point::from_bytes(public_key.data)
                .map_err(|_| CryptoError::DecodePrivateKey)?;

              let pk = p521::PublicKey::from_sec1_point(&point);
              // pk is a constant time Option.
              if pk.is_some().into() {
                pk.unwrap()
              } else {
                return Err(CryptoError::DecodePrivateKey);
              }
            }
            KeyType::Secret => return Err(CryptoError::DecodePrivateKey),
          };

          let shared_secret = p521::elliptic_curve::ecdh::diffie_hellman(
            secret_key.to_nonzero_scalar(),
            public_key.as_affine(),
          );

          // raw serialized x-coordinate of the computed point
          Ok(shared_secret.raw_secret_bytes().to_vec())
        }
      }
    }
    Algorithm::Hkdf => {
      let salt = salt.ok_or_else(JsErrorBox::not_supported)?;
      let info = info.ok_or(CryptoError::MissingArgumentInfo)?;
      let secret = key.data;
      let length = length / 8;

      let algorithm = match hash.ok_or_else(JsErrorBox::not_supported)? {
        CryptoHash::Sha1 => hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY,
        CryptoHash::Sha256 => hkdf::HKDF_SHA256,
        CryptoHash::Sha384 => hkdf::HKDF_SHA384,
        CryptoHash::Sha512 => hkdf::HKDF_SHA512,
        // (Ende only.) aws-lc has no SHA-3 HKDF.
        CryptoHash::Sha3_256 => {
          return hkdf_hmac::<hmac::Hmac<Sha3_256>>(
            &secret, &salt, &info, length,
          )
          .ok_or(CryptoError::HKDFLengthTooLarge);
        }
        CryptoHash::Sha3_384 => {
          return hkdf_hmac::<hmac::Hmac<Sha3_384>>(
            &secret, &salt, &info, length,
          )
          .ok_or(CryptoError::HKDFLengthTooLarge);
        }
        CryptoHash::Sha3_512 => {
          return hkdf_hmac::<hmac::Hmac<Sha3_512>>(
            &secret, &salt, &info, length,
          )
          .ok_or(CryptoError::HKDFLengthTooLarge);
        }
      };

      let salt = hkdf::Salt::new(algorithm, &salt);
      let prk = salt.extract(&secret);
      let info_slice: &[&[u8]] = &[&info];
      let okm = prk
        .expand(info_slice, HkdfOutput(length))
        .map_err(|_e| CryptoError::HKDFLengthTooLarge)?;
      let mut r = vec![0u8; length];
      okm.fill(&mut r)?;
      Ok(r)
    }
    _ => Err(CryptoError::UnsupportedAlgorithm),
  }
}

/// (Ende only.) PBKDF2 (RFC 8018, section 5.2) with HMAC over `M` as the
/// PRF, for the hashes aws-lc doesn't offer (SHA-3).
fn pbkdf2_hmac<M>(
  password: &[u8],
  salt: &[u8],
  iterations: NonZeroU32,
  out: &mut [u8],
) where
  M: hmac::Mac + hmac::digest::KeyInit + Clone,
{
  let prf = <M as hmac::Mac>::new_from_slice(password)
    .expect("HMAC takes a key of any length");
  let hash_len = <M as hmac::digest::OutputSizeUser>::output_size();
  for (i, block) in out.chunks_mut(hash_len).enumerate() {
    let index = u32::try_from(i + 1).expect("PBKDF2 block index fits in u32");
    let mut u = prf
      .clone()
      .chain_update(salt)
      .chain_update(index.to_be_bytes())
      .finalize()
      .into_bytes();
    let mut t = u.clone();
    for _ in 1..iterations.get() {
      u = prf.clone().chain_update(&u).finalize().into_bytes();
      t.iter_mut().zip(u.iter()).for_each(|(t, u)| *t ^= u);
    }
    block.copy_from_slice(&t[..block.len()]);
  }
}

/// (Ende only.) HKDF (RFC 5869) with HMAC over `M`, for the hashes aws-lc
/// doesn't offer (SHA-3). `None` if `length` is over 255 hash lengths.
fn hkdf_hmac<M>(
  ikm: &[u8],
  salt: &[u8],
  info: &[u8],
  length: usize,
) -> Option<Vec<u8>>
where
  M: hmac::Mac + hmac::digest::KeyInit + Clone,
{
  let hash_len = <M as hmac::digest::OutputSizeUser>::output_size();
  if length > 255 * hash_len {
    return None;
  }
  // An empty salt is the same HMAC key as HashLen zero bytes.
  let prk = <M as hmac::Mac>::new_from_slice(salt)
    .expect("HMAC takes a key of any length")
    .chain_update(ikm)
    .finalize()
    .into_bytes();
  let prf = <M as hmac::Mac>::new_from_slice(&prk)
    .expect("HMAC takes a key of any length");
  let mut okm = Vec::with_capacity(length);
  let mut t = Vec::new();
  for counter in 1..=255u8 {
    if okm.len() >= length {
      break;
    }
    t = prf
      .clone()
      .chain_update(&t)
      .chain_update(info)
      .chain_update([counter])
      .finalize()
      .into_bytes()
      .to_vec();
    okm.extend_from_slice(&t);
  }
  okm.truncate(length);
  Some(okm)
}

/// (Ende only.) RSASSA-PKCS1-v1_5 signing with the private-key operation
/// blinded by `rng` (RUSTSEC-2023-0071). `SigningKey::try_sign` blinds only when
/// `rsa`'s `getrandom` feature is on, so the randomized form is called
/// explicitly. `try_sign_with_rng`, not `sign_with_rng`, which panics when the
/// key is too short for the hash.
pub(crate) fn rsa_sign_pkcs1v15<R: rsa::rand_core::TryCryptoRng + ?Sized>(
  private_key: RsaPrivateKey,
  rng: &mut R,
  hash: CryptoHash,
  data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  use rsa::pkcs1v15::SigningKey;
  use rsa::signature::RandomizedSigner;
  let signature = rsa_hash_dispatch!(CryptoHash, hash, D => {
    SigningKey::<D>::new(private_key).try_sign_with_rng(rng, data)
  })?;
  Ok(signature.to_vec())
}

/// (Ende only.) RSASSA-PSS signing with the private-key operation blinded by
/// `rng`; `Pss::new_with_salt` is blinded, and PSS needs `rng` for the salt.
pub(crate) fn rsa_sign_pss<R: rsa::rand_core::TryCryptoRng + ?Sized>(
  private_key: &RsaPrivateKey,
  rng: &mut R,
  hash: CryptoHash,
  salt_len: usize,
  data: &[u8],
) -> Result<Vec<u8>, CryptoError> {
  Ok(rsa_hash_dispatch!(CryptoHash, hash, D => {
    let hashed = <D as RsaDigest>::digest(data);
    private_key.sign_with_rng(rng, Pss::<D>::new_with_salt(salt_len), &hashed)
  })?)
}

fn read_rsa_public_key(key_data: KeyData) -> Result<RsaPublicKey, CryptoError> {
  let public_key = match key_data.r#type {
    KeyType::Private => {
      RsaPrivateKey::from_pkcs1_der(&key_data.data)?.to_public_key()
    }
    // (Ende only.) Up to 16384 bits, not the 4096 of `from_pkcs1_der`.
    KeyType::Public => {
      crate::shared::rsa_public_key_from_pkcs1_der(&key_data.data)?
    }
    KeyType::Secret => return Err(CryptoError::InvalidKeyFormat),
  };
  Ok(public_key)
}

const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";

pub(crate) fn fast_uuid_v4_bytes(bytes: &mut [u8; 16]) -> [u8; 36] {
  // Set UUID version to 4 and variant to 1.
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;

  [
    HEX_CHARS[(bytes[0] >> 4) as usize],
    HEX_CHARS[(bytes[0] & 0x0f) as usize],
    HEX_CHARS[(bytes[1] >> 4) as usize],
    HEX_CHARS[(bytes[1] & 0x0f) as usize],
    HEX_CHARS[(bytes[2] >> 4) as usize],
    HEX_CHARS[(bytes[2] & 0x0f) as usize],
    HEX_CHARS[(bytes[3] >> 4) as usize],
    HEX_CHARS[(bytes[3] & 0x0f) as usize],
    b'-',
    HEX_CHARS[(bytes[4] >> 4) as usize],
    HEX_CHARS[(bytes[4] & 0x0f) as usize],
    HEX_CHARS[(bytes[5] >> 4) as usize],
    HEX_CHARS[(bytes[5] & 0x0f) as usize],
    b'-',
    HEX_CHARS[(bytes[6] >> 4) as usize],
    HEX_CHARS[(bytes[6] & 0x0f) as usize],
    HEX_CHARS[(bytes[7] >> 4) as usize],
    HEX_CHARS[(bytes[7] & 0x0f) as usize],
    b'-',
    HEX_CHARS[(bytes[8] >> 4) as usize],
    HEX_CHARS[(bytes[8] & 0x0f) as usize],
    HEX_CHARS[(bytes[9] >> 4) as usize],
    HEX_CHARS[(bytes[9] & 0x0f) as usize],
    b'-',
    HEX_CHARS[(bytes[10] >> 4) as usize],
    HEX_CHARS[(bytes[10] & 0x0f) as usize],
    HEX_CHARS[(bytes[11] >> 4) as usize],
    HEX_CHARS[(bytes[11] & 0x0f) as usize],
    HEX_CHARS[(bytes[12] >> 4) as usize],
    HEX_CHARS[(bytes[12] & 0x0f) as usize],
    HEX_CHARS[(bytes[13] >> 4) as usize],
    HEX_CHARS[(bytes[13] & 0x0f) as usize],
    HEX_CHARS[(bytes[14] >> 4) as usize],
    HEX_CHARS[(bytes[14] & 0x0f) as usize],
    HEX_CHARS[(bytes[15] >> 4) as usize],
    HEX_CHARS[(bytes[15] & 0x0f) as usize],
  ]
}

#[cfg(test)]
fn fast_uuid_v4(bytes: &mut [u8; 16]) -> String {
  let buf = fast_uuid_v4_bytes(bytes);

  // Safety: the buffer is all valid UTF-8.
  unsafe { String::from_utf8_unchecked(buf.to_vec()) }
}

#[test]
fn test_fast_uuid_v4_correctness() {
  use rand::Rng;
  let mut rng = rand::thread_rng();
  let mut bytes = [0u8; 16];
  rng.fill(&mut bytes);
  let uuid = fast_uuid_v4(&mut bytes.clone());
  let uuid_lib = uuid::Builder::from_bytes(bytes)
    .set_variant(uuid::Variant::RFC4122)
    .set_version(uuid::Version::Random)
    .as_uuid()
    .to_string();
  assert_eq!(uuid, uuid_lib);
}

// (Ende only.) Bad key material only reaches these helpers if import let it
// through, so JavaScript can't trigger these errors; they must still be
// DOMExceptions, not a plain Error or TypeError.
#[test]
fn malformed_key_errors_are_dom_exceptions() {
  use deno_error::JsErrorClass;

  let bad_key = |r#type| KeyData {
    r#type,
    data: Box::new([0u8; 3]),
  };
  let sign = |algorithm, named_curve| {
    let args =
      SignArg::new(algorithm, Some(32), Some(CryptoHash::Sha256), named_curve);
    sign_key_sync(bad_key(KeyType::Private), args, b"data").unwrap_err()
  };
  for err in [
    sign(Algorithm::RsassaPkcs1v15, None),
    sign(Algorithm::RsaPss, None),
    sign(Algorithm::Ecdsa, Some(CryptoNamedCurve::P256)),
    derive_bits_sync(
      bad_key(KeyType::Private),
      Some(bad_key(KeyType::Public)),
      Algorithm::Ecdh,
      None,
      256,
      None,
      Some(CryptoNamedCurve::P256),
      None,
      None,
    )
    .unwrap_err(),
    CryptoError::InvalidKeyLength,
    CryptoError::DataInvalidSize,
    CryptoError::Unspecified(aws_lc_rs::error::Unspecified),
  ] {
    assert_eq!(err.get_class(), "DOMExceptionOperationError", "{err}");
  }
  let args = SignArg::new(Algorithm::Pbkdf2, None, None, None);
  assert_eq!(
    sign_key_sync(bad_key(KeyType::Secret), args, b"data")
      .unwrap_err()
      .get_class(),
    "DOMExceptionNotSupportedError"
  );
}

// (Ende only.) RUSTSEC-2023-0071 (Marvin): every RSA private-key operation
// must be blinded. `rsa` 0.10 blinds only through an RNG, and its RNG-less
// `decrypt`/`try_sign` are unblinded unless its `getrandom` feature is on, so
// these draw the RNG through counting wrappers and fail if an operation
// stops asking for randomness.
#[cfg(test)]
mod rsa_blinding_tests {
  use rsa::rand_core::TryCryptoRng;
  use rsa::rand_core::TryRng;

  use super::*;
  use crate::shared::ShaHash;

  struct CountingRng {
    draws: usize,
  }

  impl TryRng for CountingRng {
    type Error = getrandom::Error;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
      self.draws += 1;
      getrandom::SysRng.try_next_u32()
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
      self.draws += 1;
      getrandom::SysRng.try_next_u64()
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
      self.draws += 1;
      getrandom::SysRng.try_fill_bytes(dst)
    }
  }

  impl TryCryptoRng for CountingRng {}

  fn key() -> RsaPrivateKey {
    let der = crate::generate_key::generate_rsa(1024, &[1, 0, 1]).unwrap();
    RsaPrivateKey::from_pkcs1_der(&der).unwrap()
  }

  #[test]
  fn pkcs1v15_sign_is_blinded() {
    let key = key();
    let mut rng = CountingRng { draws: 0 };
    let signature =
      rsa_sign_pkcs1v15(key.clone(), &mut rng, CryptoHash::Sha256, b"data")
        .unwrap();
    assert!(
      rng.draws > 0,
      "PKCS#1 v1.5 signing drew no blinding randomness"
    );

    use rsa::pkcs1v15::VerifyingKey;
    VerifyingKey::<rsa::sha2::Sha256>::new(key.to_public_key())
      .verify(b"data", &(&*signature).try_into().unwrap())
      .unwrap();
  }

  #[test]
  fn pss_sign_is_blinded() {
    let key = key();
    let mut rng = CountingRng { draws: 0 };
    // A zero-length salt takes no randomness, so any draw is the blinding.
    let signature =
      rsa_sign_pss(&key, &mut rng, CryptoHash::Sha256, 0, b"data").unwrap();
    assert!(rng.draws > 0, "PSS signing drew no blinding randomness");

    let hashed = <rsa::sha2::Sha256 as RsaDigest>::digest(b"data");
    key
      .to_public_key()
      .verify(
        Pss::<rsa::sha2::Sha256>::new_with_salt(0),
        &hashed,
        &signature,
      )
      .unwrap();
  }

  #[test]
  fn oaep_decrypt_is_blinded() {
    let key = key();
    let ciphertext = key
      .to_public_key()
      .encrypt(
        &mut getrandom::SysRng,
        rsa::Oaep::<rsa::sha2::Sha256>::new_with_label(b"label".to_vec()),
        b"secret",
      )
      .unwrap();
    let mut rng = CountingRng { draws: 0 };
    let plaintext = crate::decrypt::rsa_oaep_decrypt(
      &key,
      &mut rng,
      ShaHash::Sha256,
      b"label".to_vec(),
      &ciphertext,
    )
    .unwrap();
    assert_eq!(plaintext, b"secret");
    assert!(rng.draws > 0, "OAEP decryption drew no blinding randomness");
  }

  #[test]
  fn pkcs1v15_verify_of_an_oversized_signature_is_false() {
    let key = key();
    let public = KeyData {
      r#type: KeyType::Public,
      data: rsa::pkcs1::EncodeRsaPublicKey::to_pkcs1_der(&key.to_public_key())
        .unwrap()
        .as_bytes()
        .into(),
    };
    let args = VerifyArg::new(
      Algorithm::RsassaPkcs1v15,
      None,
      Some(CryptoHash::Sha256),
      vec![0; 3000],
      None,
    );
    assert!(!verify_key_sync(public, args, b"data").unwrap());
  }

  #[test]
  fn pkcs1v15_sign_with_a_key_too_short_for_the_hash_says_why() {
    let der = crate::generate_key::generate_rsa(512, &[1, 0, 1]).unwrap();
    let key = RsaPrivateKey::from_pkcs1_der(&der).unwrap();
    let err = rsa_sign_pkcs1v15(
      key,
      &mut getrandom::SysRng,
      CryptoHash::Sha512,
      b"data",
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "signature error: message too long");
  }
}

// ECDSA signing takes no RNG: the nonce is RFC 6979's, so a signature over
// the same message is always the same one. This is the RFC 6979 A.2.5 vector
// for P-256 with SHA-256 over "sample", signed the way `op_crypto_sign_key`
// signs.
#[cfg(test)]
mod ecdsa_tests {
  use sha2::Digest;

  use super::*;

  #[test]
  fn p256_signing_is_deterministic_rfc6979() {
    let secret_key = p256::SecretKey::from_slice(&hex(
      "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721",
    ))
    .unwrap();
    let signing_key = P256SigningKey::from(secret_key);
    let prehash = sha2::Sha256::digest(b"sample");

    let signature: P256Signature = signing_key.sign_prehash(&prehash).unwrap();

    let expected = hex(concat!(
      "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716",
      "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8",
    ));
    assert_eq!(signature.to_bytes().as_slice(), expected.as_slice());
    let again: P256Signature = signing_key.sign_prehash(&prehash).unwrap();
    assert_eq!(again, signature);
  }

  fn hex(hex: &str) -> Vec<u8> {
    (0..hex.len())
      .step_by(2)
      .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
      .collect()
  }
}
