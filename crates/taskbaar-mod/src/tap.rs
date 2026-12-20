//! The object XAML creates inside the process to hand us the diagnostics site.
//!
//! `InitializeXamlDiagnosticsEx` loads this DLL by path and asks
//! `DllGetClassObject` for `CLSID_TASKBAAR_TAP`, then asks the factory for an
//! `IObjectWithSite` and calls `SetSite` on it with the `IXamlDiagnostics` of
//! the connection. Same shape as UWPSpy and the Taskbar Styler mod.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{implement, interface, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

pub use windows_core::BOOL;

pub const CLSID_TASKBAAR_TAP: GUID = GUID::from_u128(0x7d3b_6a10_5e4c_4f2a_9b1d_0c8e_2a6f_4b39);

/// `IObjectWithSite` as the windows crate of this version doesn't ship it.
/// The IID is `IID_IObjectWithSite` from ocidl.h.
#[interface("FC4801A3-2BA9-11CF-A229-00AA003D7352")]
pub unsafe trait IObjectWithSite: IUnknown {
    unsafe fn SetSite(&self, site: *mut c_void) -> HRESULT;
    unsafe fn GetSite(&self, riid: *const GUID, site: *mut *mut c_void) -> HRESULT;
}

#[implement(IObjectWithSite)]
struct Tap {
    /// The site this TAP was handed, or 0.
    site: AtomicUsize,
}

impl IObjectWithSite_Impl for Tap_Impl {
    unsafe fn SetSite(&self, site: *mut c_void) -> HRESULT {
        // The pointer is only lent: `watcher::set_site` keeps what it needs.
        let had = self.site.swap(site as usize, Ordering::SeqCst);
        crate::guard(std::panic::AssertUnwindSafe(|| crate::watcher::set_site(had, site)))
    }

    unsafe fn GetSite(&self, _riid: *const GUID, _site: *mut *mut c_void) -> HRESULT {
        E_NOTIMPL
    }
}

#[implement(IClassFactory)]
struct TapFactory;

impl IClassFactory_Impl for TapFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: windows_core::Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        let result = if !punkouter.is_null() {
            Err(CLASS_E_NOAGGREGATION.into())
        } else {
            let tap: IUnknown = Tap { site: AtomicUsize::new(0) }.into();
            unsafe { tap.query(riid, ppvobject).ok() }
        };
        // XAML swallows a failure here without a trace: say what it asked for.
        crate::log_info!(
            "factory: CreateInstance(riid {}) -> 0x{:08X} on thread {}",
            guid_text(riid),
            result.as_ref().err().map(|err| err.code().0 as u32).unwrap_or(0),
            unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
        );
        result
    }

    fn LockServer(&self, _flock: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

fn guid_text(guid: *const GUID) -> String {
    match unsafe { guid.as_ref() } {
        Some(guid) => format!("{guid:?}"),
        None => "<null>".to_string(),
    }
}

/// `DllGetClassObject`: only `CLSID_TASKBAAR_TAP` is served.
pub fn get_class_object(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    let (clsid, iid) = unsafe { (rclsid.as_ref(), riid.as_ref()) };
    let hr = match (clsid, iid) {
        (Some(clsid), Some(iid)) if *clsid == CLSID_TASKBAAR_TAP => {
            let factory: IClassFactory = TapFactory.into();
            unsafe { factory.query(iid, ppv) }
        }
        _ => CLASS_E_CLASSNOTAVAILABLE,
    };
    let clsid_text = match clsid {
        Some(clsid) => format!("{clsid:?}"),
        None => "<null>".to_string(),
    };
    crate::log_info!(
        "factory: DllGetClassObject(clsid {clsid_text}, riid {}) -> 0x{:08X}",
        guid_text(riid),
        hr.0 as u32
    );
    hr
}
