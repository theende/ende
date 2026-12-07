// Copyright 2018-2026 the Deno authors. MIT license.

use std::cell::RefCell;
use std::rc::Rc;

use deno_error::JsErrorBox;
use ende_core::GarbageCollected;
use ende_core::WebIDL;
use ende_core::cppgc::Ref;
use ende_core::futures::channel::oneshot;
use ende_core::op2;
use ende_core::v8;

use crate::Instance;
use crate::buffer::GPUBuffer;
use crate::command_buffer::GPUCommandBuffer;
use crate::error::GPUGenericError;
use crate::texture::GPUTexture;
use crate::texture::GPUTextureAspect;
use crate::webidl::GPUExtent3D;
use crate::webidl::GPUOrigin3D;

pub struct GPUQueue {
  pub instance: Instance,
  pub error_handler: super::error::ErrorHandler,

  pub label: String,

  pub id: wgpu_core::id::QueueId,
  pub device: wgpu_core::id::DeviceId,
}

impl Drop for GPUQueue {
  fn drop(&mut self) {
    self.instance.queue_drop(self.id);
  }
}

// SAFETY: we're sure this can be GCed
unsafe impl GarbageCollected for GPUQueue {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}
  fn get_name(&self) -> &'static std::ffi::CStr {
    c"GPUQueue"
  }
}

#[op2]
impl GPUQueue {
  #[constructor]
  #[cppgc]
  fn constructor(_: bool) -> Result<GPUQueue, GPUGenericError> {
    Err(GPUGenericError::InvalidConstructor)
  }

  #[getter]
  #[string]
  fn label(&self) -> String {
    self.label.clone()
  }
  #[setter]
  #[string]
  fn label(&self, #[webidl] _label: String) {
    // TODO(@crowlKats): no-op, needs wpgu to implement changing the label
  }

  #[required(1)]
  #[undefined]
  fn submit(
    &self,
    #[webidl] command_buffers: Vec<Ref<GPUCommandBuffer>>,
  ) -> Result<(), JsErrorBox> {
    let ids = command_buffers
      .into_iter()
      .map(|cb| cb.id)
      .collect::<Vec<_>>();

    let err = self.instance.queue_submit(self.id, &ids).err();

    if let Some((_, err)) = err {
      self.error_handler.push_error(Some(err));
    }

    Ok(())
  }

  // In the successful case, the promise should resolve to undefined, but
  // `#[undefined]` does not seem to work here.
  // https://github.com/denoland/deno/issues/29603
  async fn on_submitted_work_done(&self) -> Result<(), JsErrorBox> {
    let (sender, receiver) = oneshot::channel::<()>();

    let callback = Box::new(move || {
      sender.send(()).unwrap();
    });

    self
      .instance
      .queue_on_submitted_work_done(self.id, callback);

    let done = Rc::new(RefCell::new(false));
    let done_ = done.clone();
    let device_poll_fut = async move {
      while !*done.borrow() {
        {
          self
            .instance
            .device_poll(self.device, wgpu_types::PollType::wait_indefinitely())
            .unwrap();
        }
        // device_poll(wait_indefinitely) already ran the callback: yield
        // so receiver_fut can set `done`, instead of a fixed 10ms sleep.
        tokio::task::yield_now().await;
      }
      Ok::<(), JsErrorBox>(())
    };

    let receiver_fut = async move {
      receiver
        .await
        .map_err(|e| JsErrorBox::generic(e.to_string()))?;
      let mut done = done_.borrow_mut();
      *done = true;
      Ok::<(), JsErrorBox>(())
    };

    tokio::try_join!(device_poll_fut, receiver_fut)?;

    Ok(())
  }

