//! Intercepts the taskbar layout's `MeasureOverride`/`ArrangeOverride`.
//!
//! The repeater's layout is a `TaskbarCollapsibleLayout`, a WinUI
//! `VirtualizingLayout`. XAML calls its overrides through the vtable of the
//! `IVirtualizingLayoutOverrides` interface of that one instance, so the vtable
//! pointer of the instance is swapped for a copy with two slots replaced. No
//! symbols and no code patching are involved, which keeps the mod working
//! across Windows updates.
//!
//! A hooked instance is kept alive (see `kept`) until its vtable is put back:
//! the pointer that was overwritten must be restored before the instance is
//! destroyed, and that needs the instance. What a hook needs to call the
//! original outlives the hooking: a layout pass under way when the vtable is
//! put back still arrives at a hook, and an error returned there is an
//! exception in XAML, which takes the host down.
//!
//! Whatever a hook does, the original override is always called, and what
//! comes back from it is what XAML gets. For the taskbar's own repeater,
//! outside a probe, the hooks go further: the layout is given room along the
//! bar, and once it has arranged the taskbar, the buttons are moved the mod's
//! way (see `flow`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, MEM_IMAGE, PAGE_EXECUTE_READ, PAGE_GUARD,
    PAGE_NOACCESS, PAGE_READONLY, PAGE_WRITECOPY,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Foundation::{Rect, Size};
use windows_core::{IInspectable, Interface, IUnknown};

use crate::kept::{borrowed, KeptRef};
use crate::watcher::{clear_flag, set_flag, FLAG_LAYOUT_HOOKED};
use crate::winui::{
    ArrangeOverrideFn, IItemsRepeater, IVirtualizingLayoutContext, IVirtualizingLayoutOverrides,
    MeasureOverrideFn, VT_SLOT_ARRANGE, VT_SLOT_MEASURE, VT_SLOTS,
};
use crate::xaml::{self, class_name, children_count, child, IDependencyObject};

/// What `attach` made of a repeater's layout.
#[derive(Debug)]
pub enum Attach {
    /// The layout's overrides are hooked; the number identifies it in `PATCHED`.
    Hooked(usize),
    /// Looked at, and left alone.
    Inspected,
    /// The repeater has no layout yet: look again later.
    Retry,
    /// Not something that can be hooked; don't look again.
    Refused,
}

/// What marks a replacement vtable as the mod's (see `originals`).
const SIGNATURE: usize = usize::from_le_bytes(*b"TASKBAAR");

/// The vtable a hooked instance points at: the instance's own slots with two
/// replaced, and what a hook needs to call the originals, right before them.
#[repr(C)]
struct Replacement {
    signature: usize,
    measure: usize,
    arrange: usize,
    vtable: [usize; VT_SLOTS],
}

/// A layout instance the mod hooked. Kept for as long as the process runs,
/// its vtable put back or not: a call that was already under way still
/// arrives at a hook, which needs the original.
struct Patched {
    /// The vtable the instance had.
    vtable: usize,
    /// Whether the instance points at the replacement right now.
    active: bool,
    /// The reference that keeps the instance alive while hooked.
    layout: KeptRef,
    /// The repeater it lays out, for the log. The same reference `taskbar`
    /// holds, which outlasts the hooking. None once that went away.
    repeater: KeptRef,
    /// Whether the mod arranges this repeater's buttons its own way (see
    /// `flow`): the taskbar's own, outside a probe.
    flow: bool,
}

/// Keyed by the address of the hooked `IVirtualizingLayoutOverrides` instance.
static PATCHED: Mutex<Option<HashMap<usize, Patched>>> = Mutex::new(None);

static FAILURES: AtomicU32 = AtomicU32::new(0);
static LOG_PANICS: AtomicU32 = AtomicU32::new(0);
static MEASURE_LOGS: AtomicU32 = AtomicU32::new(0);
static ARRANGE_LOGS: AtomicU32 = AtomicU32::new(0);
pub static MEASURES: AtomicU32 = AtomicU32::new(0);
pub static ARRANGES: AtomicU32 = AtomicU32::new(0);

/// How to log call number `n`: 2 = full (with every child of the repeater),
/// 1 = one line. Layout passes are few and say everything about what the bar
/// is doing, so none is skipped: the ones that went wrong were always past
/// a limit.
fn log_level(counter: &AtomicU32, full: u32) -> (u32, u8) {
    let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
    (n, if n <= full { 2 } else { 1 })
}

