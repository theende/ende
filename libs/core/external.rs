// Copyright 2018-2026 the Deno authors. MIT license.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;

/// Define an external type.
#[macro_export]
macro_rules! external {
  ($type:ty, $name:literal) => {
    impl $crate::Externalizable for $type {
      fn external_marker() -> ::core::primitive::usize {
        // Use the address of a static mut as a way to get around lack of usize-sized TypeId. Because it is mutable, the
        // compiler cannot collapse multiple definitions into one.
        static mut DEFINITION: $crate::ExternalDefinition =
          $crate::ExternalDefinition::new($name);
        // SAFETY: Wash the pointer through black_box so the compiler cannot see what we're going to do with it and needs
        // to assume it will be used for valid purposes. We are taking the address of a static item, but we avoid taking an
        // intermediate mutable reference to make this safe.
        let ptr = ::std::hint::black_box(::std::ptr::addr_of_mut!(DEFINITION));
        ptr as ::core::primitive::usize
      }

      fn external_name() -> &'static ::core::primitive::str {
        $name
      }
    }
  };
}

pub trait Externalizable {
  fn external_marker() -> usize;
  fn external_name() -> &'static str;
}

#[doc(hidden)]
pub struct ExternalDefinition {
  #[allow(unused, reason = "used for documentation and debugging")]
  pub name: &'static str,
}

impl ExternalDefinition {
  #[doc(hidden)]
  pub const fn new(name: &'static str) -> Self {
    Self { name }
  }
}

/// Why a handle didn't resolve to a live external of the expected type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ExternalError {
  /// Not a handle this thread handed out: null, forged, or out of range.
  #[error("invalid external handle")]
  Invalid,
  /// The external was taken. Its slot may have been reused since.
  #[error("external handle is no longer valid")]
  Stale,
  /// The handle is live but holds a different external type.
  #[error("external handle has the wrong type")]
  WrongType,
}

// A handle is `(index + 1) << GENERATION_BITS | generation`. It is never zero
// and stays below 2^48, so V8 can carry it wherever it carries a pointer.
// That needs a 64-bit usize; ende_core is only built for 64-bit targets (the
// wasm32 CI checks don't include it).
const _: () = assert!(usize::BITS == 64);
const GENERATION_BITS: u32 = 24;
const GENERATION_MASK: usize = (1 << GENERATION_BITS) - 1;
/// The index takes the other 24 bits.
const MAX_SLOTS: usize = (1 << 24) - 1;

struct Slot {
  generation: u32,
  /// `E::external_marker()` while the slot is live, 0 while it is free.
  marker: usize,
  ptr: *mut (),
}

struct Slots {
  slots: Vec<Slot>,
  free: Vec<u32>,
  /// Generation for slots this thread creates (u32::MAX until the first one).
  /// Each thread starts at a different value, so a handle carried to another
  /// thread usually misses there. That is not guaranteed: the generations can
  /// line up, and then it resolves to a live value of the same type on this
  /// thread (memory-safe, but the wrong value). No current user moves handles
  /// across threads.
  first_generation: u32,
}

/// Spreads first generations across threads (odd step, so they cycle through
/// all 2^24 values before repeating).
static NEXT_THREAD_GENERATION: AtomicU32 = AtomicU32::new(0);
const THREAD_GENERATION_STEP: u32 = 0x9E_3779;

thread_local! {
  // Boxes still in the table when the thread exits are leaked, as they were
  // before the table existed: dropping them after their isolate is gone is
  // riskier than the leak.
  static SLOTS: RefCell<Slots> = const {
    RefCell::new(Slots {
      slots: Vec::new(),
      free: Vec::new(),
      first_generation: u32::MAX,
    })
  };
}

