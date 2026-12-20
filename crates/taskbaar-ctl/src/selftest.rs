//! `taskbaar-ctl selftest`: exercises the DLL's COM object in this process,
//! before it is ever loaded into explorer.exe.
//!
//! Loads the DLL, asks `DllGetClassObject` for the TAP factory, creates the
//! TAP as XAML does, and calls `SetSite`/`GetSite` through its vtable.
//! Nothing touches XAML: `TaskbaarStart` isn't called.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{E_NOTIMPL, S_OK};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IClassFactory, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::core::{GUID, HRESULT, Interface};

use crate::inject::TAP_CLSID;

type DllGetClassObjectFn =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type SetSiteFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT;
type GetSiteFn = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type CreateInstanceFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type AddRefReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

// IID_IObjectWithSite, ocidl.h.
const IID_IOBJECTWITHSITE: GUID = GUID::from_u128(0xFC4801A3_2BA9_11CF_A229_00AA003D7352);

/// The function at `slot` of the vtable behind `object`.
unsafe fn vtable_fn(object: *mut c_void, slot: usize) -> usize {
    let vtable = *(object as *const *const usize);
    *vtable.add(slot)
}

/// `object->Release()`, through the object's own vtable.
unsafe fn release(object: *mut c_void) {
    let release: AddRefReleaseFn = std::mem::transmute(vtable_fn(object, 2));
    release(object);
}

pub fn run(dll: &Path) -> u32 {
    let mut failures = 0usize;
    let mut check = |ok: bool, what: &str| {
        println!("  [{}] {what}", if ok { 'x' } else { ' ' });
        if !ok {
            failures += 1;
        }
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let wide: Vec<u16> = dll.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let Ok(module) = (unsafe {
        LoadLibraryExW(
            windows::core::PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }) else {
        println!("error: can't load {}", dll.display());
        return 1;
    };

    println!("selftest of {}", dll.display());
    let name = b"DllGetClassObject\0";
    let Some(proc) = (unsafe { GetProcAddress(module, windows::core::PCSTR(name.as_ptr())) }) else {
        println!("error: no DllGetClassObject");
        return 1;
    };
    let get_class_object: DllGetClassObjectFn = unsafe { std::mem::transmute(proc) };

    let mut factory_raw = std::ptr::null_mut();
    let hr = unsafe { get_class_object(&TAP_CLSID, &IClassFactory::IID, &mut factory_raw) };
    check(hr == S_OK, &format!("DllGetClassObject(TAP, IClassFactory) -> 0x{:08X}", hr.0 as u32));

    // A CLSID that isn't served must be refused.
    let mut ignored = std::ptr::null_mut();
    let other = GUID::from_u128(0x00000000_0000_0000_0000_000000000001);
    let hr_other = unsafe { get_class_object(&other, &IClassFactory::IID, &mut ignored) };
    check(hr_other.is_err() && ignored.is_null(), "DllGetClassObject rejects other CLSIDs");

    if factory_raw.is_null() {
        unsafe { CoUninitialize() };
        return 1;
    }

    // IClassFactory::CreateInstance, called through the vtable (slot 3).
    let create: CreateInstanceFn = unsafe { std::mem::transmute(vtable_fn(factory_raw, 3)) };
    let mut tap = std::ptr::null_mut();
    let created = unsafe { create(factory_raw, std::ptr::null_mut(), &IID_IOBJECTWITHSITE, &mut tap) };
    check(created.is_ok() && !tap.is_null(), "CreateInstance(TAP, IObjectWithSite)");

    // Aggregation isn't supported.
    let mut aggregated = std::ptr::null_mut();
    let refused = unsafe { create(factory_raw, tap, &IID_IOBJECTWITHSITE, &mut aggregated) };
    check(refused.is_err() && aggregated.is_null(), "CreateInstance refuses aggregation");

    if tap.is_null() {
        unsafe {
            release(factory_raw);
            CoUninitialize();
        }
        return 1;
    }

    let query: QueryInterfaceFn = unsafe { std::mem::transmute(vtable_fn(tap, 0)) };
    let add_ref: AddRefReleaseFn = unsafe { std::mem::transmute(vtable_fn(tap, 1)) };
    let release_tap: AddRefReleaseFn = unsafe { std::mem::transmute(vtable_fn(tap, 2)) };
    let set_site: SetSiteFn = unsafe { std::mem::transmute(vtable_fn(tap, 3)) };
    let get_site: GetSiteFn = unsafe { std::mem::transmute(vtable_fn(tap, 4)) };

    // Reference counting must be balanced.
    let count_after_add = unsafe { add_ref(tap) };
    let count_after_release = unsafe { release_tap(tap) };
    check(count_after_add == count_after_release + 1, "AddRef/Release are balanced");

    let mut unknown = std::ptr::null_mut();
    let hr = unsafe { query(tap, &IID_IOBJECTWITHSITE, &mut unknown) };
    check(hr == S_OK && unknown == tap, "QueryInterface(IObjectWithSite) returns the same object");
    if !unknown.is_null() {
        unsafe { release(unknown) };
    }

    let mut site = std::ptr::null_mut();
    let hr = unsafe { set_site(tap, std::ptr::null_mut()) };
    check(hr == S_OK, &format!("SetSite(null) -> 0x{:08X}", hr.0 as u32));
    let hr = unsafe { get_site(tap, &IID_IOBJECTWITHSITE, &mut site) };
    check(hr == E_NOTIMPL, "GetSite -> E_NOTIMPL");
    unsafe { release(tap) };

    // The IUnknown identity is queryable from the site interface too.
    let mut again = std::ptr::null_mut();
    let made_again = unsafe { create(factory_raw, std::ptr::null_mut(), &IID_IOBJECTWITHSITE, &mut again) };
    check(made_again.is_ok() && !again.is_null(), "CreateInstance(TAP, IObjectWithSite) again");
    if !again.is_null() {
        let query_again: QueryInterfaceFn = unsafe { std::mem::transmute(vtable_fn(again, 0)) };
        let mut as_unknown = std::ptr::null_mut();
        let hr = unsafe { query_again(again, &windows::core::IUnknown::IID, &mut as_unknown) };
        check(hr == S_OK && !as_unknown.is_null(), "QueryInterface(IUnknown) on the site");
        if !as_unknown.is_null() {
            unsafe { release(as_unknown) };
        }
        unsafe { release(again) };
    }

    unsafe {
        release(factory_raw);
        CoUninitialize();
    }
    if failures == 0 {
        println!("selftest OK");
        0
    } else {
        println!("selftest FAILED: {failures} check(s)");
        1
    }
}
