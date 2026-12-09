// Copyright 2018-2026 the Deno authors. MIT license.

// (Ende only.) Ed448 (RFC 8032, pure Ed448 with a context) for WebCrypto.

use ed448_goldilocks::Signature;
use ed448_goldilocks::SigningKey;
use ed448_goldilocks::VerifyingKey;
use ed448_goldilocks::elliptic_curve::bigint::U448;

pub const KEY_LENGTH: usize = 57;
pub const SIGNATURE_LENGTH: usize = 114;
/// RFC 8032 section 5.2: a context is at most 255 octets.
pub const MAX_CONTEXT_LENGTH: usize = 255;

/// p = 2^448 - 2^224 - 1, the field modulus.
const FIELD_MODULUS: U448 = U448::from_be_hex(
  "fffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
);

/// The public key of the 57-byte private key `seed` (RFC 8032 section
/// 5.2.5), or `None` if `seed` has the wrong length.
pub fn public_key(seed: &[u8]) -> Option<[u8; KEY_LENGTH]> {
  let key = SigningKey::try_from(seed).ok()?;
  Some(key.verifying_key().to_bytes())
}

/// Sign `message` with context `context` (RFC 8032 section 5.2.6). `None` if
/// `seed` has the wrong length or `context` is longer than 255 octets.
pub fn sign(
  seed: &[u8],
  context: &[u8],
  message: &[u8],
) -> Option<[u8; SIGNATURE_LENGTH]> {
  let key = SigningKey::try_from(seed).ok()?;
  let signature = key.sign_ctx(context, message).ok()?;
  Some(signature.to_bytes())
}

/// Verify `signature` over `message` with context `context` (RFC 8032 section
/// 5.2.7, cofactorless equation).
///
/// Returns false for a malformed public key, R or S, and, as WebCrypto
/// Ed448 verify requires, for a public key or R that is a small-order point.
/// ed448-goldilocks rejects any point outside the prime-order subgroup, which
/// covers the small-order ones; it also rejects mixed-order points, which
/// the cofactorless equation would otherwise evaluate.
pub fn verify(
  public_key: &[u8],
  context: &[u8],
  message: &[u8],
  signature: &[u8],
) -> bool {
  if context.len() > MAX_CONTEXT_LENGTH {
    return false;
  }
  let Ok(public_key) = <[u8; KEY_LENGTH]>::try_from(public_key) else {
    return false;
  };
  let Ok(signature) = Signature::from_slice(signature) else {
    return false;
  };
  // ed448-goldilocks decodes y modulo p and ignores the low seven bits of the
  // last octet; RFC 8032 section 5.2.3 says such a decoding fails.
  if !is_canonical_point(&public_key)
    || !is_canonical_point(signature.r_bytes())
  {
    return false;
  }
  let Ok(key) = VerifyingKey::from_bytes(&public_key) else {
    return false;
  };
  key.verify_ctx(&signature, context, message).is_ok()
}

/// Whether `point` is a canonical encoding (RFC 8032 section 5.2.3): the
/// seven unused bits of the last octet are zero and y < p.
fn is_canonical_point(point: &[u8; KEY_LENGTH]) -> bool {
  point[56] & 0x7f == 0 && U448::from_le_slice(&point[..56]) < FIELD_MODULUS
}

#[cfg(test)]
mod tests {
  use super::*;

  fn from_hex(value: &str) -> Vec<u8> {
    (0..value.len())
      .step_by(2)
      .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
      .collect()
  }

  // RFC 8032 section 7.4, "1 octet" and "1 octet (with context)".
  const SEED: &str = "c4eab05d357007c632f3dbb48489924d552b08fe0c353a0d4a1f00acda2c463afbea67c5e8d2877c5e3bc397a659949ef8021e954e0a12274e";
  const PUBLIC_KEY: &str = "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c0866aea01eb00742802b8438ea4cb82169c235160627b4c3a9480";
  const SIGNATURE: &str = "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779805e0dbcc0aae1cbcee1afb2e027df36bc04dcecbf154336c19f0af7e0a6472905e799f1953d2a0ff3348ab21aa4adafd1d234441cf807c03a00";
  const SIGNATURE_FOO: &str = "d4f8f6131770dd46f40867d6fd5d5055de43541f8c5e35abbcd001b32a89f7d2151f7647f11d8ca2ae279fb842d607217fce6e042f6815ea000c85741de5c8da1144a6a1aba7f96de42505d7a7298524fda538fccbbb754f578c1cad10d54d0d5428407e85dcbc98a49155c13764e66c3c00";

