// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) AES-GCM for the IV and tag lengths the `aes-gcm` crate can't
//! take at runtime: any IV length NIST SP 800-38D allows, and tags shorter
//! than 128 bits. Upstream Deno supports only 96- and 128-bit IVs and rejects
//! truncated tags on decrypt. The construction is the one the `aes-gcm`
//! crate uses (AES-CTR with a 32-bit counter, GHASH from `ghash`), with the
//! IV length and the tag length chosen at runtime.
//!
//! <https://nvlpubs.nist.gov/nistpubs/Legacy/SP/nistspecialpublication800-38d.pdf>

use aes::cipher::BlockCipher;
use aes::cipher::BlockEncrypt;
use aes::cipher::BlockSizeUser;
use aes::cipher::InnerIvInit;
use aes::cipher::StreamCipherCore;
use aes::cipher::consts::U16;
use ghash::Block;
use ghash::GHash;
use ghash::universal_hash::KeyInit;
use ghash::universal_hash::UniversalHash;
use subtle::ConstantTimeEq;

type Ctr32BE<B> = ctr::CtrCore<B, ctr::flavors::Ctr32BE>;

/// SP 800-38D 5.2.1.1: len(IV) and len(A) are at most 2^64 - 1 bits.
const MAX_IV_OR_AAD_BYTES: u64 = u64::MAX / 8;
/// SP 800-38D 5.2.1.1: len(P) is at most 2^39 - 256 bits, which keeps the
/// 32-bit counter from wrapping.
const MAX_TEXT_BYTES: u64 = ((1 << 39) - 256) / 8;
/// SP 800-38D 5.2.1.2: 96 bits is the shortest tag for general use.
const MIN_TAG_BYTES: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum GcmError {
  #[error("AES-GCM iv must be between 1 and 2^61 - 1 bytes")]
  IvLength,
  #[error("AES-GCM data is too long")]
  TooLong,
  #[error("AES-GCM tag must be between 96 and 128 bits")]
  TagLength,
  #[error("Decryption failed")]
  Inauthentic,
}

/// Encrypts `buf` in place (SP 800-38D 7.1) and returns the full 128-bit
/// tag. The caller truncates it to the requested length (MSB_t).
pub fn seal<B>(
  cipher: &B,
  iv: &[u8],
  aad: &[u8],
  buf: &mut [u8],
) -> Result<Block, GcmError>
where
  B: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt,
{
  let (ghash, ctr, mask) = init(cipher, iv, aad, buf)?;
  ctr.apply_keystream_partial(buf.into());
  Ok(compute_tag(ghash, mask, aad, buf))
}

/// Checks `tag` (12 to 16 bytes) against `buf` and decrypts `buf` in place
/// only if it matches (SP 800-38D 7.2). On failure `buf` is left as it was.
pub fn open<B>(
  cipher: &B,
  iv: &[u8],
  aad: &[u8],
  buf: &mut [u8],
  tag: &[u8],
) -> Result<(), GcmError>
where
  B: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt,
{
  if !(MIN_TAG_BYTES..=16).contains(&tag.len()) {
    return Err(GcmError::TagLength);
  }
  let (ghash, ctr, mask) = init(cipher, iv, aad, buf)?;
  let expected = compute_tag(ghash, mask, aad, buf);
  if !bool::from(expected[..tag.len()].ct_eq(tag)) {
    return Err(GcmError::Inauthentic);
  }
  ctr.apply_keystream_partial(buf.into());
  Ok(())
}

