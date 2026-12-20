//! COM references kept in statics and thread-locals, as bare addresses.
//!
//! Statics and thread-locals of the mod are destroyed under the loader lock
//! (when explorer.exe or one of its threads exits), and a `Release` into XAML
//! from there can deadlock or crash the shell. A kept reference is plain data:
//! nothing is released unless `release` is called, on a thread that is allowed
//! to call into XAML.
//!
//! An interface type is a wrapper around a pointer: a reference to it points
//! at the place that *holds* the pointer, never at the object. `get` and
//! `borrowed` build their references on the pointer's own location, so that
//! nothing is released by going out of scope either.
//!
//! An interface pointer is good for the vtable of its own interface and no
//! other's: calling a method of another interface on it runs whatever lies past
//! that vtable. So a reference remembers which interface it was kept as, and
//! gives itself out only as that one: `get` of any other type is `None`. What
//! is kept as one interface and needed as another is asked for it
//! (`Interface::cast`).

use std::ffi::c_void;

use windows_core::{GUID, Interface};

#[derive(Clone, Copy, Debug, Default)]
pub struct KeptRef {
    address: usize,
    /// The interface the reference is for.
    iid: GUID,
}

impl KeptRef {
    /// Takes ownership of `value` and keeps the reference it holds.
    pub fn keep<T: Interface>(value: T) -> KeptRef {
        let reference = KeptRef { address: value.as_raw() as usize, iid: T::IID };
        std::mem::forget(value);
        reference
    }

    /// The kept object, borrowed for as long as this `KeptRef` stays where it
    /// is: as the interface it was kept as, and as nothing else.
    pub fn get<T: Interface>(&self) -> Option<&T> {
        if self.address == 0 || self.iid != T::IID {
            None
        } else {
            // The interface wrapper has the layout of the pointer it holds.
            Some(unsafe { &*(&self.address as *const usize as *const T) })
        }
    }

    /// The interface pointer itself, for what needs it raw.
    pub fn address(&self) -> usize {
        self.address
    }

    /// Gives the kept reference back.
    ///
    /// # Safety
    ///
    /// Must run on a thread where the object may be released, and as the
    /// interface it was kept as.
    pub unsafe fn release<T: Interface>(self) {
        if self.address != 0 {
            debug_assert!(self.iid == T::IID, "released as another interface than it was kept as");
            drop(T::from_raw(self.address as *mut c_void));
        }
    }
}

/// Two references are the same when they hold the same interface pointer.
impl PartialEq for KeptRef {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address
    }
}

impl Eq for KeptRef {}

/// Borrows the interface pointer held in `slot`, without taking ownership.
pub fn borrowed<T: Interface>(slot: &*mut c_void) -> Option<&T> {
    if slot.is_null() {
        None
    } else {
        Some(unsafe { &*(slot as *const *mut c_void as *const T) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_core::IInspectable;

    /// A reference gives itself out as the interface it was kept as, and as no other.
    #[test]
    fn a_kept_reference_is_only_what_it_was_kept_as() {
        // Nothing real: an interface pointer that is never called, only compared.
        let object: IInspectable = unsafe { IInspectable::from_raw(std::ptr::NonNull::<c_void>::dangling().as_ptr()) };
        let kept = KeptRef::keep(object);
        assert!(kept.get::<IInspectable>().is_some());
        assert!(kept.get::<windows_core::IUnknown>().is_none(), "not asked for as another interface");
        assert!(KeptRef::default().get::<IInspectable>().is_none());
        assert_eq!(kept.address(), kept.get::<IInspectable>().unwrap().as_raw() as usize);
    }
}
