// Copyright 2018-2026 the Deno authors. MIT license.

use base64::Engine;
use elliptic_curve::pkcs8::PrivateKeyInfo;
use elliptic_curve::sec1::ToEncodedPoint;
use ende_core::JsBuffer;
use ende_core::ToV8;
use ende_core::convert::Uint8Array;
use p256::pkcs8::EncodePrivateKey;
use rsa::pkcs1::UintRef;
use rsa::pkcs1::der::Decode as _;
use rsa::pkcs1::der::Encode as _;
use serde::Deserialize;
use spki::der::Decode;

use crate::shared::*;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[class("DOMExceptionDataError")]
pub enum ImportKeyError {
  #[class(inherit)]
  #[error(transparent)]
  General(
    #[from]
    #[inherit]
    SharedError,
  ),
  #[error("invalid modulus")]
  InvalidModulus,
  #[error("invalid public exponent")]
  InvalidPublicExponent,
  #[error("invalid private exponent")]
  InvalidPrivateExponent,
  #[error("invalid first prime factor")]
  InvalidFirstPrimeFactor,
  #[error("invalid second prime factor")]
  InvalidSecondPrimeFactor,
  #[error("invalid first CRT exponent")]
  InvalidFirstCRTExponent,
  #[error("invalid second CRT exponent")]
  InvalidSecondCRTExponent,
  #[error("invalid CRT coefficient")]
  InvalidCRTCoefficient,
  #[error("invalid b64 coordinate")]
  InvalidB64Coordinate,
  #[error("invalid RSA public key")]
  InvalidRSAPublicKey,
  #[error("invalid RSA private key")]
  InvalidRSAPrivateKey,
  #[error("unsupported algorithm")]
  UnsupportedAlgorithm,
  #[error("public key is invalid (too long)")]
  PublicKeyTooLong,
  #[error("private key is invalid (too long)")]
  PrivateKeyTooLong,
  #[error("invalid P-256 elliptic curve point")]
  InvalidP256ECPoint,
  #[error("invalid P-384 elliptic curve point")]
  InvalidP384ECPoint,
  #[error("invalid P-521 elliptic curve point")]
  InvalidP521ECPoint,
  #[error("invalid P-256 elliptic curve SPKI data")]
  InvalidP256ECSPKIData,
  #[error("invalid P-384 elliptic curve SPKI data")]
  InvalidP384ECSPKIData,
  #[error("invalid P-521 elliptic curve SPKI data")]
  InvalidP521ECSPKIData,
  #[error("curve mismatch")]
  CurveMismatch,
  #[error("Unsupported named curve")]
  UnsupportedNamedCurve,
  #[error("invalid key data")]
  InvalidKeyData,
  #[error("invalid JWK private key")]
  InvalidJWKPrivateKey,
  #[error("public key does not match private key")]
  KeyPairMismatch,
  #[error(transparent)]
  EllipticCurve(#[from] elliptic_curve::Error),
  #[error("expected valid PKCS#8 data")]
  ExpectedValidPkcs8Data,
  #[error("malformed parameters")]
  MalformedParameters,
  #[error(transparent)]
  Spki(#[from] spki::Error),
  #[error(transparent)]
  Der(#[from] spki::der::Error),
  // (Ende only.) `rsa` 0.10's pkcs1 is on der 0.8, the rest on der 0.7.
  #[error(transparent)]
  Pkcs1Der(#[from] rsa::pkcs1::der::Error),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
/// Internal bytes shape used by [`op_crypto_import_key_inner`]. The
/// op-facing wire shape ([`KeyDataWire`]) deserializes a `JsBuffer`
/// (a JS BufferSource), but the Rust-native dispatcher in
/// [`crate::subtle_import_key`] constructs bytes directly, so this enum
/// owns a `Vec<u8>` payload that can be supplied either way.
pub enum KeyData {
  Spki(Vec<u8>),
  Pkcs8(Vec<u8>),
  Raw(Vec<u8>),
  JwkSecret {
    k: String,
  },
  JwkPublicRsa {
    n: String,
    e: String,
  },
  JwkPrivateRsa {
    n: String,
    e: String,
    d: String,
    p: String,
    q: String,
    dp: String,
    dq: String,
    qi: String,
  },
  JwkPublicEc {
    x: String,
    y: String,
  },
  JwkPrivateEc {
    x: String,
    y: String,
    d: String,
  },
}

/// Op-facing wire shape that matches the existing JS dispatcher's
/// `{ spki | pkcs8 | raw | jwkSecret | ... }` JSON shape. Converted into
/// [`KeyData`] before dispatch.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyDataWire {
  Spki(JsBuffer),
  Pkcs8(JsBuffer),
  Raw(JsBuffer),
  JwkSecret {
    k: String,
  },
  JwkPublicRsa {
    n: String,
    e: String,
  },
  JwkPrivateRsa {
    n: String,
    e: String,
    d: String,
    p: String,
    q: String,
    dp: String,
    dq: String,
    qi: String,
  },
  JwkPublicEc {
    x: String,
    y: String,
  },
  JwkPrivateEc {
    #[allow(dead_code, reason = "deserialized but not directly read")]
    x: String,
    #[allow(dead_code, reason = "deserialized but not directly read")]
    y: String,
    d: String,
  },
}

impl From<KeyDataWire> for KeyData {
  fn from(w: KeyDataWire) -> Self {
    match w {
      KeyDataWire::Spki(b) => KeyData::Spki(b.as_ref().to_vec()),
      KeyDataWire::Pkcs8(b) => KeyData::Pkcs8(b.as_ref().to_vec()),
      KeyDataWire::Raw(b) => KeyData::Raw(b.as_ref().to_vec()),
      KeyDataWire::JwkSecret { k } => KeyData::JwkSecret { k },
      KeyDataWire::JwkPublicRsa { n, e } => KeyData::JwkPublicRsa { n, e },
      KeyDataWire::JwkPrivateRsa {
        n,
        e,
        d,
        p,
        q,
        dp,
        dq,
        qi,
      } => KeyData::JwkPrivateRsa {
        n,
        e,
        d,
        p,
        q,
        dp,
        dq,
        qi,
      },
      KeyDataWire::JwkPublicEc { x, y } => KeyData::JwkPublicEc { x, y },
      KeyDataWire::JwkPrivateEc { x, y, d } => {
        KeyData::JwkPrivateEc { x, y, d }
      }
    }
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "algorithm")]
pub enum ImportKeyOptions {
  #[serde(rename = "RSASSA-PKCS1-v1_5")]
  RsassaPkcs1v15 {},
  #[serde(rename = "RSA-PSS")]
  RsaPss {},
  #[serde(rename = "RSA-OAEP")]
  RsaOaep {},
  #[serde(rename = "ECDSA", rename_all = "camelCase")]
  Ecdsa { named_curve: EcNamedCurve },
  #[serde(rename = "ECDH", rename_all = "camelCase")]
  Ecdh { named_curve: EcNamedCurve },
  #[serde(rename = "AES", rename_all = "camelCase")]
  Aes {},
  #[serde(rename = "HMAC", rename_all = "camelCase")]
  Hmac {},
}

#[derive(ToV8)]
#[to_v8(untagged)]
pub enum ImportKeyResult {
  Rsa {
    raw_data: RustRawKeyData,
    modulus_length: usize,
    public_exponent: Uint8Array,
  },
  Ec {
    raw_data: RustRawKeyData,
  },
  #[allow(dead_code, reason = "variant kept for completeness")]
  Aes {
    raw_data: RustRawKeyData,
  },
  Hmac {
    raw_data: RustRawKeyData,
  },
}

/// Body of [`op_crypto_import_key`] callable from sibling Rust crates --
/// in particular the Rust-native `SubtleCrypto.importKey` dispatcher in
/// [`crate::subtle_import_key`] -- without round-tripping through the op
/// layer (which would force a JS-bound bookkeeping cost we do not need
/// when the caller is already in Rust).
pub fn op_crypto_import_key_inner(
  opts: ImportKeyOptions,
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  match opts {
    ImportKeyOptions::RsassaPkcs1v15 {} => import_key_rsassa(key_data),
    ImportKeyOptions::RsaPss {} => import_key_rsapss(key_data),
    ImportKeyOptions::RsaOaep {} => import_key_rsaoaep(key_data),
    ImportKeyOptions::Ecdsa { named_curve }
    | ImportKeyOptions::Ecdh { named_curve } => {
      import_key_ec(key_data, named_curve)
    }
    ImportKeyOptions::Aes {} => import_key_aes(key_data),
    ImportKeyOptions::Hmac {} => import_key_hmac(key_data),
  }
}

const BASE64_URL_SAFE_FORGIVING:
  base64::engine::general_purpose::GeneralPurpose =
  base64::engine::general_purpose::GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    base64::engine::general_purpose::GeneralPurposeConfig::new()
      .with_decode_allow_trailing_bits(true)
      .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
  );

macro_rules! jwt_b64_int_or_err {
  ($name:ident, $b64:expr, $err:tt) => {
    let bytes = BASE64_URL_SAFE_FORGIVING
      .decode($b64)
      .map_err(|_| ImportKeyError::$err)?;
    let $name = UintRef::new(&bytes).map_err(|_| ImportKeyError::$err)?;
  };
}

/// (Ende only.) WebCrypto RSA "import key": "If privateKey is not a valid
/// RSA private key according to [RFC3447], then throw a DataError." Upstream
/// only checked that the components parse, so a key whose components don't
/// belong together imported and failed later in sign/decrypt. Checks that
/// n = p * q, that d is a private exponent for e (`RsaPrivateKey::validate`),
/// and that the CRT values match p, q and d. Multi-prime keys are refused,
/// as aws-lc and the sign/decrypt paths don't support them.
fn validate_rsa_private_key(
  key: &rsa::pkcs1::RsaPrivateKeyRef<'_>,
) -> Result<(), ImportKeyError> {
  use rsa::BoxedUint;
  use rsa::traits::PrivateKeyParts;

  if key.other_prime_infos.is_some() {
    return Err(ImportKeyError::InvalidRSAPrivateKey);
  }
  // (Ende only.) The same public-part rule as public keys, which also caps
  // the modulus at 16384 bits.
  rsa_public_key(key.modulus.as_bytes(), key.public_exponent.as_bytes())
    .map_err(|_| ImportKeyError::InvalidRSAPrivateKey)?;
  let int = |value: UintRef| BoxedUint::from_be_slice_vartime(value.as_bytes());
  let private_key = rsa::PrivateKey::from_components(
    int(key.modulus),
    int(key.public_exponent),
    int(key.private_exponent),
    vec![int(key.prime1), int(key.prime2)],
  )
  .map_err(|_| ImportKeyError::InvalidRSAPrivateKey)?;
  if private_key.dp() != Some(&int(key.exponent1))
    || private_key.dq() != Some(&int(key.exponent2))
    || private_key.crt_coefficient() != Some(int(key.coefficient))
  {
    return Err(ImportKeyError::InvalidRSAPrivateKey);
  }
  Ok(())
}

/// (Ende only.) WebCrypto RSA "import key": "If publicKey can be determined
/// to not be a valid RSA public key according to [RFC3447], then throw a
/// DataError." Applies the rule `validate_rsa_private_key` applies to a
/// private key's public part (odd n, odd e with 2 < e < 2^33 and e < n), with
/// the modulus capped at 16384 bits. Upstream imported such keys, which then
/// failed in verify and encrypt.
fn validate_rsa_public_key(
  key: &rsa::pkcs1::RsaPublicKeyRef<'_>,
) -> Result<(), ImportKeyError> {
  rsa_public_key(key.modulus.as_bytes(), key.public_exponent.as_bytes())
    .map_err(|_| ImportKeyError::InvalidRSAPublicKey)?;
  Ok(())
}

fn import_key_rsa_jwk(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::JwkPublicRsa { n, e } => {
      jwt_b64_int_or_err!(modulus, &n, InvalidModulus);
      jwt_b64_int_or_err!(public_exponent, &e, InvalidPublicExponent);

      let public_key = rsa::pkcs1::RsaPublicKey {
        modulus,
        public_exponent,
      };
      validate_rsa_public_key(&public_key)?;

      let mut data = Vec::new();
      public_key
        .encode_to_vec(&mut data)
        .map_err(|_| ImportKeyError::InvalidRSAPublicKey)?;

      let public_exponent =
        public_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = public_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Public(data.into()),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::JwkPrivateRsa {
      n,
      e,
      d,
      p,
      q,
      dp,
      dq,
      qi,
    } => {
      jwt_b64_int_or_err!(modulus, &n, InvalidModulus);
      jwt_b64_int_or_err!(public_exponent, &e, InvalidPublicExponent);
      jwt_b64_int_or_err!(private_exponent, &d, InvalidPrivateExponent);
      jwt_b64_int_or_err!(prime1, &p, InvalidFirstPrimeFactor);
      jwt_b64_int_or_err!(prime2, &q, InvalidSecondPrimeFactor);
      jwt_b64_int_or_err!(exponent1, &dp, InvalidFirstCRTExponent);
      jwt_b64_int_or_err!(exponent2, &dq, InvalidSecondCRTExponent);
      jwt_b64_int_or_err!(coefficient, &qi, InvalidCRTCoefficient);

      let private_key = rsa::pkcs1::RsaPrivateKey {
        modulus,
        public_exponent,
        private_exponent,
        prime1,
        prime2,
        exponent1,
        exponent2,
        coefficient,
        other_prime_infos: None,
      };
      validate_rsa_private_key(&private_key)?;

      let mut data = Vec::new();
      private_key
        .encode_to_vec(&mut data)
        .map_err(|_| ImportKeyError::InvalidRSAPrivateKey)?;

      let public_exponent =
        private_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = private_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Private(data.into()),
        modulus_length,
        public_exponent,
      })
    }
    _ => unreachable!(),
  }
}

fn import_key_rsassa(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::Spki(data) => {
      // 2-3.
      let pk_info = spki::SubjectPublicKeyInfoRef::try_from(&*data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let public_key = rsa::pkcs1::RsaPublicKeyRef::from_der(
        pk_info.subject_public_key.raw_bytes(),
      )?;
      validate_rsa_public_key(&public_key)?;

      let bytes_consumed = public_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(
          pk_info.subject_public_key.raw_bytes().len() as u32,
        )
      {
        return Err(ImportKeyError::PublicKeyTooLong);
      }

      let data = pk_info.subject_public_key.raw_bytes().to_vec().into();
      let public_exponent =
        public_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = public_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Public(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::Pkcs8(data) => {
      // 2-3.
      let pk_info = PrivateKeyInfo::from_der(&data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let private_key =
        rsa::pkcs1::RsaPrivateKeyRef::from_der(pk_info.private_key)?;
      validate_rsa_private_key(&private_key)?;

      let bytes_consumed = private_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(pk_info.private_key.len() as u32)
      {
        return Err(ImportKeyError::PrivateKeyTooLong);
      }

      let data = pk_info.private_key.to_vec().into();
      let public_exponent =
        private_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = private_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Private(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::JwkPublicRsa { .. } | KeyData::JwkPrivateRsa { .. } => {
      import_key_rsa_jwk(key_data)
    }
    _ => Err(SharedError::UnsupportedFormat.into()),
  }
}

fn import_key_rsapss(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::Spki(data) => {
      // 2-3.
      let pk_info = spki::SubjectPublicKeyInfoRef::try_from(&*data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let public_key = rsa::pkcs1::RsaPublicKeyRef::from_der(
        pk_info.subject_public_key.raw_bytes(),
      )?;
      validate_rsa_public_key(&public_key)?;

      let bytes_consumed = public_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(
          pk_info.subject_public_key.raw_bytes().len() as u32,
        )
      {
        return Err(ImportKeyError::PublicKeyTooLong);
      }

      let data = pk_info.subject_public_key.raw_bytes().to_vec().into();
      let public_exponent =
        public_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = public_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Public(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::Pkcs8(data) => {
      // 2-3.
      let pk_info = PrivateKeyInfo::from_der(&data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let private_key =
        rsa::pkcs1::RsaPrivateKeyRef::from_der(pk_info.private_key)?;
      validate_rsa_private_key(&private_key)?;

      let bytes_consumed = private_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(pk_info.private_key.len() as u32)
      {
        return Err(ImportKeyError::PrivateKeyTooLong);
      }

      let data = pk_info.private_key.to_vec().into();
      let public_exponent =
        private_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = private_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Private(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::JwkPublicRsa { .. } | KeyData::JwkPrivateRsa { .. } => {
      import_key_rsa_jwk(key_data)
    }
    _ => Err(SharedError::UnsupportedFormat.into()),
  }
}

fn import_key_rsaoaep(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::Spki(data) => {
      // 2-3.
      let pk_info = spki::SubjectPublicKeyInfoRef::try_from(&*data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let public_key = rsa::pkcs1::RsaPublicKeyRef::from_der(
        pk_info.subject_public_key.raw_bytes(),
      )?;
      validate_rsa_public_key(&public_key)?;

      let bytes_consumed = public_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(
          pk_info.subject_public_key.raw_bytes().len() as u32,
        )
      {
        return Err(ImportKeyError::PublicKeyTooLong);
      }

      let data = pk_info.subject_public_key.raw_bytes().to_vec().into();
      let public_exponent =
        public_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = public_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Public(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::Pkcs8(data) => {
      // 2-3.
      let pk_info = PrivateKeyInfo::from_der(&data)?;

      // 4-5.
      let alg = pk_info.algorithm.oid;

      // 6-7. (skipped, only support rsaEncryption for interoperability)
      if alg != RSA_ENCRYPTION_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 8-9.
      let private_key =
        rsa::pkcs1::RsaPrivateKeyRef::from_der(pk_info.private_key)?;
      validate_rsa_private_key(&private_key)?;

      let bytes_consumed = private_key.encoded_len()?;

      if bytes_consumed
        != rsa::pkcs1::der::Length::new(pk_info.private_key.len() as u32)
      {
        return Err(ImportKeyError::PrivateKeyTooLong);
      }

      let data = pk_info.private_key.to_vec().into();
      let public_exponent =
        private_key.public_exponent.as_bytes().to_vec().into();
      let modulus_length = private_key.modulus.as_bytes().len() * 8;

      Ok(ImportKeyResult::Rsa {
        raw_data: RustRawKeyData::Private(data),
        modulus_length,
        public_exponent,
      })
    }
    KeyData::JwkPublicRsa { .. } | KeyData::JwkPrivateRsa { .. } => {
      import_key_rsa_jwk(key_data)
    }
    _ => Err(SharedError::UnsupportedFormat.into()),
  }
}

fn decode_b64url_to_field_bytes<C: elliptic_curve::Curve>(
  b64: &str,
) -> Result<elliptic_curve::FieldBytes<C>, ImportKeyError> {
  // (Ende only.) JWA 6.2.1.2, 6.2.1.3 and 6.2.2.1: the octet string MUST be
  // the full size of a coordinate (or of the order, for "d"). Upstream reads
  // the value as an integer, so short values and values with extra leading
  // zero bytes were accepted.
  let val = BASE64_URL_SAFE_FORGIVING
    .decode(b64)
    .map_err(|_| ImportKeyError::InvalidB64Coordinate)?;

  let mut bytes = elliptic_curve::FieldBytes::<C>::default();
  if val.len() != bytes.len() {
    return Err(ImportKeyError::InvalidB64Coordinate);
  }
  bytes.copy_from_slice(&val);

  Ok(bytes)
}

/// Returns true if `data` is a SEC1 encoded point that lies on `named_curve`
/// and is not the point at infinity.
fn is_valid_ec_public_point(data: &[u8], named_curve: EcNamedCurve) -> bool {
  match named_curve {
    EcNamedCurve::P256 => p256::PublicKey::from_sec1_bytes(data).is_ok(),
    EcNamedCurve::P384 => p384::PublicKey::from_sec1_bytes(data).is_ok(),
    EcNamedCurve::P521 => p521::PublicKey::from_sec1_bytes(data).is_ok(),
  }
}

fn invalid_ec_point_error(named_curve: EcNamedCurve) -> ImportKeyError {
  match named_curve {
    EcNamedCurve::P256 => ImportKeyError::InvalidP256ECPoint,
    EcNamedCurve::P384 => ImportKeyError::InvalidP384ECPoint,
    EcNamedCurve::P521 => ImportKeyError::InvalidP521ECPoint,
  }
}

fn import_key_ec_jwk_to_point(
  x: String,
  y: String,
  named_curve: EcNamedCurve,
) -> Result<Vec<u8>, ImportKeyError> {
  let point_bytes = match named_curve {
    EcNamedCurve::P256 => {
      let x = decode_b64url_to_field_bytes::<p256::NistP256>(&x)?;
      let y = decode_b64url_to_field_bytes::<p256::NistP256>(&y)?;

      p256::EncodedPoint::from_affine_coordinates(&x, &y, false).to_bytes()
    }
    EcNamedCurve::P384 => {
      let x = decode_b64url_to_field_bytes::<p384::NistP384>(&x)?;
      let y = decode_b64url_to_field_bytes::<p384::NistP384>(&y)?;

      p384::EncodedPoint::from_affine_coordinates(&x, &y, false).to_bytes()
    }
    EcNamedCurve::P521 => {
      let x = decode_b64url_to_field_bytes::<p521::NistP521>(&x)?;
      let y = decode_b64url_to_field_bytes::<p521::NistP521>(&y)?;

      p521::EncodedPoint::from_affine_coordinates(&x, &y, false).to_bytes()
    }
  };

  if !is_valid_ec_public_point(&point_bytes, named_curve) {
    return Err(invalid_ec_point_error(named_curve));
  }

  Ok(point_bytes.to_vec())
}

fn import_key_ec_jwk(
  key_data: KeyData,
  named_curve: EcNamedCurve,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::JwkPublicEc { x, y } => {
      let point_bytes = import_key_ec_jwk_to_point(x, y, named_curve)?;

      Ok(ImportKeyResult::Ec {
        raw_data: RustRawKeyData::Public(point_bytes.into()),
      })
    }
    KeyData::JwkPrivateEc { x, y, d } => {
      // (Ende only.) Upstream ignores "x" and "y" of a private key. Check
      // them like a public key's and require them to be the public key of
      // "d", so a malformed or mismatched JWK is rejected.
      let point_bytes = import_key_ec_jwk_to_point(x, y, named_curve)?;
      let pkcs8_der = match named_curve {
        EcNamedCurve::P256 => {
          let d = decode_b64url_to_field_bytes::<p256::NistP256>(&d)?;
          let pk = p256::SecretKey::from_bytes(&d)?;
          if pk.public_key().to_encoded_point(false).as_bytes()
            != point_bytes.as_slice()
          {
            return Err(ImportKeyError::KeyPairMismatch);
          }

          pk.to_pkcs8_der()
            .map_err(|_| ImportKeyError::InvalidJWKPrivateKey)?
        }
        EcNamedCurve::P384 => {
          let d = decode_b64url_to_field_bytes::<p384::NistP384>(&d)?;
          let pk = p384::SecretKey::from_bytes(&d)?;
          if pk.public_key().to_encoded_point(false).as_bytes()
            != point_bytes.as_slice()
          {
            return Err(ImportKeyError::KeyPairMismatch);
          }

          pk.to_pkcs8_der()
            .map_err(|_| ImportKeyError::InvalidJWKPrivateKey)?
        }
        EcNamedCurve::P521 => {
          let d = decode_b64url_to_field_bytes::<p521::NistP521>(&d)?;
          let pk = p521::SecretKey::from_bytes(&d)?;
          if pk.public_key().to_encoded_point(false).as_bytes()
            != point_bytes.as_slice()
          {
            return Err(ImportKeyError::KeyPairMismatch);
          }

          pk.to_pkcs8_der()
            .map_err(|_| ImportKeyError::InvalidJWKPrivateKey)?
        }
      };

      Ok(ImportKeyResult::Ec {
        raw_data: RustRawKeyData::Private(pkcs8_der.as_bytes().to_vec().into()),
      })
    }
    _ => unreachable!(),
  }
}

/// (Ende only.) WebCrypto EC "import key", pkcs8: parse the privateKey field
/// as an RFC 5915 ECPrivateKey, and "If the parameters field of ecPrivateKey
/// is present, and ... does not contain the same object identifier as the
/// parameters field of the privateKeyAlgorithm ..., then throw a DataError."
/// Upstream stored the DER without parsing it, so an invalid scalar or a
/// foreign embedded public key imported, and the latter was exported again
/// as is. The scalar must be valid for the curve, and an embedded public key
/// must be the key of the scalar.
fn validate_ec_private_key(
  sec1_der: &[u8],
  named_curve: EcNamedCurve,
  curve_oid: spki::der::asn1::ObjectIdentifier,
) -> Result<(), ImportKeyError> {
  let fields = EcPrivateKeyFields::decode(sec1_der)
    .map_err(|_| ImportKeyError::InvalidKeyData)?;
  if fields.parameters.is_some_and(|oid| oid != curve_oid) {
    return Err(ImportKeyError::CurveMismatch);
  }
  let public_key = fields.public_key.as_deref();
  let matches = match named_curve {
    EcNamedCurve::P256 => {
      let secret = p256::SecretKey::from_slice(&fields.private_key)
        .map_err(|_| ImportKeyError::InvalidKeyData)?;
      public_key.is_none_or(|pk| {
        p256::PublicKey::from_sec1_bytes(pk)
          .is_ok_and(|pk| pk == secret.public_key())
      })
    }
    EcNamedCurve::P384 => {
      let secret = p384::SecretKey::from_slice(&fields.private_key)
        .map_err(|_| ImportKeyError::InvalidKeyData)?;
      public_key.is_none_or(|pk| {
        p384::PublicKey::from_sec1_bytes(pk)
          .is_ok_and(|pk| pk == secret.public_key())
      })
    }
    EcNamedCurve::P521 => {
      let secret = p521::SecretKey::from_slice(&fields.private_key)
        .map_err(|_| ImportKeyError::InvalidKeyData)?;
      public_key.is_none_or(|pk| {
        p521::PublicKey::from_sec1_bytes(pk)
          .is_ok_and(|pk| pk == secret.public_key())
      })
    }
  };
  if !matches {
    return Err(ImportKeyError::KeyPairMismatch);
  }
  Ok(())
}

/// The fields of an RFC 5915 ECPrivateKey.
struct EcPrivateKeyFields {
  private_key: Vec<u8>,
  parameters: Option<spki::der::asn1::ObjectIdentifier>,
  public_key: Option<Vec<u8>>,
}

impl EcPrivateKeyFields {
  fn decode(der: &[u8]) -> spki::der::Result<Self> {
    use spki::der::Reader;
    use spki::der::SliceReader;
    use spki::der::TagNumber;
    use spki::der::asn1::BitStringRef;
    use spki::der::asn1::ContextSpecific;
    use spki::der::asn1::ObjectIdentifier;
    use spki::der::asn1::OctetStringRef;

    let mut reader = SliceReader::new(der)?;
    let fields = reader.sequence(|r| {
      // ecPrivkeyVer1
      if <u8 as spki::der::Decode>::decode(r)? != 1 {
        return Err(spki::der::Tag::Integer.value_error());
      }
      let private_key = OctetStringRef::decode(r)?.as_bytes().to_vec();
      let parameters =
        ContextSpecific::<ObjectIdentifier>::decode_explicit(r, TagNumber::N0)?
          .map(|field| field.value);
      let public_key =
        ContextSpecific::<BitStringRef<'_>>::decode_explicit(r, TagNumber::N1)?
          .map(|field| field.value.raw_bytes().to_vec());
      Ok(Self {
        private_key,
        parameters,
        public_key,
      })
    })?;
    reader.finish(fields)
  }
}

pub struct ECParametersSpki {
  pub named_curve_alg: spki::der::asn1::ObjectIdentifier,
}

impl<'a> TryFrom<spki::der::asn1::AnyRef<'a>> for ECParametersSpki {
  type Error = spki::der::Error;

  fn try_from(
    any: spki::der::asn1::AnyRef<'a>,
  ) -> spki::der::Result<ECParametersSpki> {
    let x = any.try_into()?;

    Ok(Self { named_curve_alg: x })
  }
}

fn import_key_ec(
  key_data: KeyData,
  named_curve: EcNamedCurve,
) -> Result<ImportKeyResult, ImportKeyError> {
  match key_data {
    KeyData::Raw(data) => {
      // The point is parsed and validated, ultimately the original data is
      // returned though.
      match named_curve {
        EcNamedCurve::P256 => {
          // 1-2.
          let point = p256::EncodedPoint::from_bytes(&data)
            .map_err(|_| ImportKeyError::InvalidP256ECPoint)?;
          // 3.
          if point.is_identity() {
            return Err(ImportKeyError::InvalidP256ECPoint);
          }
        }
        EcNamedCurve::P384 => {
          // 1-2.
          let point = p384::EncodedPoint::from_bytes(&data)
            .map_err(|_| ImportKeyError::InvalidP384ECPoint)?;
          // 3.
          if point.is_identity() {
            return Err(ImportKeyError::InvalidP384ECPoint);
          }
        }
        EcNamedCurve::P521 => {
          // 1-2.
          let point = p521::EncodedPoint::from_bytes(&data)
            .map_err(|_| ImportKeyError::InvalidP521ECPoint)?;
          // 3.
          if point.is_identity() {
            return Err(ImportKeyError::InvalidP521ECPoint);
          }
        }
      };
      if !is_valid_ec_public_point(&data, named_curve) {
        return Err(invalid_ec_point_error(named_curve));
      }
      Ok(ImportKeyResult::Ec {
        raw_data: RustRawKeyData::Public(data.to_vec().into()),
      })
    }
    KeyData::Pkcs8(data) => {
      let pk = PrivateKeyInfo::from_der(data.as_ref())
        .map_err(|_| ImportKeyError::ExpectedValidPkcs8Data)?;
      let named_curve_alg = pk
        .algorithm
        .parameters
        .ok_or(ImportKeyError::MalformedParameters)?
        .try_into()
        .map_err(|_| ImportKeyError::MalformedParameters)?;

      let pk_named_curve = match named_curve_alg {
        // id-secp256r1
        ID_SECP256R1_OID => Some(EcNamedCurve::P256),
        // id-secp384r1
        ID_SECP384R1_OID => Some(EcNamedCurve::P384),
        // id-secp521r1
        ID_SECP521R1_OID => Some(EcNamedCurve::P521),
        _ => None,
      };

      if pk_named_curve != Some(named_curve) {
        return Err(ImportKeyError::CurveMismatch);
      }
      validate_ec_private_key(pk.private_key, named_curve, named_curve_alg)?;

      Ok(ImportKeyResult::Ec {
        raw_data: RustRawKeyData::Private(data.to_vec().into()),
      })
    }
    KeyData::Spki(data) => {
      // 2-3.
      let pk_info = spki::SubjectPublicKeyInfoRef::try_from(&*data)?;

      // 4.
      let alg = pk_info.algorithm.oid;
      // id-ecPublicKey
      if alg != elliptic_curve::ALGORITHM_OID {
        return Err(ImportKeyError::UnsupportedAlgorithm);
      }

      // 5-7.
      let params = ECParametersSpki::try_from(
        pk_info
          .algorithm
          .parameters
          .ok_or(ImportKeyError::MalformedParameters)?,
      )
      .map_err(|_| ImportKeyError::MalformedParameters)?;

      // 8-9.
      let named_curve_alg = params.named_curve_alg;
      let pk_named_curve = match named_curve_alg {
        // id-secp256r1
        ID_SECP256R1_OID => Some(EcNamedCurve::P256),
        // id-secp384r1
        ID_SECP384R1_OID => Some(EcNamedCurve::P384),
        // id-secp521r1
        ID_SECP521R1_OID => Some(EcNamedCurve::P521),
        _ => None,
      };

      // 10.
      let encoded_key;

      if let Some(pk_named_curve) = pk_named_curve {
        let pk = pk_info.subject_public_key;

        encoded_key = pk.raw_bytes().to_vec();

        let bytes_consumed = match named_curve {
          EcNamedCurve::P256 => {
            let point = p256::EncodedPoint::from_bytes(&*encoded_key)
              .map_err(|_| ImportKeyError::InvalidP256ECSPKIData)?;
            if point.is_identity() {
              return Err(ImportKeyError::InvalidP256ECPoint);
            }

            point.as_bytes().len()
          }
          EcNamedCurve::P384 => {
            let point = p384::EncodedPoint::from_bytes(&*encoded_key)
              .map_err(|_| ImportKeyError::InvalidP384ECSPKIData)?;

            if point.is_identity() {
              return Err(ImportKeyError::InvalidP384ECPoint);
            }

            point.as_bytes().len()
          }
          EcNamedCurve::P521 => {
            let point = p521::EncodedPoint::from_bytes(&*encoded_key)
              .map_err(|_| ImportKeyError::InvalidP521ECSPKIData)?;

            if point.is_identity() {
              return Err(ImportKeyError::InvalidP521ECPoint);
            }

            point.as_bytes().len()
          }
        };

        if bytes_consumed != pk_info.subject_public_key.raw_bytes().len() {
          return Err(ImportKeyError::PublicKeyTooLong);
        }

        // 11.
        if named_curve != pk_named_curve {
          return Err(ImportKeyError::CurveMismatch);
        }

        if !is_valid_ec_public_point(&encoded_key, named_curve) {
          return Err(invalid_ec_point_error(named_curve));
        }
      } else {
        return Err(ImportKeyError::UnsupportedNamedCurve);
      }

      Ok(ImportKeyResult::Ec {
        raw_data: RustRawKeyData::Public(encoded_key.into()),
      })
    }
    KeyData::JwkPublicEc { .. } | KeyData::JwkPrivateEc { .. } => {
      import_key_ec_jwk(key_data, named_curve)
    }
    _ => Err(SharedError::UnsupportedFormat.into()),
  }
}

fn import_key_aes(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  Ok(match key_data {
    KeyData::JwkSecret { k } => {
      let data = BASE64_URL_SAFE_FORGIVING
        .decode(k)
        .map_err(|_| ImportKeyError::InvalidKeyData)?;
      ImportKeyResult::Hmac {
        raw_data: RustRawKeyData::Secret(data.into()),
      }
    }
    _ => return Err(SharedError::UnsupportedFormat.into()),
  })
}

fn import_key_hmac(
  key_data: KeyData,
) -> Result<ImportKeyResult, ImportKeyError> {
  Ok(match key_data {
    KeyData::JwkSecret { k } => {
      let data = BASE64_URL_SAFE_FORGIVING
        .decode(k)
        .map_err(|_| ImportKeyError::InvalidKeyData)?;
      ImportKeyResult::Hmac {
        raw_data: RustRawKeyData::Secret(data.into()),
      }
    }
    _ => return Err(SharedError::UnsupportedFormat.into()),
  })
}