/// Looks at the layout of the repeater `kept` (an element the mod keeps),
/// hooking its overrides when `hook` is set, and arranging its buttons the
/// mod's way when `flow` is.
pub fn attach(kept: KeptRef, hook: bool, flow: bool) -> Attach {
    let Some(element) = kept.get::<xaml::IDependencyObject>() else {
        return Attach::Retry;
    };
    let Ok(repeater) = element.cast::<IItemsRepeater>() else {
        log_once(&FAILURES, "layout: the repeater is not an IItemsRepeater");
        return Attach::Refused;
    };

    let mut layout_raw = std::ptr::null_mut();
    let hr = unsafe { repeater.Layout(&mut layout_raw) };
    if hr.is_err() || layout_raw.is_null() {
        return Attach::Retry;
    }
    // The getter only lends the pointer: borrow it.
    let Some(unknown) = borrowed::<IUnknown>(&layout_raw) else {
        return Attach::Retry;
    };
    let Ok(layout) = unknown.cast::<IInspectable>() else {
        return Attach::Refused;
    };
    let class = class_name(&layout);

    let Ok(overrides) = layout.cast::<IVirtualizingLayoutOverrides>() else {
        log_once(
            &FAILURES,
            &format!("layout: {class} doesn't implement IVirtualizingLayoutOverrides"),
        );
        return Attach::Refused;
    };
    let key = overrides.as_raw() as usize;
    if crate::lock(&PATCHED).as_ref().is_some_and(|map| map.get(&key).is_some_and(|patched| patched.active)) {
        return Attach::Hooked(key);
    }
    // An entry left from an earlier hooking, maybe of another instance that
    // lived at this address: it will be replaced.

    let Some(vtable) = inspect(&overrides, &class) else {
        return Attach::Refused;
    };
    if !hook {
        crate::log_info!("layout: {class}: looked at, left alone");
        return Attach::Inspected;
    }
    unsafe { patch(key, vtable, &class, KeptRef::keep(layout), kept, flow) }
}

fn log_once(counter: &AtomicU32, message: &str) {
    if counter.fetch_add(1, Ordering::Relaxed) == 0 {
        crate::log_error!("{message}");
    }
}

/// The file name of the module containing `address`, if any.
fn module_containing(address: usize) -> Option<String> {
    let mut module = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows_core::PCWSTR(address as *const u16),
            &mut module,
        )
        .ok()?;
    }
    let mut buffer = [0u16; 260];
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    let path = String::from_utf16_lossy(&buffer[..len.min(buffer.len())]);
    path.rsplit('\\').next().map(str::to_string)
}

