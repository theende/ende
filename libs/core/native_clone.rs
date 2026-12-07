// Copyright 2018-2026 the Deno authors. MIT license.

//! Host objects that are cloned natively.
//!
//! An extension can register a [`NativeCloneHandler`] for a native object it
//! owns (a cppgc object, say). The structured clone serializer then writes
//! the object's bytes itself, with a tag script can't produce, and the
//! deserializer rebuilds the object from those bytes. Nothing that reads the
//! object's state is reachable from script: there is no brand function to
//! call and no clone data object to build.
//!
//! Such objects are only cloned in memory, between runtimes of one process.
//! They are refused when serializing for storage and the tag is refused when
//! deserializing from storage, which is what `Ende[Ende.internal].core`
//! gives to user code.

use crate::OpState;
use crate::v8;

/// Wire tag that follows a host object's marker for a natively cloned
/// object. Transfer list indices count up from 0, so this can't collide
/// with one, and `u32::MAX` is the brand function path.
pub(crate) const NATIVE_CLONE_TAG: u32 = u32::MAX - 1;

/// How one kind of native object is written and read back.
#[derive(Clone, Copy)]
pub struct NativeCloneHandler {
  /// Identifies the handler in the serialized bytes. Unique per handler.
  pub id: u32,
  /// Whether the object is one this handler writes. It runs while the
  /// runtime's `OpState` is borrowed, so it must not touch `OpState`, and it
  /// must not run script.
  pub is_instance: for<'s, 'i> fn(
    &mut v8::PinScope<'s, 'i>,
    v8::Local<'s, v8::Object>,
  ) -> bool,
  /// The bytes to clone the object from, or `None` if it can't be cloned.
  pub write: for<'s, 'i> fn(
    &mut v8::PinScope<'s, 'i>,
    v8::Local<'s, v8::Object>,
  ) -> Option<Vec<u8>>,
  /// Rebuilds an object from bytes `write` produced. The bytes are checked
  /// as if they came from anywhere. `None` means they are not valid, and
  /// nothing is thrown by the handler.
  ///
  /// It runs inside the deserializer, where script must not run: it must not
  /// call into script, and must not do what can, such as `Object::set` or
  /// `set_index` (an inherited setter would run) or a property `get`. Use
  /// `create_data_property`, `define_own_property` and
  /// `Array::new_with_elements` to build objects.
  pub read: for<'s, 'i> fn(
    &mut v8::PinScope<'s, 'i>,
    &[u8],
  ) -> Option<v8::Local<'s, v8::Object>>,
}

#[derive(Default)]
struct NativeCloneHandlers(Vec<NativeCloneHandler>);

/// Registers `handler` in `state`. Meant for an extension's `state` hook.
pub fn register_native_clone_handler(
  state: &mut OpState,
  handler: NativeCloneHandler,
) {
  if !state.has::<NativeCloneHandlers>() {
    state.put(NativeCloneHandlers::default());
  }
  debug_assert!(
    !state
      .borrow::<NativeCloneHandlers>()
      .0
      .iter()
      .any(|h| h.id == handler.id),
    "native clone handler id {} is registered twice",
    handler.id
  );
  state.borrow_mut::<NativeCloneHandlers>().0.push(handler);
}

/// The handler for the native object `object` is, if it is one. Called for
/// every API object being serialized, so it neither allocates nor clones.
pub(crate) fn find_native_clone_handler<'s>(
  state: &OpState,
  scope: &mut v8::PinScope<'s, '_>,
  object: v8::Local<'s, v8::Object>,
) -> Option<NativeCloneHandler> {
  state
    .try_borrow::<NativeCloneHandlers>()?
    .0
    .iter()
    .find(|handler| (handler.is_instance)(scope, object))
    .copied()
}

/// The handler registered under `id`.
pub(crate) fn native_clone_handler_by_id(
  state: &OpState,
  id: u32,
) -> Option<NativeCloneHandler> {
  state
    .try_borrow::<NativeCloneHandlers>()?
    .0
    .iter()
    .find(|handler| handler.id == id)
    .copied()
}
