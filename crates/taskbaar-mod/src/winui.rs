//! The few WinUI (`Microsoft.UI.Xaml.Controls`) interfaces the mod calls.
//!
//! The windows crate doesn't ship WinUI, so these are declared by hand with the
//! IIDs and the method order taken from this machine's
//! `Microsoft.UI.Xaml.CBS_8wekyb3d8bbwe\Microsoft.UI.Xaml.winmd`. Out params are
//! raw pointers: only the vtable slot order matters.
//!
//! Slots that are not used are still declared, because skipping one would shift
//! the ones after it.

#![allow(non_snake_case)]

use std::ffi::c_void;

use windows::Foundation::{Point, Rect, Size};
use windows_core::{interface, IUnknown, IUnknown_Vtbl};

use crate::xaml::Raw;

pub use windows_core::HRESULT;

/// ItemsRepeater.Layout returns this. Never called.
#[interface("24E50C1C-9C51-5144-9DDC-3F500191C262")]
pub unsafe trait ILayout: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
}

#[interface("0BD894F2-EDFC-5DDF-A166-2DB14BBFDF35")]
pub unsafe trait IItemsRepeater: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn ItemsSource(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn SetItemsSource(&self, value: *mut c_void) -> HRESULT;
    pub unsafe fn ItemsSourceView(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn ItemTemplate(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn SetItemTemplate(&self, value: *mut c_void) -> HRESULT;
    pub unsafe fn Layout(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn SetLayout(&self, value: *mut c_void) -> HRESULT;
    pub unsafe fn HorizontalCacheLength(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetHorizontalCacheLength(&self, value: f64) -> HRESULT;
    pub unsafe fn VerticalCacheLength(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetVerticalCacheLength(&self, value: f64) -> HRESULT;
    pub unsafe fn Background(&self, value: *mut *mut c_void) -> HRESULT;
    pub unsafe fn SetBackground(&self, value: *mut c_void) -> HRESULT;
    pub unsafe fn GetElementIndex(&self, element: *mut c_void, index: *mut i32) -> HRESULT;
    pub unsafe fn TryGetElement(&self, index: i32, element: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetOrCreateElement(&self, index: i32, element: *mut *mut c_void) -> HRESULT;
}

/// Passed to the layout overrides. Only read from.
#[interface("283143F4-3716-5001-90AD-1079F20DF4BA")]
pub unsafe trait IVirtualizingLayoutContext: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn ItemCount(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn GetItemAt(&self, index: i32, item: *mut *mut c_void) -> HRESULT;
    pub unsafe fn RealizationRect(&self, value: *mut Rect) -> HRESULT;
    pub unsafe fn GetOrCreateElementAt(&self, index: i32, element: *mut *mut c_void) -> HRESULT;
    pub unsafe fn GetOrCreateElementAtWithOptions(&self, index: i32, options: i32, element: *mut *mut c_void) -> HRESULT;
    pub unsafe fn RecycleElement(&self, element: *mut c_void) -> HRESULT;
    pub unsafe fn RecommendedAnchorIndex(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn LayoutOrigin(&self, value: *mut Point) -> HRESULT;
    pub unsafe fn SetLayoutOrigin(&self, value: Point) -> HRESULT;
}

/// The overrides a `VirtualizingLayout` implements. The taskbar's
/// `TaskbarCollapsibleLayout` implements it, and the XAML framework calls
/// `MeasureOverride`/`ArrangeOverride` through this vtable: that is where the
/// mod intercepts the layout.
#[interface("D9996F1E-62BE-515E-843D-083506DF3E7D")]
pub unsafe trait IVirtualizingLayoutOverrides: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn InitializeForContextCore(&self, context: *mut c_void) -> HRESULT;
    pub unsafe fn UninitializeForContextCore(&self, context: *mut c_void) -> HRESULT;
    /// ABI: `HRESULT (this, context, Size availableSize, Size* result)`.
    pub unsafe fn MeasureOverride(&self, context: *mut c_void, available_size: Size, result: *mut Size) -> HRESULT;
    /// ABI: `HRESULT (this, context, Size finalSize, Size* result)`.
    pub unsafe fn ArrangeOverride(&self, context: *mut c_void, final_size: Size, result: *mut Size) -> HRESULT;
    pub unsafe fn OnItemsChangedCore(&self, context: *mut c_void, source: *mut c_void, args: *mut c_void) -> HRESULT;
}

// Vtable indices of the two overrides: IUnknown and IInspectable take the
// first six slots of every WinRT interface.
pub const VT_SLOT_MEASURE: usize = 8;
pub const VT_SLOT_ARRANGE: usize = 9;
pub const VT_SLOTS: usize = 11;

pub type MeasureOverrideFn =
    unsafe extern "system" fn(*mut c_void, *mut c_void, Size, *mut Size) -> HRESULT;
pub type ArrangeOverrideFn = MeasureOverrideFn;