impl Slots {
  fn insert(&mut self, marker: usize, ptr: *mut ()) -> usize {
    let index = if let Some(index) = self.free.pop() {
      let slot = &mut self.slots[index as usize];
      slot.marker = marker;
      slot.ptr = ptr;
      index as usize
    } else {
      let index = self.slots.len();
      assert!(index < MAX_SLOTS, "too many live externals on this thread");
      if self.first_generation == u32::MAX {
        self.first_generation = NEXT_THREAD_GENERATION
          .fetch_add(THREAD_GENERATION_STEP, Ordering::Relaxed)
          & GENERATION_MASK as u32;
      }
      self.slots.push(Slot {
        generation: self.first_generation,
        marker,
        ptr,
      });
      index
    };
    ((index + 1) << GENERATION_BITS) | self.slots[index].generation as usize
  }

  /// Returns the slot index for a live handle of the given type.
  fn find(&self, handle: usize, marker: usize) -> Result<usize, ExternalError> {
    let index = (handle >> GENERATION_BITS).wrapping_sub(1);
    let Some(slot) = self.slots.get(index) else {
      return Err(ExternalError::Invalid);
    };
    if slot.generation as usize != handle & GENERATION_MASK || slot.marker == 0
    {
      return Err(ExternalError::Stale);
    }
    if slot.marker != marker {
      return Err(ExternalError::WrongType);
    }
    Ok(index)
  }

  fn remove(&mut self, index: usize) -> *mut () {
    let slot = &mut self.slots[index];
    slot.marker = 0;
    slot.generation = (slot.generation + 1) & GENERATION_MASK as u32;
    // Once the generation wraps back to where the slot started, reusing the
    // slot could hand out a handle equal to an old, stale one. Retire it
    // instead: it stays free (every handle to it is stale) and is never reused.
    if slot.generation != self.first_generation {
      self.free.push(index as u32);
    }
    std::mem::replace(&mut slot.ptr, std::ptr::null_mut())
  }
}

/// A strongly-typed handle to an external value. As this is a shared handle, it only provides immutable references to
/// the underlying data. To allow for interior mutation, use an interior-mutable container such as [`RefCell`].
///
/// The value JS sees is an opaque handle into a per-thread table, not an address. Every deref and take looks the
/// handle up first, so a taken, reused, forged, wrong-type or other-thread handle is an error and never touches memory.
#[repr(transparent)]
pub struct ExternalPointer<E: Externalizable> {
  handle: usize,
  /// The raw pointer keeps the handle `!Send` and `!Sync`, as it was when it
  /// held an address: handles only resolve on the thread that made them.
  _type: PhantomData<(E, *const ())>,
}

impl<E: Externalizable> ExternalPointer<E> {
  pub fn new(external: E) -> Self {
    let ptr = Box::into_raw(Box::new(external)) as *mut ();
    let handle =
      SLOTS.with_borrow_mut(|slots| slots.insert(E::external_marker(), ptr));
    ExternalPointer {
      handle,
      _type: PhantomData,
    }
  }

  pub fn into_raw(self) -> *const std::ffi::c_void {
    std::ptr::without_provenance(self.handle)
  }

  /// Create an [`ExternalPointer`] from a raw value. This does not validate it; `try_deref` and `try_take` do.
  pub fn from_raw(ptr: *const std::ffi::c_void) -> Self {
    ExternalPointer {
      handle: ptr.addr(),
      _type: PhantomData,
    }
  }

  fn find(&self) -> Result<*mut E, ExternalError> {
    let marker = E::external_marker();
    SLOTS
      .try_with(|slots| {
        let slots = slots.borrow();
        let index = slots.find(self.handle, marker)?;
        Ok(slots.slots[index].ptr as *mut E)
      })
      .unwrap_or(Err(ExternalError::Invalid))
  }

  /// Retrieves the underlying object if this handle is live and of type `E`.
  ///
  /// # Safety
  ///
  /// The reference is only valid until the external is taken. You must not take it (through this or another copy of
  /// the handle) while the reference is alive.
  pub unsafe fn try_deref(&self) -> Result<&E, ExternalError> {
    let ptr = self.find()?;
    // SAFETY: the slot is live, so `ptr` came from `Box::into_raw` for an `E`
    // and has not been freed. The caller keeps it from being taken while the
    // reference lives.
    Ok(unsafe { &*ptr })
  }