/// Checks the input lengths, derives the hash subkey H and the pre-counter
/// block J0, and returns GHASH keyed with H, a counter at inc32(J0), and the
/// tag mask CIPH_K(J0).
fn init<'a, B>(
  cipher: &'a B,
  iv: &[u8],
  aad: &[u8],
  text: &[u8],
) -> Result<(GHash, Ctr32BE<&'a B>, Block), GcmError>
where
  B: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt,
{
  if iv.is_empty() || iv.len() as u64 > MAX_IV_OR_AAD_BYTES {
    return Err(GcmError::IvLength);
  }
  if aad.len() as u64 > MAX_IV_OR_AAD_BYTES
    || text.len() as u64 > MAX_TEXT_BYTES
  {
    return Err(GcmError::TooLong);
  }

  // H = CIPH_K(0^128)
  let mut h = Block::default();
  cipher.encrypt_block(&mut h);
  let ghash = GHash::new(&h);

  // If len(IV) = 96, J0 = IV || 0^31 || 1; otherwise
  // J0 = GHASH_H(IV || 0^(s+64) || [len(IV)]_64).
  let j0 = if iv.len() == 12 {
    let mut block = Block::default();
    block[..12].copy_from_slice(iv);
    block[15] = 1;
    block
  } else {
    let mut iv_hash = ghash.clone();
    iv_hash.update_padded(iv);
    let mut lengths = Block::default();
    lengths[8..].copy_from_slice(&(iv.len() as u64 * 8).to_be_bytes());
    iv_hash.update(&[lengths]);
    iv_hash.finalize()
  };

  // The first keystream block is CIPH_K(J0); the rest start at inc32(J0).
  let mut ctr = Ctr32BE::inner_iv_init(cipher, &j0);
  let mut mask = Block::default();
  ctr.write_keystream_block(&mut mask);
  Ok((ghash, ctr, mask))
}

/// T = CIPH_K(J0) xor GHASH_H(A || 0^v || C || 0^u || [len(A)]_64 ||
/// [len(C)]_64), untruncated.
fn compute_tag(
  mut ghash: GHash,
  mask: Block,
  aad: &[u8],
  ciphertext: &[u8],
) -> Block {
  ghash.update_padded(aad);
  ghash.update_padded(ciphertext);
  let mut lengths = Block::default();
  lengths[..8].copy_from_slice(&(aad.len() as u64 * 8).to_be_bytes());
  lengths[8..].copy_from_slice(&(ciphertext.len() as u64 * 8).to_be_bytes());
  ghash.update(&[lengths]);
  let mut tag = ghash.finalize();
  for (t, m) in tag.iter_mut().zip(mask.iter()) {
    *t ^= m;
  }
  tag
}

#[cfg(test)]
mod tests {
  use aes::Aes128;
  use aes::Aes256;
  use aes_gcm::AeadInPlace;
  use aes_gcm::aead::generic_array::ArrayLength;
  use aes_gcm::aead::generic_array::GenericArray;
  use aes_gcm::aead::generic_array::typenum::U12;

  use super::*;

  fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
      .step_by(2)
      .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
      .collect()
  }

  // McGrew & Viega, "The Galois/Counter Mode of Operation (GCM)", Test
  // Cases 5 (64-bit IV) and 6 (480-bit IV); OpenSSL 3 gives the same output.
  const KEY: &str = "feffe9928665731c6d6a8f9467308308";
  const PLAINTEXT: &str = "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39";
  const AAD: &str = "feedfacedeadbeeffeedfacedeadbeefabaddad2";
  const VECTORS: [(&str, &str, &str); 2] = [
    (
      "cafebabefacedbad",
      "61353b4c2806934a777ff51fa22a4755699b2a714fcdc6f83766e5f97b6c742373806900e49f24b22b097544d4896b424989b5e1ebac0f07c23f4598",
      "3612d2e79e3b0785561be14aaca2fccb",
    ),
    (
      "9313225df88406e555909c5aff5269aa6a7a9538534f7da1e4c303d2a318a728c3c0c95156809539fcf0e2429a6b525416aedbf5a0de6a57a637b39b",
      "8ce24998625615b603a033aca13fb894be9112a5c3a211a8ba262a3cca7e2ca701e4a9a4fba43c90ccdcb281d48c7c6fd62875d2aca417034c34aee5",
      "619cc5aefffe0bfa462af43c1699d050",
    ),
  ];

  fn cipher() -> Aes128 {
    Aes128::new_from_slice(&hex(KEY)).unwrap()
  }

  #[test]
  fn seal_matches_known_answers_for_non_96_bit_ivs() {
    for (iv, ciphertext, tag) in VECTORS {
      let mut buf = hex(PLAINTEXT);
      let full_tag = seal(&cipher(), &hex(iv), &hex(AAD), &mut buf).unwrap();
      assert_eq!(buf, hex(ciphertext));
      assert_eq!(full_tag.to_vec(), hex(tag));
    }
  }

  #[test]
  fn open_accepts_truncated_tags() {
    for (iv, ciphertext, tag) in VECTORS {
      for tag_bytes in 12..=16 {
        let mut buf = hex(ciphertext);
        open(
          &cipher(),
          &hex(iv),
          &hex(AAD),
          &mut buf,
          &hex(tag)[..tag_bytes],
        )
        .unwrap();
        assert_eq!(buf, hex(PLAINTEXT));
      }
    }
  }

  #[test]
  fn open_rejects_altered_tag_and_keeps_ciphertext() {
    let (iv, ciphertext, tag) = VECTORS[1];
    for tag_bytes in [12, 16] {
      let mut tag = hex(tag)[..tag_bytes].to_vec();
      tag[tag_bytes - 1] ^= 1;
      let mut buf = hex(ciphertext);
      let err = open(&cipher(), &hex(iv), &hex(AAD), &mut buf, &tag);
      assert!(matches!(err, Err(GcmError::Inauthentic)));
      assert_eq!(buf, hex(ciphertext));
    }
  }

  #[test]
  fn rejects_empty_iv_and_short_tags() {
    let mut buf = hex(PLAINTEXT);
    assert!(matches!(
      seal(&cipher(), &[], &[], &mut buf),
      Err(GcmError::IvLength)
    ));
    let (iv, ciphertext, tag) = VECTORS[0];
    for tag_bytes in [0, 4, 8, 11] {
      let mut buf = hex(ciphertext);
      let err = open(
        &cipher(),
        &hex(iv),
        &hex(AAD),
        &mut buf,
        &hex(tag)[..tag_bytes],
      );
      assert!(matches!(err, Err(GcmError::TagLength)));
    }
  }

  // Both J0 derivations must agree with the `aes-gcm` crate, which fixes the
  // IV length at compile time: 96 bits (J0 = IV || 0^31 || 1) and 128 bits
  // (J0 from GHASH).
  fn check_against_aes_gcm_crate<N: ArrayLength<u8>>() {
    let key = [7u8; 32];
    let iv = vec![9u8; N::to_usize()];
    let crate_cipher =
      aes_gcm::AesGcm::<Aes256, N>::new_from_slice(&key).unwrap();
    for len in [0, 1, 15, 16, 17, 64] {
      let plaintext: Vec<u8> = (0..len as u8).collect();
      let mut expected = plaintext.clone();
      let expected_tag = crate_cipher
        .encrypt_in_place_detached(
          GenericArray::from_slice(&iv),
          b"aad",
          &mut expected,
        )
        .unwrap();
      let mut buf = plaintext.clone();
      let tag = seal(
        &Aes256::new_from_slice(&key).unwrap(),
        &iv,
        b"aad",
        &mut buf,
      )
      .unwrap();
      assert_eq!(buf, expected);
      assert_eq!(tag, expected_tag);
    }
  }

  #[test]
  fn matches_aes_gcm_crate() {
    check_against_aes_gcm_crate::<U12>();
    check_against_aes_gcm_crate::<U16>();
  }
}
