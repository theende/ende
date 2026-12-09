// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) AES-CTR (NIST SP 800-38A 6.5) for any counter length from 1
//! to 128 bits. Upstream Deno supports only 32, 64 and 128 bits, the sizes
//! the `ctr` crate's flavors fix at compile time; those keep using `ctr`.
//!
//! <https://nvlpubs.nist.gov/nistpubs/Legacy/SP/nistspecialpublication800-38a.pdf>

use aes::Block;
use aes::cipher::BlockEncrypt;
use aes::cipher::BlockSizeUser;
use aes::cipher::consts::U16;

/// Counter blocks encrypted per `encrypt_blocks` call.
const CHUNK_BLOCKS: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum CtrError {
  #[error("AES-CTR counter length must be between 1 and 128 bits")]
  CounterLength,
  #[error("AES-CTR data is too long: the counter would repeat")]
  CounterRepeated,
}

/// Checks that `counter_bits` is 1 to 128 and that `data_len` bytes need at
/// most 2^counter_bits counter blocks. SP 800-38A Appendix B requires the
/// counter blocks of a message to be distinct, and B.1 notes the standard
/// incrementing function on m bits keeps them distinct only for n <= 2^m.
pub fn check_lengths(
  counter_bits: usize,
  data_len: usize,
) -> Result<(), CtrError> {
  if !(1..=128).contains(&counter_bits) {
    return Err(CtrError::CounterLength);
  }
  let blocks = data_len.div_ceil(16) as u128;
  if counter_bits < 128 && blocks > 1u128 << counter_bits {
    return Err(CtrError::CounterRepeated);
  }
  Ok(())
}

/// XORs `data` with the AES-CTR keystream. The rightmost `counter_bits` of
/// `counter` are the counter, incremented mod 2^counter_bits (SP 800-38A
/// B.1); the other bits stay fixed.
pub fn apply_keystream<B>(
  cipher: &B,
  counter: &[u8; 16],
  counter_bits: usize,
  data: &mut [u8],
) -> Result<(), CtrError>
where
  B: BlockEncrypt + BlockSizeUser<BlockSize = U16>,
{
  check_lengths(counter_bits, data.len())?;
  let mask = u128::MAX >> (128 - counter_bits);
  let initial = u128::from_be_bytes(*counter);
  let fixed = initial & !mask;
  let mut count = initial & mask;

  let mut keystream = [Block::default(); CHUNK_BLOCKS];
  for chunk in data.chunks_mut(16 * CHUNK_BLOCKS) {
    let blocks = &mut keystream[..chunk.len().div_ceil(16)];
    for block in blocks.iter_mut() {
      *block = (fixed | count).to_be_bytes().into();
      count = count.wrapping_add(1) & mask;
    }
    cipher.encrypt_blocks(blocks);
    for (byte, key) in chunk.iter_mut().zip(blocks.iter().flatten()) {
      *byte ^= key;
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use aes::Aes128;
  use aes::cipher::KeyInit;
  use aes::cipher::KeyIvInit;
  use aes::cipher::StreamCipher;

  use super::*;

  fn cipher() -> Aes128 {
    Aes128::new_from_slice(&[0x2b; 16]).unwrap()
  }

  // The general path must agree with the `ctr` crate where both apply, with
  // the counter wrapping within the data.
  #[test]
  fn matches_ctr_crate_for_32_64_and_128_bits() {
    let mut counter = [0xa5u8; 16];
    counter[8..].fill(0xff);
    let data: Vec<u8> = (0..200u8).collect();
    let mut expected = data.clone();
    let mut actual = data.clone();
    ctr::Ctr32BE::<Aes128>::new(&[0x2b; 16].into(), &counter.into())
      .apply_keystream(&mut expected);
    apply_keystream(&cipher(), &counter, 32, &mut actual).unwrap();
    assert_eq!(actual, expected);

    let mut expected = data.clone();
    let mut actual = data.clone();
    ctr::Ctr64BE::<Aes128>::new(&[0x2b; 16].into(), &counter.into())
      .apply_keystream(&mut expected);
    apply_keystream(&cipher(), &counter, 64, &mut actual).unwrap();
    assert_eq!(actual, expected);

    let counter = [0xff; 16];
    let mut expected = data.clone();
    let mut actual = data.clone();
    ctr::Ctr128BE::<Aes128>::new(&[0x2b; 16].into(), &counter.into())
      .apply_keystream(&mut expected);
    apply_keystream(&cipher(), &counter, 128, &mut actual).unwrap();
    assert_eq!(actual, expected);
  }

  // A 4-bit counter wraps without carrying into the fixed bits: the block
  // after ...fe, ...ff is ...f0, so the third keystream block equals the
  // first keystream block of a message that starts at ...f0.
  #[test]
  fn wraps_without_carrying_into_fixed_bits() {
    let mut counter = [0xf0u8; 16];
    counter[15] = 0xfe;
    let mut wrapped = [0u8; 48];
    apply_keystream(&cipher(), &counter, 4, &mut wrapped).unwrap();
    counter[15] = 0xf0;
    let mut direct = [0u8; 16];
    apply_keystream(&cipher(), &counter, 4, &mut direct).unwrap();
    assert_eq!(wrapped[32..], direct);
  }

  #[test]
  fn rejects_repeated_counter_blocks_and_bad_lengths() {
    let counter = [0u8; 16];
    let mut fits = [0u8; 16 * 16];
    apply_keystream(&cipher(), &counter, 4, &mut fits).unwrap();
    let mut too_long = [0u8; 16 * 16 + 1];
    assert!(matches!(
      apply_keystream(&cipher(), &counter, 4, &mut too_long),
      Err(CtrError::CounterRepeated)
    ));
    for bits in [0, 129] {
      assert!(matches!(
        apply_keystream(&cipher(), &counter, bits, &mut fits),
        Err(CtrError::CounterLength)
      ));
    }
  }
}
