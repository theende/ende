// Copyright 2018-2026 the Deno authors. MIT license.

pub mod bitmap;
mod image_ops;
pub use image;
use image::ColorType;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum ImageError {
  /// Image formats that is 32-bit depth are not supported currently due to the following reasons:
  /// - e.g. OpenEXR, it's not covered by the spec.
  /// - JPEG XL supported by WebKit, but it cannot be called a standard today.
  ///   https://github.com/whatwg/mimesniff/issues/143
  ///
  #[class(type)]
  #[error("Unsupported color type and bit depth: '{0:?}'")]
  UnsupportedColorType(ColorType),
  #[class("DOMExceptionInvalidStateError")]
  #[error("Cannot decode image '{0}'")]
  InvalidImage(image::ImageError),
  #[class("DOMExceptionInvalidStateError")]
  #[error(
    "The chunk data is not big enough with the specified width: {0} and height: {1}"
  )]
  NotBigEnoughChunk(u32, u32),
  #[class("DOMExceptionInvalidStateError")]
  #[error("The width: {0} or height: {1} could not be zero")]
  InvalidSizeZero(u32, u32),
  #[class(range)]
  #[error("The image is too large")]
  TooLarge,
  #[class(generic)]
  #[error(transparent)]
  Lcms(#[from] lcms2::Error),
  #[class(generic)]
  #[error(transparent)]
  Image(#[from] image::ImageError),
}

/// The largest image, in bytes, that may be allocated for an ImageBitmap or an
/// OffscreenCanvas. Allocating more would abort the process.
const MAX_IMAGE_BYTES: u64 = 1 << 31;

/// Fails with [`ImageError::TooLarge`] if an image of the given size would
/// need more than [`MAX_IMAGE_BYTES`] (or overflow computing that).
pub fn check_image_size(
  width: u32,
  height: u32,
  color: ColorType,
) -> Result<(), ImageError> {
  u64::from(width)
    .checked_mul(u64::from(height))
    .and_then(|pixels| pixels.checked_mul(u64::from(color.bytes_per_pixel())))
    .filter(|bytes| *bytes <= MAX_IMAGE_BYTES)
    .map(|_| ())
    .ok_or(ImageError::TooLarge)
}

impl ImageError {
  /// Convert an [`image::ImageError`] to an [`ImageError::InvalidImage`].
  fn image_error_to_invalid_image(error: image::ImageError) -> Self {
    ImageError::InvalidImage(error)
  }
}

ende_core::extension!(
  ende_image,
  deps = [ende_webidl, ende_web, ende_webgpu],
  ops = [
    bitmap::op_create_image_bitmap,
    bitmap::op_image_bitmap_color_type,
    bitmap::op_image_bitmap_from_clone_data,
    bitmap::op_image_bitmap_transfer,
    bitmap::op_image_bitmap_receive,
  ],
  objects = [bitmap::ImageBitmap],
  lazy_loaded_esm = ["01_image.js"],
);
