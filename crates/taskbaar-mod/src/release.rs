//! Releases what the mod holds back to XAML, once the tree walk that
//! reported it is over.
//!
//! Two kinds of references go through here:
//!
//! - the runtime objects the XAML diagnostics create for every element they
//!   report (`GetIInspectableFromHandle`): those hold the element until
//!   unregistered, so without this every button the taskbar recycles would be
//!   pinned forever;
//! - references the mod kept itself (see `kept`), given back when the element
//!   they point at is reported removed.
//!
//! A report arrives from inside a tree walk that is still visiting the
//! subtree (same approach as the Taskbar Styler mod), so each thread queues
//! what it has to let go, and a window-less timer on that same thread drains
//! the queue once its message loop is idle: never inside the walk.
//!
//! Elements the mod keeps are never unregistered (see `taskbar`): no removal
//! is reported for a handle whose runtime object was released.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows_core::Interface;

use crate::kept::{borrowed, KeptRef};
use crate::xamlom::{InstanceHandle, IXamlDiagnosticsTestHooks};

/// Long enough to sit out a tree being built.
const DELAY_MS: u32 = 400;

thread_local! {
    /// Diagnostics handles reported by this thread, waiting for the tree walk to end.
    static PENDING: RefCell<Vec<(InstanceHandle, Hooks)>> = const { RefCell::new(Vec::new()) };
    /// References the mod kept, to give back on this thread.
    static KEPT: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
    /// The timer armed on this thread, or 0.
    static TIMER: Cell<usize> = const { Cell::new(0) };
}

static FAILURES: AtomicU32 = AtomicU32::new(0);

/// The hooks of one diagnostics connection, holding a reference of their own.
///
/// Explorer has several connections, and a handle is only known to the one
/// that reported it. As a plain address, not an interface: a thread-local must
/// not own COM references, which could be released as the thread goes away.
///
/// Deliberately not `Copy`: it owns that one reference, and giving it back
/// takes the whole `Hooks`.
pub struct Hooks(*mut c_void);

impl Hooks {
    /// Takes a reference of its own to the hooks, if there are any.
    pub fn keep(kept: KeptRef) -> Option<Hooks> {
        // Kept as the hooks; as anything else, there is nothing to take.
        kept.get::<IXamlDiagnosticsTestHooks>()?;
        let raw = kept.address() as *mut c_void;
        if raw.is_null() {
            return None;
        }
        // The reference added here is the one this will own.
        unsafe {
            let vtable = *(raw as *const *const usize);
            let add_ref: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtable.add(1));
            add_ref(raw);
        }
        Some(Hooks(raw))
    }

    /// Gives its own reference back, without touching any handle.
    fn let_go(self) {
        drop(unsafe { IXamlDiagnosticsTestHooks::from_raw(self.0) });
    }

    /// Gives the reference of a reported handle back to the diagnostics, then its own.
    fn unregister(self, handle: InstanceHandle) {
        let Some(hooks) = borrowed::<IXamlDiagnosticsTestHooks>(&self.0) else {
            return;
        };
        let hr = unsafe { hooks.UnregisterInstance(handle) };
        if hr.is_err() {
            // Expected now and then (a handle reported twice); a steady stream would mean a leak.
            let failures = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
            if failures == 1 || failures.is_multiple_of(1000) {
                crate::log_warn!("release: UnregisterInstance failed {failures} time(s) so far, last with {hr:?}");
            }
        }
        drop(unsafe { IXamlDiagnosticsTestHooks::from_raw(self.0) });
    }
}

/// Queues a reported handle for release. Called on the XAML UI thread that
/// reported it. Without hooks there is nothing to give back: the element stays
/// registered.
pub fn queue(handle: InstanceHandle, hooks: Option<Hooks>) {
    let Some(hooks) = hooks else {
        return;
    };
    if handle == 0 {
        // Nothing to release it for, but the reference is owned all the same.
        hooks.let_go();
    } else if PENDING.with_borrow(|pending| pending.iter().any(|(queued, _)| *queued == handle)) {
        // Already waiting on this thread: the diagnostics keep one reference
        // per element however many times it was reported (as a parent, once
        // per child), and closing it twice would pull it from under the others.
        hooks.let_go();
    } else {
        PENDING.with_borrow_mut(|pending| pending.push((handle, hooks)));
        arm();
    }
}

/// Runs `release` on this thread once its message loop is idle.
pub fn later(release: impl FnOnce() + 'static) {
    KEPT.with_borrow_mut(|kept| kept.push(Box::new(release)));
    arm();
}

fn arm() {
    if TIMER.with(Cell::get) != 0 {
        return;
    }
    let id = unsafe { SetTimer(None, 0, DELAY_MS, Some(timer_proc)) };
    if id != 0 {
        TIMER.with(|timer| timer.set(id));
    } else {
        // Without a timer everything stays held: a leak, not a crash.
        crate::log_warn!("release: SetTimer failed on thread {}", unsafe {
            windows::Win32::System::Threading::GetCurrentThreadId()
        });
    }
}

unsafe extern "system" fn timer_proc(_hwnd: HWND, _msg: u32, id: usize, _time: u32) {
    let _ = std::panic::catch_unwind(|| {
        unsafe {
            let _ = KillTimer(None, id);
        }
        TIMER.with(|timer| timer.set(0));
        let pending = PENDING.take();
        let kept = KEPT.take();
        for (handle, hooks) in pending {
            hooks.unregister(handle);
        }
        for release in kept {
            release();
        }
    });
}