  /// Takes the object out if this handle is live and of type `E`. Afterwards every copy of the handle is stale.
  ///
  /// # Safety
  ///
  /// You must ensure that no references from `try_deref` or `unsafely_deref` are alive.
  pub unsafe fn try_take(self) -> Result<E, ExternalError> {
    let marker = E::external_marker();
    let ptr = SLOTS
      .try_with(|slots| {
        let mut slots = slots.borrow_mut();
        let index = slots.find(self.handle, marker)?;
        Ok(slots.remove(index) as *mut E)
      })
      .unwrap_or(Err(ExternalError::Invalid))?;
    // SAFETY: the slot was live, so `ptr` came from `Box::into_raw` for an
    // `E`. Removing the slot means nothing else can reach it.
    Ok(*unsafe { Box::from_raw(ptr) })
  }

  /// Retrieves the underlying object, panicking if the handle is not live or not of type `E`.
  ///
  /// # Safety
  ///
  /// As for [`Self::try_deref`].
  pub unsafe fn unsafely_deref(&self) -> &E {
    // SAFETY: the caller upholds the contract of `try_deref`.
    match unsafe { self.try_deref() } {
      Ok(external) => external,
      Err(_) => invalid_external::<E>(),
    }
  }

  /// Takes the object, panicking if the handle is not live or not of type `E`.
  ///
  /// # Safety
  ///
  /// As for [`Self::try_take`].
  pub unsafe fn unsafely_take(self) -> E {
    // SAFETY: the caller upholds the contract of `try_take`.
    match unsafe { self.try_take() } {
      Ok(external) => external,
      Err(_) => invalid_external::<E>(),
    }
  }
}

#[cold]
fn invalid_external<E: Externalizable>() -> ! {
  panic!(
    "Detected an invalid v8::External (expected {})",
    E::external_name()
  );
}

#[cfg(test)]
mod tests {
  use super::*;

  struct External1(u32);
  external!(External1, "external 1");

  struct External2(());
  external!(External2, "external 2");

  // Use the same name as External 1
  struct External1b(());
  external!(External1b, "external 1");

  /// Counts drops, to show a take moves the value out exactly once.
  struct Counted(std::rc::Rc<std::cell::Cell<u32>>);
  external!(Counted, "counted");

  impl Drop for Counted {
    fn drop(&mut self) {
      self.0.set(self.0.get() + 1);
    }
  }

  #[test]
  pub fn test_external() {
    let external = ExternalPointer::new(External1(1));
    assert_eq!(unsafe { external.unsafely_deref() }.0, 1);
    let ptr = external.into_raw();

    let external = ExternalPointer::<External1>::from_raw(ptr);
    assert_eq!(unsafe { external.unsafely_deref() }.0, 1);
    assert_eq!(unsafe { external.unsafely_take() }.0, 1);
  }

  // If this test ever fails then our "pseudo type ID" system is not working as expected. Each of these are considered
  // different "types" of externals and must have different markers.
  #[test]
  pub fn test_external_markers() {
    let m1 = External1::external_marker();
    let m2 = External2::external_marker();
    let m1b = External1b::external_marker();

    assert_ne!(m1, m2);
    assert_ne!(m1, m1b);
  }

  #[test]
  pub fn test_handles_are_not_addresses() {
    let external = ExternalPointer::new(External1(1));
    let handle = external.handle;
    assert_ne!(handle, 0);
    assert!(handle < 1 << 48);
    let addr = (unsafe { external.unsafely_deref() }) as *const External1;
    assert_ne!(handle, addr.addr());
    unsafe { external.unsafely_take() };
  }

  // Each of these are considered different "types" of externals, and we must not be able to deref across them, even
  // when they share a name.
  #[test]
  pub fn test_external_incompatible_same_name() {
    let external = ExternalPointer::new(External1(1));
    let ptr = external.into_raw();
    let wrong = ExternalPointer::<External1b>::from_raw(ptr);
    assert_eq!(
      unsafe { wrong.try_deref() }.err(),
      Some(ExternalError::WrongType)
    );
    assert_eq!(
      unsafe { ExternalPointer::<External1b>::from_raw(ptr).try_take() }.err(),
      Some(ExternalError::WrongType)
    );
    // The wrong-type attempts left the value in place.
    let external = ExternalPointer::<External1>::from_raw(ptr);
    assert_eq!(unsafe { external.unsafely_take() }.0, 1);
  }