/// Whether `address` is mapped from a module's read-only data: where a
/// compiler puts a vtable, or the code a vtable slot points at.
fn is_readonly_image(address: usize) -> bool {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let read = unsafe { VirtualQuery(Some(address as *const c_void), &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    if read == 0 {
        return false;
    }
    info.Type == MEM_IMAGE
        && matches!(info.Protect.0 & 0xFF, p if p == PAGE_READONLY.0 || p == PAGE_EXECUTE_READ.0 || p == PAGE_WRITECOPY.0)
}

/// Whether a word could be read at `address` at all.
fn is_readable(address: usize) -> bool {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let read = unsafe { VirtualQuery(Some(address as *const c_void), &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    read != 0
        && info.BaseAddress as usize + info.RegionSize >= address + std::mem::size_of::<usize>()
        && info.State == MEM_COMMIT
        && info.Protect.0 & (PAGE_NOACCESS.0 | PAGE_GUARD.0) == 0
}

/// Checks that the vtable is what a `VirtualizingLayout` implementation's
/// looks like, and says what it found. The vtable's address, if so.
fn inspect(overrides: &IVirtualizingLayoutOverrides, class: &str) -> Option<*const usize> {
    // The first word of the interface instance is its vtable pointer.
    let object = overrides.as_raw() as *mut usize;
    let vtable: usize = unsafe { *object };
    if vtable == 0 || !vtable.is_multiple_of(std::mem::align_of::<usize>()) || !is_readonly_image(vtable) {
        crate::log_error!("layout: {class}: vtable pointer 0x{vtable:x} isn't a module's read-only data; not hooking");
        return None;
    }

    // All five overrides must be code in the same module: the one implementing
    // the layout. Anything else means the vtable isn't laid out as expected,
    // and replacing a slot would redirect an unrelated call.
    let slots: Vec<usize> = (6..VT_SLOTS).map(|slot| unsafe { *(vtable as *const usize).add(slot) }).collect();
    let modules: Vec<Option<String>> = slots
        .iter()
        .map(|address| is_readonly_image(*address).then(|| module_containing(*address)).flatten())
        .collect();
    let measure = slots[VT_SLOT_MEASURE - 6];
    let arrange = slots[VT_SLOT_ARRANGE - 6];
    let same_module = modules.iter().all(|module| module.is_some() && module == &modules[0]);
    crate::log_info!(
        "layout: {class}: instance 0x{:x}, vtable 0x{vtable:x}, overrides {:x?}, modules {:?}",
        object as usize, slots, modules
    );
    if !same_module || measure == arrange {
        crate::log_error!("layout: {class}: vtable doesn't look like a VirtualizingLayout; not hooking");
        return None;
    }
    crate::log_info!(
        "layout: {class}: measure 0x{measure:x}, arrange 0x{arrange:x}, both in {:?}",
        modules[0].clone().unwrap_or_default()
    );
    Some(vtable as *const usize)
}

/// # Safety
/// `vtable` must be what `inspect` made of the instance at `key`, and `layout`
/// the reference the mod keeps to that instance.
unsafe fn patch(
    key: usize,
    vtable: *const usize,
    class: &str,
    layout: KeptRef,
    repeater: KeptRef,
    flow: bool,
) -> Attach {
    let mut replacement = Box::new(Replacement {
        signature: SIGNATURE,
        measure: *vtable.add(VT_SLOT_MEASURE),
        arrange: *vtable.add(VT_SLOT_ARRANGE),
        vtable: std::array::from_fn(|slot| *vtable.add(slot)),
    });
    replacement.vtable[VT_SLOT_MEASURE] = measure_hook as *const () as usize;
    replacement.vtable[VT_SLOT_ARRANGE] = arrange_hook as *const () as usize;
    // Leaked on purpose: a call under way may still arrive at it long after.
    let replacement = Box::into_raw(replacement);

    crate::lock(&PATCHED).get_or_insert_with(HashMap::new).insert(
        key,
        Patched { vtable: vtable as usize, active: true, layout, repeater, flow },
    );

    // An aligned pointer store: atomic on this machine, so a call racing it
    // sees either vtable whole.
    *(key as *mut usize) = std::ptr::addr_of!((*replacement).vtable) as usize;

    set_flag(FLAG_LAYOUT_HOOKED);
    crate::log_info!(
        "layout: {class}: vtable hooked ({})",
        if flow { "arranging the buttons the mod's way" } else { "observe only" }
    );
    Attach::Hooked(key)
}

/// Puts the original vtable of a hooked layout back. Called on the XAML UI
/// thread that reported its repeater as removed.
pub fn detach(key: usize) {
    let (layout, repeater) = {
        let mut patched = crate::lock(&PATCHED);
        let Some(patched) = patched.as_mut().and_then(|map| map.get_mut(&key)) else {
            return;
        };
        if patched.active {
            unsafe {
                *(key as *mut usize) = patched.vtable;
            }
            patched.active = false;
        }
        // The repeater is going away: a late call must not look at it.
        let repeater = patched.repeater;
        patched.repeater = KeptRef::default();
        (std::mem::take(&mut patched.layout), repeater)
    };
    // Let go once the tree walk reporting the removal is over.
    crate::release::later(move || unsafe { layout.release::<IInspectable>() });
    crate::flow::forget(repeater);
    clear_if_empty();
}

/// Puts every original vtable back. Used when the mod is ejected or backs
/// off; may run on any thread, so the kept references are simply left to be.
pub fn restore_all() {
    for (key, patched) in crate::lock(&PATCHED).iter_mut().flat_map(|map| map.iter_mut()) {
        if patched.active {
            unsafe {
                *(*key as *mut usize) = patched.vtable;
            }
            patched.active = false;
        }
    }
    clear_flag(FLAG_LAYOUT_HOOKED);
}

fn any_active() -> bool {
    crate::lock(&PATCHED).as_ref().is_some_and(|map| map.values().any(|patched| patched.active))
}

fn clear_if_empty() {
    if !any_active() {
        clear_flag(FLAG_LAYOUT_HOOKED);
    }
}

/// What a hook needs for the instance `this`: the original vtable, the
/// repeater it lays out, and whether the mod arranges its buttons.
fn original(this: *mut c_void) -> Option<(usize, KeptRef, bool)> {
    let key = this as usize;
    crate::lock(&PATCHED)
        .as_ref()
        .and_then(|map| map.get(&key))
        .map(|patched| (patched.vtable, patched.repeater, patched.flow))
}

/// The original overrides of a hooked instance, from the instance alone: its
/// vtable is one of the mod's replacements, which say so. For an instance the
/// mod's table doesn't know, which should not happen.
///
/// # Safety
/// `this` must be a pointer XAML called a layout override on.
unsafe fn originals(this: *mut c_void) -> Option<(usize, usize)> {
    if !is_readable(this as usize) {
        return None;
    }
    let vtable = *(this as *const usize);
    let before = std::mem::offset_of!(Replacement, vtable);
    if !is_readable(vtable.wrapping_sub(before)) {
        return None;
    }
    let replacement = &*((vtable as *const u8).sub(before) as *const Replacement);
    (replacement.signature == SIGNATURE).then_some((replacement.measure, replacement.arrange))
}

/// The original override at `slot` for the instance `this`, and the repeater
/// it lays out (none if only the replacement vtable knew it).
///
/// # Safety
/// `this` must be a pointer XAML called a layout override on.
unsafe fn original_of(this: *mut c_void, slot: usize) -> Option<(usize, KeptRef, bool)> {
    if let Some((vtable, repeater, flow)) = original(this) {
        return Some((*((vtable as *const usize).add(slot)), repeater, flow));
    }
    let (measure, arrange) = originals(this)?;
    Some((
        if slot == VT_SLOT_MEASURE { measure } else { arrange },
        KeptRef::default(),
        false,
    ))
}

/// For an instance no hook can account for. An error from an override is an
/// exception in XAML, which takes the host down: this never happened, and
/// leaves a trace if it does.
fn unknown(this: *mut c_void) -> windows_core::HRESULT {
    log_once(&FAILURES, &format!("layout: a hook was called for an instance that isn't hooked (0x{:x})", this as usize));
    E_FAIL
}

/// Logs what a hook saw, unless logging itself fails: a panic in here is
/// caught, or it would unwind into XAML.
fn logged(what: &str, log: impl FnOnce()) {
    if std::panic::catch_unwind(AssertUnwindSafe(log)).is_err() {
        log_once(&LOG_PANICS, &format!("layout: logging a {what} panicked"));
    }
}

unsafe extern "system" fn measure_hook(
    this: *mut c_void,
    context: *mut c_void,
    available_size: Size,
    result: *mut Size,
) -> windows_core::HRESULT {
    let Some((function, repeater, flow)) = original_of(this, VT_SLOT_MEASURE) else {
        return unknown(this);
    };
    let original: MeasureOverrideFn = std::mem::transmute(function);
    // The mod's taskbar is measured as if the bar had room for every button
    // (see `flow::room`), and what the layout asks for is fitted back into the
    // bar as it is.
    let given = if flow {
        kept_or("making room", available_size, || crate::flow::room(context, repeater, available_size))
    } else {
        available_size
    };
    let hr = original(this, context, given, result);
    if hr.is_ok() && flow && !result.is_null() {
        *result = crate::flow::fitted(*result, available_size);
    }
    MEASURES.fetch_add(1, Ordering::Relaxed);
    let (n, level) = log_level(&MEASURE_LOGS, 4);
    if level > 0 {
        let pass = Pass { asked: available_size, given, returned: seen(result), n, hr };
        logged("measure", || log_measure(context, &pass));
    }
    hr
}

unsafe extern "system" fn arrange_hook(
    this: *mut c_void,
    context: *mut c_void,
    final_size: Size,
    result: *mut Size,
) -> windows_core::HRESULT {
    let Some((function, repeater, flow)) = original_of(this, VT_SLOT_ARRANGE) else {
        return unknown(this);
    };
    let original: ArrangeOverrideFn = std::mem::transmute(function);
    let began = std::time::Instant::now();
    let given = if flow {
        kept_or("making room", final_size, || crate::flow::room(context, repeater, final_size))
    } else {
        final_size
    };
    let room = micros(began);
    // The native layout raises its bounds event with its own places, which
    // the mod raises it again over: for the native arrangement the event has
    // no handlers, and that first call into explorer.exe isn't made.
    let silenced = if flow { crate::bounds::silence(this, function) } else { None };
    let native_began = std::time::Instant::now();
    let hr = original(this, context, given, result);
    let native = micros(native_began);
    let was_silenced = silenced.is_some();
    if let Some(silenced) = silenced {
        crate::bounds::restore(silenced);
    }
    let mut told = false;
    if hr.is_ok() && flow {
        let ours_began = std::time::Instant::now();
        if !result.is_null() {
            *result = final_size;
        }
        // Then the taskbar is told where the buttons went, or its menus and
        // thumbnails would open where the native layout had put them.
        logged("arranging", || {
            let (items, placed) = crate::flow::arrange(context, repeater, final_size);
            let tell_began = std::time::Instant::now();
            told = crate::bounds::tell(this, function, items, &placed);
            LAST_TELL_MICROS.store(micros(tell_began), Ordering::Relaxed);
        });
        let ours = micros(ours_began);
        let scan = crate::flow::LAST_SCAN_MICROS.load(Ordering::Relaxed);
        let tell = LAST_TELL_MICROS.load(Ordering::Relaxed);
        let timed = crate::lock(&TIMING).add(room, native, scan, tell, ours);
        if let Some(timed) = timed {
            crate::log_info!(
                "timing: the last {TIMED} arrangements of the bar took on average {} us making room, {} us in the native layout and {} us placing the buttons, {} us of it reading the bar and {} us telling the taskbar where they went (slowest {} us)",
                timed.room,
                timed.native,
                timed.ours,
                timed.scan,
                timed.tell,
                timed.worst
            );
        }
    }
    // Whatever went wrong after a silenced arrangement, the taskbar still
    // hears of it, with the native places.
    if was_silenced && !told {
        crate::bounds::raise(this, function);
    }
    ARRANGES.fetch_add(1, Ordering::Relaxed);
    let (n, level) = log_level(&ARRANGE_LOGS, 4);
    if level > 0 {
        let pass = Pass { asked: final_size, given, returned: seen(result), n, hr };
        logged("arrange", || log_arrange(context, &pass, level == 2, repeater));
    }
    hr
}

/// What an override came back with, or nothing when it was given nowhere to write.
unsafe fn seen(result: *const Size) -> Size {
    if result.is_null() { Size::default() } else { *result }
}

/// What `f` came back with; on a panic, `fallback` and a line in the log.
/// Whatever runs before the original override must come back with a size.
fn kept_or<T>(what: &str, fallback: T, f: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => value,
        Err(_) => {
            log_once(&LOG_PANICS, &format!("layout: {what} panicked"));
            fallback
        }
    }
}

/// What one layout pass looked like to a hook.
struct Pass {
    /// The size XAML asked for the bar.
    asked: Size,
    /// The size the native layout was given: the bar with room (see `flow::room`), or `asked`.
    given: Size,
    /// What the override came back with.
    returned: Size,
    n: u32,
    hr: windows_core::HRESULT,
}

fn size_text(size: Size) -> String {
    format!("({},{})", trim(size.Width), trim(size.Height))
}

/// A size's extent as it is written: a whole number without the decimals, and
/// infinity by name.
fn trim(extent: f32) -> String {
    if extent.is_finite() && (extent - extent.round()).abs() < 0.05 {
        format!("{:.0}", extent)
    } else {
        format!("{extent}")
    }
}

/// What the layout's context says: how many items the repeater has, and the
/// rect it is realizing for.
unsafe fn items_and_window(context: *mut c_void) -> (i32, Rect) {
    let mut items = 0i32;
    let mut realization = Rect::default();
    if let Some(layout_context) = borrowed::<IVirtualizingLayoutContext>(&context) {
        let _ = layout_context.ItemCount(&mut items);
        let _ = layout_context.RealizationRect(&mut realization);
    }
    (items, realization)
}

unsafe fn log_measure(context: *mut c_void, pass: &Pass) {
    let (items, _) = items_and_window(context);
    crate::log_info!(
        "measure #{}: items={items} available={} given={} returned={} hr={:?} thread={}",
        pass.n,
        size_text(pass.asked),
        size_text(pass.given),
        size_text(pass.returned),
        pass.hr,
        GetCurrentThreadId()
    );
}

unsafe fn log_arrange(context: *mut c_void, pass: &Pass, full: bool, repeater: KeptRef) {
    let (items, r) = items_and_window(context);
    let mut text = format!(
        "arrange #{}: items={items} final={} given={} returned={} realization=({},{},{},{}) hr={:?} thread={}",
        pass.n,
        size_text(pass.asked),
        size_text(pass.given),
        size_text(pass.returned),
        trim(r.X),
        trim(r.Y),
        trim(r.Width),
        trim(r.Height),
        pass.hr,
        GetCurrentThreadId()
    );

    // Only what is realized already is read: asking the context for an element
    // from in here would realize one, in the middle of a layout pass.
    if full && items > 0 {
        if let Some(repeater) = repeater.get::<IDependencyObject>() {
            let count = children_count(repeater);
            text.push_str(&format!(" children={count}"));
            for index in 0..count.min(90) {
                if let Some(child) = child(repeater, index) {
                    text.push_str(&format!("\n      [{index:>3}] {}", crate::probe::describe(&child)));
                }
            }
        }
    }
    crate::log_info!("{text}");
}

/// How long the arrangements of the bar take, by part: the room it is told
/// it has, the native layout, and the mod's own placing (with the bounds it
/// tells the taskbar). Every `TIMED` of them, the averages and the slowest of
/// the mod's own go in the log.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Timing {
    count: u64,
    room: u64,
    native: u64,
    scan: u64,
    tell: u64,
    ours: u64,
    worst: u64,
}

/// What `Timing` says, in microseconds: averages of the room, the native
/// layout and the mod's placing, and the slowest placing.
#[derive(Debug, PartialEq)]
pub(crate) struct Timed {
    pub room: u64,
    pub native: u64,
    pub scan: u64,
    pub tell: u64,
    pub ours: u64,
    pub worst: u64,
}

const TIMED: u64 = 200;

impl Timing {
    /// One arrangement more, its parts in microseconds (`scan`, reading the
    /// bar, and `tell`, telling the taskbar the bounds, are part of `ours`):
    /// every `TIMED`, what they came to, and a fresh count.
    pub(crate) fn add(&mut self, room: u64, native: u64, scan: u64, tell: u64, ours: u64) -> Option<Timed> {
        self.count += 1;
        self.room += room;
        self.native += native;
        self.scan += scan;
        self.tell += tell;
        self.ours += ours;
        self.worst = self.worst.max(ours);
        if self.count < TIMED {
            return None;
        }
        let timed = Timed {
            room: self.room / self.count,
            native: self.native / self.count,
            scan: self.scan / self.count,
            tell: self.tell / self.count,
            ours: self.ours / self.count,
            worst: self.worst,
        };
        *self = Self::default();
        Some(timed)
    }
}

/// How long the last arrangement took telling the taskbar the bounds.
static LAST_TELL_MICROS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The bar's arrangements, timed (see `Timing`).
static TIMING: Mutex<Timing> = Mutex::new(Timing { count: 0, room: 0, native: 0, scan: 0, tell: 0, ours: 0, worst: 0 });

/// Microseconds since `from`.
fn micros(from: std::time::Instant) -> u64 {
    from.elapsed().as_micros().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrangements_are_timed_by_the_two_hundred() {
        let mut timing = Timing::default();
        for n in 1..TIMED {
            assert_eq!(timing.add(10, 2000, 50, 20, 100 + n % 2 * 100), None);
        }
        let timed = timing.add(10, 2000, 50, 20, 5000).expect("the two hundredth");
        assert_eq!((timed.scan, timed.tell), (50, 20));
        assert_eq!(timed.room, 10);
        assert_eq!(timed.native, 2000);
        assert_eq!(timed.ours, (99 * 100 + 100 * 200 + 5000) / 200, "the average");
        assert_eq!(timed.worst, 5000);
        assert_eq!(timing, Timing::default(), "counted from nothing again");
    }
    use windows::Win32::Foundation::S_OK;
    use windows_core::HRESULT;
    use std::sync::atomic::AtomicUsize;

    /// The tests share `PATCHED` and the counters: one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// A stand-in for the layout instance: just the word that holds its vtable
    /// pointer, and the vtable itself.
    struct Fake {
        instance: Box<usize>,
        vtable: Box<[usize; VT_SLOTS]>,
    }

    fn measure_calls() -> u32 {
        MEASURES.load(Ordering::Relaxed)
    }

    fn arrange_calls() -> u32 {
        ARRANGES.load(Ordering::Relaxed)
    }

    unsafe extern "system" fn measure(_this: *mut c_void, _context: *mut c_void, available: Size, result: *mut Size) -> HRESULT {
        *result = Size { Width: available.Width / 2.0, Height: available.Height / 2.0 };
        S_OK
    }

    unsafe extern "system" fn arrange(_this: *mut c_void, _context: *mut c_void, final_size: Size, result: *mut Size) -> HRESULT {
        *result = final_size;
        S_OK
    }

    unsafe extern "system" fn untouched() -> HRESULT {
        S_OK
    }

    impl Fake {
        /// An instance with a plausible `IVirtualizingLayoutOverrides` vtable.
        fn new() -> Self {
            let mut vtable: Box<[usize; VT_SLOTS]> = Box::new([untouched as *const () as usize; VT_SLOTS]);
            vtable[VT_SLOT_MEASURE] = measure as *const () as usize;
            vtable[VT_SLOT_ARRANGE] = arrange as *const () as usize;
            let vtable_address = vtable.as_ptr() as usize;
            Fake { instance: Box::new(vtable_address), vtable }
        }

        fn key(&self) -> usize {
            self.instance.as_ref() as *const usize as usize
        }

        fn vtable_now(&self) -> usize {
            unsafe { *(self.key() as *const usize) }
        }

        /// Calls the override at `slot` the way XAML does: through the
        /// instance's vtable, with a size passed by value.
        fn call(&self, slot: usize, size: Size) -> (HRESULT, Size) {
            let function: MeasureOverrideFn =
                unsafe { std::mem::transmute(*((self.vtable_now() as *const usize).add(slot))) };
            let mut result = Size::default();
            let hr = unsafe { function(self.key() as *mut c_void, std::ptr::null_mut(), size, &mut result) };
            (hr, result)
        }
    }

    const SIZE: Size = Size { Width: 40.0, Height: 56.0 };
    const HALF: (f32, f32) = (20.0, 28.0);

    /// Nothing hooked and no flags: each test starts clean, whatever the ones
    /// before left behind.
    fn reset() {
        *crate::lock(&PATCHED) = None;
        clear_flag(FLAG_LAYOUT_HOOKED);
    }

    fn any_hooked() -> bool {
        crate::watcher::FLAGS.load(Ordering::SeqCst) & FLAG_LAYOUT_HOOKED != 0
    }

    #[test]
    fn hooked_overrides_reach_the_original_and_come_back() {
        let _serial = crate::lock(&SERIAL);
        reset();
        let (measures_before, arranges_before) = (measure_calls(), arrange_calls());
        let fake = Fake::new();
        let original_vtable = fake.vtable.as_ptr() as usize;
        assert_eq!(fake.vtable_now(), original_vtable);

        // Through the hook: same calls, same results, and the hook noticed.
        assert!(matches!(
            unsafe { patch(fake.key(), fake.vtable.as_ptr(), "Fake", KeptRef::default(), KeptRef::default(), false) },
            Attach::Hooked(key) if key == fake.key()
        ));
        assert_ne!(fake.vtable_now(), original_vtable);
        assert_eq!(fake.vtable_now() % 8, 0, "an unaligned vtable pointer would be read torn");
        assert!(any_hooked());

        let (hr, returned) = fake.call(VT_SLOT_MEASURE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), HALF);
        let (hr, returned) = fake.call(VT_SLOT_ARRANGE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), (SIZE.Width, SIZE.Height));
        assert_eq!(measure_calls(), measures_before + 1);
        assert_eq!(arrange_calls(), arranges_before + 1);

        // The other slots are the originals.
        for slot in (0..VT_SLOTS).filter(|slot| *slot != VT_SLOT_MEASURE && *slot != VT_SLOT_ARRANGE) {
            assert_eq!(unsafe { *((fake.vtable_now() as *const usize).add(slot)) }, untouched as *const () as usize);
        }

        restore_all();
        assert_eq!(fake.vtable_now(), original_vtable);
        assert!(!any_hooked());
        let (hr, returned) = fake.call(VT_SLOT_MEASURE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), HALF);
        assert_eq!(measure_calls(), measures_before + 1, "no longer through the hook");

        // A call that had the replacement's address when the vtable was put
        // back still ends up in a hook: it must find the original, or fail
        // where XAML turns a failure into a crash.
        let mut late = Size::default();
        let hr = unsafe { arrange_hook(fake.key() as *mut c_void, std::ptr::null_mut(), SIZE, &mut late) };
        assert_eq!(hr, S_OK);
        assert_eq!((late.Width, late.Height), (SIZE.Width, SIZE.Height));
    }

    #[test]
    fn a_detached_layout_gets_its_vtable_back() {
        let _serial = crate::lock(&SERIAL);
        reset();
        let fake = Fake::new();
        let original_vtable = fake.vtable.as_ptr() as usize;
        unsafe { patch(fake.key(), fake.vtable.as_ptr(), "Fake", KeptRef::default(), KeptRef::default(), false) };
        detach(fake.key());
        assert_eq!(fake.vtable_now(), original_vtable);
        assert!(!any_active());
        assert!(!any_hooked());
        let (hr, returned) = fake.call(VT_SLOT_ARRANGE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), (SIZE.Width, SIZE.Height));
    }

    /// XAML calls the override with whatever pointer it holds: should that be
    /// one the mod's table doesn't know, the replacement vtable itself says
    /// where the original is.
    #[test]
    fn a_hook_finds_the_original_in_its_own_vtable() {
        let _serial = crate::lock(&SERIAL);
        reset();
        let fake = Fake::new();
        let original_vtable = fake.vtable.as_ptr() as usize;
        unsafe { patch(fake.key(), fake.vtable.as_ptr(), "Fake", KeptRef::default(), KeptRef::default(), false) };
        let replacement = fake.vtable_now();
        crate::lock(&PATCHED).as_mut().map(|map| map.remove(&fake.key()));

        let (hr, returned) = fake.call(VT_SLOT_MEASURE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), HALF);
        let (hr, returned) = fake.call(VT_SLOT_ARRANGE, SIZE);
        assert_eq!(hr, S_OK);
        assert_eq!((returned.Width, returned.Height), (SIZE.Width, SIZE.Height));

        // Nothing knows the instance any more, so nothing can put its vtable
        // back: the word still holds the replacement.
        assert_eq!(fake.vtable_now(), replacement);
        unsafe { *(fake.key() as *mut usize) = original_vtable };
    }

    /// What the stand-in saw as its third argument, as raw bits.
    static THIRD_ARGUMENT: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn third_argument(_this: *mut c_void, _context: *mut c_void, bits: usize, _result: *mut Size) -> HRESULT {
        THIRD_ARGUMENT.store(bits, Ordering::SeqCst);
        S_OK
    }

    /// Microsoft's thunks for the overrides read the size from `r8` (seen in
    /// Taskbar.View.dll: `movq xmm6, r8`): a struct of two floats travels in a
    /// general-purpose register. Rust must put it there too, or the hooks
    /// would read the result pointer from the size.
    #[test]
    fn a_size_travels_in_the_third_integer_register() {
        let function: MeasureOverrideFn = unsafe { std::mem::transmute(third_argument as *const ()) };
        let _ = unsafe { function(std::ptr::null_mut(), std::ptr::null_mut(), SIZE, std::ptr::null_mut()) };
        let expected = (SIZE.Width.to_bits() as usize) | ((SIZE.Height.to_bits() as usize) << 32);
        assert_eq!(THIRD_ARGUMENT.load(Ordering::SeqCst), expected);
    }

    #[test]
    fn the_hooks_refuse_an_instance_they_dont_know() {
        let _serial = crate::lock(&SERIAL);
        reset();
        let unknown = std::ptr::NonNull::<usize>::dangling().as_ptr().cast();
        let no_context = std::ptr::null_mut();
        let no_result: *mut Size = std::ptr::null_mut();
        let (measures_before, arranges_before) = (measure_calls(), arrange_calls());
        unsafe {
            assert!(measure_hook(unknown, no_context, SIZE, no_result).is_err());
            assert!(arrange_hook(unknown, no_context, SIZE, no_result).is_err());
        }
        assert_eq!((measure_calls(), arrange_calls()), (measures_before, arranges_before));
    }
}
