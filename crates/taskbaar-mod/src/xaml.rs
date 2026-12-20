//! The system XAML (`Windows.UI.Xaml`) interfaces the mod calls.
//!
//! The windows crate doesn't ship Windows.UI.Xaml, so these are declared by
//! hand with the IIDs and the method order taken from this machine's
//! `Windows.UI.Xaml.winmd`. Out params are raw pointers: only the vtable slot
//! order matters.
//!
//! `IFrameworkElement` is declared up to `Parent` (the last method used) and
//! `IUIElement` in full, because `Measure`/`Arrange` come only at its end.
//! Skipping a method would shift every slot after it.

#![allow(non_snake_case)]

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::Foundation::{Point, Rect, Size};
use windows_core::{interface, Interface, HSTRING, IInspectable, IUnknown, IUnknown_Vtbl};

use crate::kept::KeptRef;

pub use windows_core::HRESULT;

pub type Raw = *mut c_void;

/// `Windows.UI.Xaml.Thickness`, which the windows crate leaves out with the rest of XAML.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thickness {
    pub Left: f32,
    pub Top: f32,
    pub Right: f32,
    pub Bottom: f32,
}

pub const VISIBILITY_VISIBLE: i32 = 0;
pub const VISIBILITY_COLLAPSED: i32 = 1;

#[interface("00000035-0000-0000-C000-000000000046")]
pub unsafe trait IActivationFactory: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn ActivateInstance(&self, instance: *mut Raw) -> HRESULT;
}

#[interface("5C526665-F60E-4912-AF59-5FE0680F089D")]
pub unsafe trait IDependencyObject: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn GetValue(&self, property: Raw, value: Raw) -> HRESULT;
    pub unsafe fn SetValue(&self, property: Raw, value: Raw) -> HRESULT;
    pub unsafe fn ClearValue(&self, property: Raw) -> HRESULT;
    pub unsafe fn ReadLocalValue(&self, property: Raw, value: Raw) -> HRESULT;
    pub unsafe fn GetAnimationBaseValue(&self, property: Raw, value: Raw) -> HRESULT;
    pub unsafe fn Dispatcher(&self, value: *mut Raw) -> HRESULT;
}