  #[test]
  fn rfc8032_vectors() {
    let seed = from_hex(SEED);
    let public = from_hex(PUBLIC_KEY);
    assert_eq!(public_key(&seed).unwrap().as_slice(), public);
    for (context, signature) in
      [(&b""[..], SIGNATURE), (&b"foo"[..], SIGNATURE_FOO)]
    {
      let signature = from_hex(signature);
      assert_eq!(sign(&seed, context, &[3]).unwrap().as_slice(), signature);
      assert!(verify(&public, context, &[3], &signature));
      assert!(!verify(&public, b"bar", &[3], &signature));
      assert!(!verify(&public, context, &[4], &signature));
    }
  }

  #[test]
  fn context_longer_than_255_octets() {
    let seed = from_hex(SEED);
    let public = from_hex(PUBLIC_KEY);
    let signature = sign(&seed, &[0; 255], &[3]).unwrap();
    assert!(verify(&public, &[0; 255], &[3], &signature));
    assert!(sign(&seed, &[0; 256], &[3]).is_none());
    assert!(!verify(&public, &[0; 256], &[3], &signature));
  }

  #[test]
  fn wrong_lengths() {
    let seed = from_hex(SEED);
    let public = from_hex(PUBLIC_KEY);
    let signature = from_hex(SIGNATURE);
    assert!(public_key(&seed[..56]).is_none());
    assert!(sign(&seed[..56], b"", &[3]).is_none());
    assert!(!verify(&public[..56], b"", &[3], &signature));
    assert!(!verify(&public, b"", &[3], &signature[..113]));
  }

  // Each signature satisfies the cofactorless equation [S]B = R + [k]A for
  // its public key, computed with an independent Python implementation of
  // RFC 8032 section 5.2.
  #[test]
  fn rejects_small_order_and_non_canonical_points() {
    let cases = [
      // Public key (0, -1), a point of order 2.
      (
        "fefffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffffffffffffffffffffffffffffffffffffffffffffffffff00",
        "02",
        "db4baa46045dfb510bbe4083a39d10f6b59a350ea38147ff8235230a98fb0dfa10599cdaa4495d254d96f82d49c7669efad12b53ac6ba2fe80674523010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
      ),
      // Public key the identity point.
      (
        "010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "03",
        "24b455b9fba204aef441bf7c5c62ef094a65caf15c7eb8007dcadcf56604f205efa663255bb6a2dab26907d2b6389961052ed4ac53945d0100674523010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
      ),
      // R the identity point.
      (
        PUBLIC_KEY,
        "03",
        "010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000386d4cea6aa377c2f3d23b55f9f0fcce532c9280a16d701d1855b5ab2562476d0532a54dd97899bf4811383742d142ba5d7bbf391f801c0f00",
      ),
      // Public key with an unused bit of the last octet set.
      (
        "43ba28f430cdff456ae531545f7ecd0ac834a55d9358c0372bfa0c6c6798c0866aea01eb00742802b8438ea4cb82169c235160627b4c3a9481",
        "03",
        "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd77980109897beebf58a30dd7bc49d0c907c7f0ba328ee73c348027d093917337ad29de5b57f0925fe2c4067d72709bce0d4230cfe3e073237f60800",
      ),
      // R with an unused bit of the last octet set.
      (
        PUBLIC_KEY,
        "03",
        "26b8f91727bd62897af15e41eb43c377efb9c610d48f2335cb0bd0087810f4352541b143c4b981b7e18f62de8ccdf633fc1bf037ab7cd779816c374e43e6121d52ba17bd1aaa6b37dc579406742998489bc2cd4bbb665fcd28bd78929ac425f34bd509ba26f89de30262cdb8ba974f012500",
      ),
    ];
    for (public, message, signature) in cases {
      assert!(
        !verify(
          &from_hex(public),
          b"",
          &from_hex(message),
          &from_hex(signature)
        ),
        "{public}"
      );
    }
  }

  #[test]
  fn canonical_point() {
    // y = p - 1 is canonical, y = p + 1 (the identity's y, unreduced) is not.
    let mut point = [0xff; KEY_LENGTH];
    point[0] = 0xfe;
    point[28] = 0xfe;
    point[56] = 0;
    assert!(is_canonical_point(&point));
    // p + 1 = 2^448 - 2^224: the low 28 octets zero, the high 28 0xff.
    let mut identity_plus_p = [0xff; KEY_LENGTH];
    identity_plus_p[..28].fill(0);
    identity_plus_p[56] = 0;
    assert!(!is_canonical_point(&identity_plus_p));
    let mut one = [0; KEY_LENGTH];
    one[0] = 1;
    assert!(is_canonical_point(&one));
    one[56] = 0x80;
    assert!(is_canonical_point(&one));
    one[56] = 0x01;
    assert!(!is_canonical_point(&one));
  }
}
