//! COM interfaces of the XAML Diagnostics API (`xamlom.h`), which the windows
//! crate doesn't ship.
//!
//! Only `IVisualTreeService` is declared in full; the `2` and `3` versions are
//! needed just for their first two slots (`Advise`/`Unadvise`), so they are cut
//! after those, which keeps the vtable prefix valid.

#![allow(non_snake_case)]
#![allow(clippy::upper_case_acronyms)]

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows_core::{interface, IUnknown, IUnknown_Vtbl, PCWSTR};

pub use windows_core::HRESULT;

pub type InstanceHandle = u64;
pub type BSTR = *mut u16;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SourceInfo {
    pub file_name: BSTR,
    pub line_number: u32,
    pub column_number: u32,
    pub char_position: u32,
    pub hash: BSTR,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParentChildRelation {
    pub parent: InstanceHandle,
    pub child: InstanceHandle,
    pub child_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VisualElement {
    pub handle: InstanceHandle,
    pub src_info: SourceInfo,
    pub type_name: BSTR,
    pub name: BSTR,
    pub num_children: u32,
}

pub const VISUAL_MUTATION_ADD: i32 = 0;

pub fn bstr_to_string(s: BSTR) -> String {
    if s.is_null() {
        return String::new();
    }
    // A BSTR is prefixed by its length in bytes, as a u32 right before the data.
    let bytes = unsafe { *(s as *mut u8).sub(4).cast::<u32>() } / 2;
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s, bytes as usize) })
}

#[interface("AA7A8931-80E4-4FEC-8F3B-553F87B4966E")]
pub unsafe trait IVisualTreeServiceCallback: IUnknown {
    pub unsafe fn OnVisualTreeChange(
        &self,
        relation: *const ParentChildRelation,
        element: *const VisualElement,
        mutation_type: i32,
    ) -> HRESULT;
}

#[interface("BAD9EB88-AE77-4397-B948-5FA2DB0A19EA")]
pub unsafe trait IVisualTreeServiceCallback2: IVisualTreeServiceCallback {
    pub unsafe fn OnElementStateChanged(&self, element: InstanceHandle, element_state: i32, context: PCWSTR)
        -> HRESULT;
}

#[interface("A593B11A-D17F-48BB-8F66-83910731C8A5")]
pub unsafe trait IVisualTreeService: IUnknown {
    pub unsafe fn AdviseVisualTreeChange(&self, callback: *mut c_void) -> HRESULT;
    pub unsafe fn UnadviseVisualTreeChange(&self, callback: *mut c_void) -> HRESULT;
}

#[interface("130F5136-EC43-4F61-89C7-9801A36D2E95")]
pub unsafe trait IVisualTreeService2: IVisualTreeService {}

#[interface("0E79C6E0-85A0-4BE8-B41A-655CF1FD19BD")]
pub unsafe trait IVisualTreeService3: IVisualTreeService2 {}

#[interface("18C9E2B6-3F43-4116-9F2B-FF935D7770D2")]
pub unsafe trait IXamlDiagnostics: IUnknown {
    pub unsafe fn GetDispatcher(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetUiLayer(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetApplication(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetIInspectableFromHandle(&self, handle: InstanceHandle, instance: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetHandleFromIInspectable(&self, instance: *mut c_void, handle: *mut InstanceHandle) -> HRESULT;
    pub unsafe fn HitTest(&self, rect: *const RECT, count: *mut u32, handles: *mut *mut InstanceHandle) -> HRESULT;
    pub unsafe fn RegisterInstance(&self, instance: *mut c_void, handle: *mut InstanceHandle) -> HRESULT;
    pub unsafe fn GetInitializationData(&self, data: *mut BSTR) -> HRESULT;
}

/// Not in xamlom.h. Implemented by the XAML diagnostics object; it releases the
/// reference the diagnostics keep for an element they reported (same trick as
/// the Taskbar Styler mod).
#[interface("735941A2-3EE3-495A-8DA9-972627003075")]
pub unsafe trait IXamlDiagnosticsTestHooks: IUnknown {
    pub unsafe fn UnregisterInstance(&self, handle: InstanceHandle) -> HRESULT;
    pub unsafe fn TryGetDispatcherQueueForObject(&self, handle: InstanceHandle, queue: *mut *mut c_void) -> HRESULT;
}