  #[test]
  pub fn test_external_incompatible_deref() {
    let external = ExternalPointer::new(External1(1));
    let ptr = external.into_raw();
    let wrong = ExternalPointer::<External2>::from_raw(ptr);
    assert_eq!(
      unsafe { wrong.try_deref() }.err(),
      Some(ExternalError::WrongType)
    );
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_take() };
  }

  /// Takes the external on drop, so a test that panics on purpose doesn't
  /// leak it (Miri checks for leaks).
  struct TakeOnDrop<E: Externalizable>(*const std::ffi::c_void, PhantomData<E>);

  impl<E: Externalizable> Drop for TakeOnDrop<E> {
    fn drop(&mut self) {
      _ = unsafe { ExternalPointer::<E>::from_raw(self.0).try_take() };
    }
  }

  #[test]
  #[should_panic(
    expected = "Detected an invalid v8::External (expected external 2)"
  )]
  pub fn test_external_incompatible_take_panics() {
    let external = ExternalPointer::new(External1(1));
    let ptr = external.into_raw();
    let _guard = TakeOnDrop::<External1>(ptr, PhantomData);
    unsafe { ExternalPointer::<External2>::from_raw(ptr).unsafely_take() };
  }

  #[test]
  pub fn test_take_twice() {
    let drops = std::rc::Rc::new(std::cell::Cell::new(0));
    let ptr = ExternalPointer::new(Counted(drops.clone())).into_raw();
    let first = unsafe { ExternalPointer::<Counted>::from_raw(ptr).try_take() };
    drop(first.ok().unwrap());
    assert_eq!(drops.get(), 1);
    let second =
      unsafe { ExternalPointer::<Counted>::from_raw(ptr).try_take() };
    assert!(matches!(second, Err(ExternalError::Stale)));
    assert_eq!(drops.get(), 1);
  }

  #[test]
  #[should_panic(
    expected = "Detected an invalid v8::External (expected external 1)"
  )]
  pub fn test_unsafely_take_twice_panics() {
    let ptr = ExternalPointer::new(External1(1)).into_raw();
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_take() };
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_take() };
  }

  #[test]
  pub fn test_deref_after_take() {
    let ptr = ExternalPointer::new(External1(1)).into_raw();
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_take() };
    let external = ExternalPointer::<External1>::from_raw(ptr);
    assert_eq!(
      unsafe { external.try_deref() }.err(),
      Some(ExternalError::Stale)
    );
  }

  #[test]
  #[should_panic(
    expected = "Detected an invalid v8::External (expected external 1)"
  )]
  pub fn test_unsafely_deref_after_take_panics() {
    let ptr = ExternalPointer::new(External1(1)).into_raw();
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_take() };
    unsafe { ExternalPointer::<External1>::from_raw(ptr).unsafely_deref() };
  }

  #[test]
  pub fn test_reused_slot_rejects_stale_handle() {
    let a = ExternalPointer::new(External1(1)).into_raw();
    unsafe { ExternalPointer::<External1>::from_raw(a).unsafely_take() };
    let b = ExternalPointer::new(External1(2)).into_raw();
    // Same slot (the free list is LIFO), new generation.
    assert_eq!(a.addr() >> GENERATION_BITS, b.addr() >> GENERATION_BITS);
    assert_ne!(a, b);
    let stale = ExternalPointer::<External1>::from_raw(a);
    assert_eq!(
      unsafe { stale.try_deref() }.err(),
      Some(ExternalError::Stale)
    );
    assert_eq!(
      unsafe { ExternalPointer::<External1>::from_raw(a).try_take() }.err(),
      Some(ExternalError::Stale)
    );
    // The stale attempts left B alone.
    let b = ExternalPointer::<External1>::from_raw(b);
    assert_eq!(unsafe { b.try_deref() }.map(|e| e.0), Ok(2));
    assert_eq!(unsafe { b.try_take() }.map(|e| e.0), Ok(2));
  }

  #[test]
  pub fn test_forged_handles() {
    // A live external, so slot 0 exists on this thread.
    let live = ExternalPointer::new(External1(1)).into_raw();
    let next_index = (live.addr() >> GENERATION_BITS) + 1;
    for forged in [
      0,
      1,
      GENERATION_MASK,
      live.addr() ^ 1,
      live.addr() + (1 << GENERATION_BITS),
      next_index << GENERATION_BITS,
      0x0123_4567_89ab_cdef,
      1 << 48,
      usize::MAX,
    ] {
      let ptr = std::ptr::without_provenance(forged);
      let external = ExternalPointer::<External1>::from_raw(ptr);
      assert!(
        unsafe { external.try_deref() }.is_err(),
        "forged handle {forged:#x} was accepted"
      );
      let external = ExternalPointer::<External1>::from_raw(ptr);
      assert!(
        unsafe { external.try_take() }.is_err(),
        "forged handle {forged:#x} was accepted"
      );
    }
    let live = ExternalPointer::<External1>::from_raw(live);
    assert_eq!(unsafe { live.try_take() }.map(|e| e.0), Ok(1));
  }

  #[test]
  pub fn test_retired_slot_is_not_reused() {
    let a = ExternalPointer::new(External1(1)).into_raw();
    let index = (a.addr() >> GENERATION_BITS) - 1;
    unsafe { ExternalPointer::<External1>::from_raw(a).unsafely_take() };
    // Fast-forward the slot to its last generation before it wraps back to
    // A's generation.
    SLOTS.with_borrow_mut(|slots| {
      slots.slots[index].generation =
        slots.first_generation.wrapping_sub(1) & GENERATION_MASK as u32;
    });
    let b = ExternalPointer::new(External1(2)).into_raw();
    assert_eq!((b.addr() >> GENERATION_BITS) - 1, index);
    unsafe { ExternalPointer::<External1>::from_raw(b).unsafely_take() };
    // The slot is now back at A's generation, so it must not be reused.
    let c = ExternalPointer::new(External1(3)).into_raw();
    assert_ne!((c.addr() >> GENERATION_BITS) - 1, index);
    for stale in [a, b] {
      let stale = ExternalPointer::<External1>::from_raw(stale);
      assert_eq!(
        unsafe { stale.try_deref() }.err(),
        Some(ExternalError::Stale)
      );
    }
    let c = ExternalPointer::<External1>::from_raw(c);
    assert_eq!(unsafe { c.try_take() }.map(|e| e.0), Ok(3));
  }

  #[test]
  pub fn test_handle_from_another_thread() {
    let (handle_tx, handle_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    // The foreign thread keeps its external alive until the check is done,
    // then takes it, so nothing leaks.
    let foreign_thread = std::thread::spawn(move || {
      let foreign = ExternalPointer::new(External1(1)).into_raw();
      handle_tx.send(foreign.addr()).unwrap();
      done_rx.recv().unwrap();
      let foreign = ExternalPointer::<External1>::from_raw(foreign);
      assert_eq!(unsafe { foreign.try_take() }.map(|e| e.0), Ok(1));
    });
    let foreign = handle_rx.recv().unwrap();
    // On a fresh thread, a live external of the same type lands in the same
    // slot as the foreign handle. The foreign handle must not reach it.
    std::thread::spawn(move || {
      let local = ExternalPointer::new(External1(2)).into_raw();
      assert_eq!(foreign >> GENERATION_BITS, local.addr() >> GENERATION_BITS);
      let foreign = ExternalPointer::<External1>::from_raw(
        std::ptr::without_provenance(foreign),
      );
      assert_eq!(
        unsafe { foreign.try_deref() }.err(),
        Some(ExternalError::Stale)
      );
      assert_eq!(
        unsafe { foreign.try_take() }.err(),
        Some(ExternalError::Stale)
      );
      let local = ExternalPointer::<External1>::from_raw(local);
      assert_eq!(unsafe { local.try_take() }.map(|e| e.0), Ok(2));
    })
    .join()
    .unwrap();
    done_tx.send(()).unwrap();
    foreign_thread.join().unwrap();
  }
}