  #[required(3)]
  #[undefined]
  fn write_buffer<'a>(
    &self,
    scope: &mut v8::PinScope<'a, '_>,
    #[webidl] buffer: Ref<GPUBuffer>,
    #[webidl(options(enforce_range = true))] buffer_offset: u64,
    data_arg: v8::Local<'a, v8::Value>,
    #[webidl(default = 0, options(enforce_range = true))] data_offset: u64,
    #[webidl(options(enforce_range = true))] size: Option<u64>,
  ) -> Result<(), JsErrorBox> {
    // Per the WebGPU spec, dataOffset and size are in elements (not bytes)
    // when data is a TypedArray, and in bytes otherwise.
    // `data` is an `AllowSharedBufferSource`, which accepts neither resizable
    // ArrayBuffers nor growable SharedArrayBuffers (no `[AllowResizable]`),
    // whether passed directly or viewed through an ArrayBufferView.
    let (buf, bytes_per_element) = if let Ok(typed_array) =
      v8::Local::<v8::TypedArray>::try_from(data_arg)
    {
      reject_resizable(typed_array.get_backing_store().as_deref())?;
      let len = typed_array.length();
      let bpe = (typed_array.byte_length()).checked_div(len).unwrap_or(1);
      let buf = view_bytes(
        scope,
        typed_array.into(),
        typed_array.byte_offset(),
        typed_array.byte_length(),
      );
      (buf, bpe)
    } else if let Ok(ab) = v8::Local::<v8::ArrayBuffer>::try_from(data_arg) {
      reject_resizable(Some(&ab.get_backing_store()))?;
      (buffer_bytes(ab, 0, ab.byte_length()), 1)
    } else if let Ok(sab) =
      v8::Local::<v8::SharedArrayBuffer>::try_from(data_arg)
    {
      let backing_store = sab.get_backing_store();
      reject_resizable(Some(&backing_store))?;
      // An empty buffer has no data pointer.
      let buf = match backing_store.data() {
        // SAFETY: the pointer is non-null and the backing store, kept alive
        // by `sab`, holds `byte_length` bytes.
        Some(ptr) => unsafe {
          std::slice::from_raw_parts(
            ptr.as_ptr() as *const u8,
            backing_store.byte_length(),
          )
        },
        None => &[],
      };
      (buf, 1)
    } else if let Ok(view) =
      v8::Local::<v8::ArrayBufferView>::try_from(data_arg)
    {
      reject_resizable(view.get_backing_store().as_deref())?;
      let buf = view_bytes(scope, view, view.byte_offset(), view.byte_length());
      (buf, 1)
    } else {
      return Err(JsErrorBox::type_error(
        "data must be an ArrayBuffer or ArrayBufferView",
      ));
    };

    let out_of_range = || {
      JsErrorBox::new(
        "DOMExceptionOperationError",
        "Failed to execute 'writeBuffer' on 'GPUQueue': dataOffset and size are outside the bounds of data",
      )
    };
    let to_bytes = |elements: u64| {
      usize::try_from(elements)
        .ok()
        .and_then(|elements| elements.checked_mul(bytes_per_element))
    };
    let data_offset_bytes = to_bytes(data_offset).ok_or_else(out_of_range)?;
    let data = match size {
      Some(size) => to_bytes(size)
        .and_then(|size_bytes| data_offset_bytes.checked_add(size_bytes))
        .and_then(|end| buf.get(data_offset_bytes..end)),
      None => buf.get(data_offset_bytes..),
    }
    .ok_or_else(out_of_range)?;

    // Checked here rather than left to wgpu, which would report it as an
    // uncaptured error instead of throwing.
    if data.len() % 4 != 0 {
      return Err(JsErrorBox::new(
        "DOMExceptionOperationError",
        "Failed to execute 'writeBuffer' on 'GPUQueue': the write size is not a multiple of 4 bytes",
      ));
    }

    let err = self
      .instance
      .queue_write_buffer(self.id, buffer.id, buffer_offset, data)
      .err();

    self.error_handler.push_error(err);

    Ok(())
  }

  #[required(4)]
  #[undefined]
  fn write_texture(
    &self,
    #[webidl] destination: GPUTexelCopyTextureInfo,
    #[anybuffer] buf: &[u8],
    #[webidl] data_layout: GPUTexelCopyBufferLayout,
    #[webidl] size: GPUExtent3D,
  ) {
    let destination = wgpu_types::TexelCopyTextureInfo {
      texture: destination.texture.id,
      mip_level: destination.mip_level,
      origin: destination.origin.into(),
      aspect: destination.aspect.into(),
    };

    let data_layout = wgpu_types::TexelCopyBufferLayout {
      offset: data_layout.offset,
      bytes_per_row: data_layout.bytes_per_row,
      rows_per_image: data_layout.rows_per_image,
    };

    let err = self
      .instance
      .queue_write_texture(
        self.id,
        &destination,
        buf,
        &data_layout,
        &size.into(),
      )
      .err();

    self.error_handler.push_error(err);
  }
}

/// Rejects data backed by a resizable ArrayBuffer or growable
/// SharedArrayBuffer, which WebIDL's `AllowSharedBufferSource` does not allow.
fn reject_resizable(
  backing_store: Option<&v8::BackingStore>,
) -> Result<(), JsErrorBox> {
  if backing_store.is_some_and(|bs| bs.is_resizable_by_user_javascript()) {
    return Err(JsErrorBox::type_error(
      "data must not be backed by a resizable ArrayBuffer or growable SharedArrayBuffer",
    ));
  }
  Ok(())
}

/// The bytes of an ArrayBufferView's window into its buffer.
fn view_bytes<'a>(
  scope: &mut v8::PinScope<'a, '_>,
  view: v8::Local<'a, v8::ArrayBufferView>,
  byte_offset: usize,
  byte_len: usize,
) -> &'a [u8] {
  let Some(ab) = view.buffer(scope) else {
    return &[];
  };
  buffer_bytes(ab, byte_offset, byte_len)
}

/// `byte_len` bytes of `ab` starting at `byte_offset`, which V8 guarantees
/// are within the backing store.
fn buffer_bytes<'a>(
  ab: v8::Local<'a, v8::ArrayBuffer>,
  byte_offset: usize,
  byte_len: usize,
) -> &'a [u8] {
  // An empty or detached buffer (which counts as empty) has no data pointer.
  let Some(ptr) = ab.data() else {
    return &[];
  };
  // SAFETY: the pointer is non-null, and the window is within the backing
  // store.
  unsafe {
    std::slice::from_raw_parts(
      (ptr.as_ptr() as *const u8).add(byte_offset),
      byte_len,
    )
  }
}

#[derive(WebIDL)]
#[webidl(dictionary)]
pub(crate) struct GPUTexelCopyTextureInfo {
  pub texture: Ref<GPUTexture>,
  #[webidl(default = 0)]
  #[options(enforce_range = true)]
  pub mip_level: u32,
  #[webidl(default = Default::default())]
  pub origin: GPUOrigin3D,
  #[webidl(default = GPUTextureAspect::All)]
  pub aspect: GPUTextureAspect,
}

#[derive(WebIDL)]
#[webidl(dictionary)]
struct GPUTexelCopyBufferLayout {
  #[webidl(default = 0)]
  #[options(enforce_range = true)]
  offset: u64,
  #[options(enforce_range = true)]
  bytes_per_row: Option<u32>,
  #[options(enforce_range = true)]
  rows_per_image: Option<u32>,
}