#[interface("A391D09B-4A99-4B7C-9D8D-6FA5D01F6FBF")]
pub unsafe trait IFrameworkElement: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn Triggers(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn Resources(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetResources(&self, value: Raw) -> HRESULT;
    pub unsafe fn Tag(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetTag(&self, value: Raw) -> HRESULT;
    pub unsafe fn Language(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetLanguage(&self, value: Raw) -> HRESULT;
    pub unsafe fn ActualWidth(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn ActualHeight(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn Width(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetWidth(&self, value: f64) -> HRESULT;
    pub unsafe fn Height(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetHeight(&self, value: f64) -> HRESULT;
    pub unsafe fn MinWidth(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetMinWidth(&self, value: f64) -> HRESULT;
    pub unsafe fn MaxWidth(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetMaxWidth(&self, value: f64) -> HRESULT;
    pub unsafe fn MinHeight(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetMinHeight(&self, value: f64) -> HRESULT;
    pub unsafe fn MaxHeight(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetMaxHeight(&self, value: f64) -> HRESULT;
    pub unsafe fn HorizontalAlignment(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetHorizontalAlignment(&self, value: i32) -> HRESULT;
    pub unsafe fn VerticalAlignment(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetVerticalAlignment(&self, value: i32) -> HRESULT;
    pub unsafe fn Margin(&self, value: *mut Thickness) -> HRESULT;
    pub unsafe fn SetMargin(&self, value: Thickness) -> HRESULT;
    pub unsafe fn Name(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetName(&self, value: Raw) -> HRESULT;
    pub unsafe fn BaseUri(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn DataContext(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetDataContext(&self, value: Raw) -> HRESULT;
    pub unsafe fn Style(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetStyle(&self, value: Raw) -> HRESULT;
    pub unsafe fn Parent(&self, value: *mut Raw) -> HRESULT;
}

#[interface("676D0BE9-B65C-41C6-BA40-58CF87F201C1")]
pub unsafe trait IUIElement: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn DesiredSize(&self, value: *mut Size) -> HRESULT;
    pub unsafe fn AllowDrop(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetAllowDrop(&self, value: i32) -> HRESULT;
    pub unsafe fn Opacity(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetOpacity(&self, value: f64) -> HRESULT;
    pub unsafe fn Clip(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetClip(&self, value: Raw) -> HRESULT;
    pub unsafe fn RenderTransform(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetRenderTransform(&self, value: Raw) -> HRESULT;
    pub unsafe fn Projection(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetProjection(&self, value: Raw) -> HRESULT;
    pub unsafe fn RenderTransformOrigin(&self, value: *mut Point) -> HRESULT;
    pub unsafe fn SetRenderTransformOrigin(&self, value: Point) -> HRESULT;
    pub unsafe fn IsHitTestVisible(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetIsHitTestVisible(&self, value: i32) -> HRESULT;
    pub unsafe fn Visibility(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetVisibility(&self, value: i32) -> HRESULT;
    pub unsafe fn RenderSize(&self, value: *mut Size) -> HRESULT;
    pub unsafe fn UseLayoutRounding(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetUseLayoutRounding(&self, value: i32) -> HRESULT;
    pub unsafe fn Transitions(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetTransitions(&self, value: Raw) -> HRESULT;
    pub unsafe fn CacheMode(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetCacheMode(&self, value: Raw) -> HRESULT;
    pub unsafe fn IsTapEnabled(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetIsTapEnabled(&self, value: i32) -> HRESULT;
    pub unsafe fn IsDoubleTapEnabled(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetIsDoubleTapEnabled(&self, value: i32) -> HRESULT;
    pub unsafe fn IsRightTapEnabled(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetIsRightTapEnabled(&self, value: i32) -> HRESULT;
    pub unsafe fn IsHoldingEnabled(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetIsHoldingEnabled(&self, value: i32) -> HRESULT;
    pub unsafe fn ManipulationMode(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetManipulationMode(&self, value: i32) -> HRESULT;
    pub unsafe fn PointerCaptures(&self, value: *mut Raw) -> HRESULT;
    // 25 events, each with an add and a remove: 50 slots.
    pub unsafe fn AddKeyUp(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveKeyUp(&self, token: i64) -> HRESULT;
    pub unsafe fn AddKeyDown(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveKeyDown(&self, token: i64) -> HRESULT;
    pub unsafe fn AddGotFocus(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveGotFocus(&self, token: i64) -> HRESULT;
    pub unsafe fn AddLostFocus(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveLostFocus(&self, token: i64) -> HRESULT;
    pub unsafe fn AddDragEnter(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveDragEnter(&self, token: i64) -> HRESULT;
    pub unsafe fn AddDragLeave(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveDragLeave(&self, token: i64) -> HRESULT;
    pub unsafe fn AddDragOver(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveDragOver(&self, token: i64) -> HRESULT;
    pub unsafe fn AddDrop(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveDrop(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerPressed(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerPressed(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerMoved(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerMoved(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerReleased(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerReleased(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerEntered(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerEntered(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerExited(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerExited(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerCaptureLost(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerCaptureLost(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerCanceled(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerCanceled(&self, token: i64) -> HRESULT;
    pub unsafe fn AddPointerWheelChanged(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemovePointerWheelChanged(&self, token: i64) -> HRESULT;
    pub unsafe fn AddTapped(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveTapped(&self, token: i64) -> HRESULT;
    pub unsafe fn AddDoubleTapped(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveDoubleTapped(&self, token: i64) -> HRESULT;
    pub unsafe fn AddHolding(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveHolding(&self, token: i64) -> HRESULT;
    pub unsafe fn AddRightTapped(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveRightTapped(&self, token: i64) -> HRESULT;
    pub unsafe fn AddManipulationStarting(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveManipulationStarting(&self, token: i64) -> HRESULT;
    pub unsafe fn AddManipulationInertiaStarting(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveManipulationInertiaStarting(&self, token: i64) -> HRESULT;
    pub unsafe fn AddManipulationStarted(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveManipulationStarted(&self, token: i64) -> HRESULT;
    pub unsafe fn AddManipulationDelta(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveManipulationDelta(&self, token: i64) -> HRESULT;
    pub unsafe fn AddManipulationCompleted(&self, handler: Raw, token: *mut i64) -> HRESULT;
    pub unsafe fn RemoveManipulationCompleted(&self, token: i64) -> HRESULT;
    pub unsafe fn Measure(&self, available_size: Size) -> HRESULT;
    pub unsafe fn Arrange(&self, final_rect: Rect) -> HRESULT;
    pub unsafe fn CapturePointer(&self, pointer: Raw, value: *mut i32) -> HRESULT;
    pub unsafe fn ReleasePointerCapture(&self, pointer: Raw) -> HRESULT;
    pub unsafe fn ReleasePointerCaptures(&self) -> HRESULT;
    pub unsafe fn AddHandler(&self, routed_event: Raw, handler: Raw, handled_events_too: i32) -> HRESULT;
    pub unsafe fn RemoveHandler(&self, routed_event: Raw, handler: Raw) -> HRESULT;
    pub unsafe fn TransformToVisual(&self, visual: Raw, value: *mut Raw) -> HRESULT;
    pub unsafe fn InvalidateMeasure(&self) -> HRESULT;
    pub unsafe fn InvalidateArrange(&self) -> HRESULT;
    pub unsafe fn UpdateLayout(&self) -> HRESULT;
}

#[interface("A25A1F58-C575-4196-91CF-9FDFB10445C3")]
pub unsafe trait IRectangleGeometry: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn Rect(&self, value: *mut Rect) -> HRESULT;
    pub unsafe fn SetRect(&self, value: Rect) -> HRESULT;
}

#[interface("E75758C4-D25D-4B1D-971F-596F17F12BAA")]
pub unsafe trait IVisualTreeHelperStatics: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn FindElementsInHostCoordinatesInPoint(&self, point: Point, subtree: Raw, value: *mut Raw) -> HRESULT;
    pub unsafe fn FindElementsInHostCoordinatesInRect(&self, rect: Rect, subtree: Raw, value: *mut Raw) -> HRESULT;
    pub unsafe fn FindElementsInHostCoordinatesInPointAll(&self, point: Point, subtree: Raw, include_all: i32, value: *mut Raw) -> HRESULT;
    pub unsafe fn FindElementsInHostCoordinatesInRectAll(&self, rect: Rect, subtree: Raw, include_all: i32, value: *mut Raw) -> HRESULT;
    pub unsafe fn GetChild(&self, reference: Raw, child_index: i32, value: *mut Raw) -> HRESULT;
    pub unsafe fn GetChildrenCount(&self, reference: Raw, value: *mut i32) -> HRESULT;
    pub unsafe fn GetParent(&self, reference: Raw, value: *mut Raw) -> HRESULT;
    pub unsafe fn DisconnectChildrenRecursive(&self, element: Raw) -> HRESULT;
}

#[interface("CF06CF99-58E9-4682-8326-50CAAB65ED7C")]
pub unsafe trait ILayoutInformationStatics: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn GetLayoutExceptionElement(&self, element: Raw, value: *mut Raw) -> HRESULT;
    pub unsafe fn GetLayoutSlot(&self, element: Raw, value: *mut Rect) -> HRESULT;
}

#[interface("A50A4BBD-8361-469C-90DA-E9A40C7474DF")]
pub unsafe trait IPanel: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    /// The panel's children: a `UIElementCollection`, handed over.
    pub unsafe fn Children(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn Background(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetBackground(&self, value: Raw) -> HRESULT;
    pub unsafe fn IsItemsHost(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn ChildrenTransitions(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetChildrenTransitions(&self, value: Raw) -> HRESULT;
}

#[interface("D4D61391-39AC-4950-9166-3606C264418B")]
pub unsafe trait IFontIcon: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    /// The glyph, as an `HSTRING`.
    pub unsafe fn Glyph(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetGlyph(&self, value: Raw) -> HRESULT;
    pub unsafe fn FontSize(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetFontSize(&self, value: f64) -> HRESULT;
    pub unsafe fn FontFamily(&self, value: *mut Raw) -> HRESULT;
    pub unsafe fn SetFontFamily(&self, value: Raw) -> HRESULT;
    /// A `FontWeight`, which is a single `int32`.
    pub unsafe fn FontWeight(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetFontWeight(&self, value: i32) -> HRESULT;
    pub unsafe fn FontStyle(&self, value: *mut i32) -> HRESULT;
    pub unsafe fn SetFontStyle(&self, value: i32) -> HRESULT;
}

#[interface("C975905C-3C36-4229-817B-178F64C0E113")]
pub unsafe trait ITranslateTransform: IUnknown {
    // IInspectable's own methods: every WinRT interface has them right after IUnknown.
    pub unsafe fn GetIids(&self, count: *mut u32, iids: *mut Raw) -> HRESULT;
    pub unsafe fn GetRuntimeClassName(&self, name: *mut Raw) -> HRESULT;
    pub unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;

    pub unsafe fn X(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetX(&self, value: f64) -> HRESULT;
    pub unsafe fn Y(&self, value: *mut f64) -> HRESULT;
    pub unsafe fn SetY(&self, value: f64) -> HRESULT;
}

thread_local! {
    /// Activation factories of the static classes below, as kept addresses:
    /// one reference per thread, never released (see `kept`).
    static VISUAL_TREE_HELPER: Cell<usize> = const { Cell::new(0) };
    static LAYOUT_INFORMATION: Cell<usize> = const { Cell::new(0) };
}

/// A factory that couldn't be obtained on a thread: not tried again.
const FACTORY_FAILED: usize = usize::MAX;

/// This thread's activation factory of a static class (or of a class of the
/// mod's own elements, see `arrows`).
pub(crate) fn factory<T: Interface>(cache: &Cell<usize>, class: &str) -> Option<&'static T> {
    if cache.get() == 0 {
        match unsafe { RoGetActivationFactory::<T>(&HSTRING::from(class)) } {
            Ok(factory) => cache.set(KeptRef::keep(factory).address()),
            Err(hr) => {
                cache.set(FACTORY_FAILED);
                crate::log_warn!("xaml: can't get the factory of {class} on thread {}: {hr:?}", unsafe {
                    windows::Win32::System::Threading::GetCurrentThreadId()
                });
            }
        }
    }
    if cache.get() == FACTORY_FAILED {
        return None;
    }
    // The thread-local slot is the pointer's home for the life of the thread.
    unsafe { &*(cache.as_ptr() as *const T) }.into()
}

/// Takes ownership of an HSTRING and returns its text.
pub fn hstring_to_string(raw: Raw) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    // Same transmute windows-core uses for the HSTRINGs the system returns.
    let value: HSTRING = unsafe { std::mem::transmute(raw) };
    Some(value.to_string_lossy())
}

/// The runtime class of an object, e.g. `Taskbar.TaskListButton`.
pub fn class_name(inspectable: &IInspectable) -> String {
    inspectable
        .GetRuntimeClassName()
        .map(|name| name.to_string_lossy().as_str().to_string())
        .unwrap_or_default()
}

/// The object as a `DependencyObject`, if it is one.
pub fn dependency_object(inspectable: &IInspectable) -> Option<IDependencyObject> {
    inspectable.cast().ok()
}

/// The `x:Name` of an element.
pub fn name(element: &IDependencyObject) -> Option<String> {
    let framework_element: IFrameworkElement = element.cast().ok()?;
    let mut raw = std::ptr::null_mut();
    succeeded(unsafe { framework_element.Name(&mut raw) })?;
    hstring_to_string(raw)
}

/// Whether an element's `x:Name` is `name`, without making a string of it.
pub fn named(element: &IDependencyObject, name: &str) -> bool {
    let Ok(framework_element) = element.cast::<IFrameworkElement>() else {
        return false;
    };
    let mut raw = std::ptr::null_mut();
    if unsafe { framework_element.Name(&mut raw) }.is_err() {
        return false;
    }
    // The call handed the string over: it is compared and then let go.
    let value: HSTRING = unsafe { std::mem::transmute(raw) };
    value == name
}

/// `None` when the call failed, for the helpers in this file.
fn succeeded(hr: HRESULT) -> Option<()> {
    hr.is_ok().then_some(())
}

fn from_raw_interface<T: windows_core::Interface>(raw: Raw) -> Option<T> {
    if raw.is_null() {
        None
    } else {
        // Out parameters hand ownership over.
        Some(unsafe { T::from_raw(raw) })
    }
}

pub fn parent(element: &IDependencyObject) -> Option<IDependencyObject> {
    let helper = VISUAL_TREE_HELPER.with(|cache| factory::<IVisualTreeHelperStatics>(cache, "Windows.UI.Xaml.Media.VisualTreeHelper"))?;
    let mut raw = std::ptr::null_mut();
    succeeded(unsafe { helper.GetParent(element.as_raw(), &mut raw) })?;
    from_raw_interface(raw)
}

pub fn children_count(element: &IDependencyObject) -> i32 {
    let Some(helper) = VISUAL_TREE_HELPER.with(|cache| factory::<IVisualTreeHelperStatics>(cache, "Windows.UI.Xaml.Media.VisualTreeHelper")) else {
        return 0;
    };
    let mut count = 0i32;
    unsafe {
        let _ = helper.GetChildrenCount(element.as_raw(), &mut count);
    }
    count
}

pub fn child(element: &IDependencyObject, index: i32) -> Option<IDependencyObject> {
    let helper = VISUAL_TREE_HELPER.with(|cache| factory::<IVisualTreeHelperStatics>(cache, "Windows.UI.Xaml.Media.VisualTreeHelper"))?;
    let mut raw = std::ptr::null_mut();
    succeeded(unsafe { helper.GetChild(element.as_raw(), index, &mut raw) })?;
    from_raw_interface(raw)
}

/// The size an element asked for when it was last measured.
pub fn desired_size(element: &IDependencyObject) -> Option<Size> {
    let ui: IUIElement = element.cast().ok()?;
    let mut size = Size::default();
    succeeded(unsafe { ui.DesiredSize(&mut size) })?;
    Some(size)
}

/// The rect the element's parent gave it, relative to the parent.
pub fn layout_slot(element: &IDependencyObject) -> Option<Rect> {
    let framework_element: IFrameworkElement = element.cast().ok()?;
    let information = LAYOUT_INFORMATION.with(|cache| factory::<ILayoutInformationStatics>(cache, "Windows.UI.Xaml.Controls.Primitives.LayoutInformation"))?;
    let mut rect = Rect::default();
    succeeded(unsafe { information.GetLayoutSlot(framework_element.as_raw(), &mut rect) })?;
    Some(rect)
}
