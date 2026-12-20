//! The XAML diagnostics hookup: the callback objects that report every
//! element added to or removed from any XAML tree in the process.
//!
//! A process has one diagnostics connection per XAML core, and explorer has
//! several. Each core signals its tree changes to the diagnostics launched in
//! it last, and a connection's diagnostics only resolves the handles of its
//! own core. The taskbar's is the first connection (the oldest core), and
//! that is the one watched: see `set_site`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::{E_POINTER, FreeLibrary, S_OK};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows_core::{implement, Interface, IInspectable, IUnknown, PCWSTR};

use crate::kept::KeptRef;
use crate::xamlom::{
    bstr_to_string, InstanceHandle, IVisualTreeService3, IVisualTreeServiceCallback2,
    IVisualTreeServiceCallback2_Impl, IVisualTreeServiceCallback_Impl, IXamlDiagnostics,
    IXamlDiagnosticsTestHooks, ParentChildRelation, VISUAL_MUTATION_ADD, VisualElement,
};

/// Status bits reported by the `TaskbaarStatus` export.
pub const FLAG_STARTED: u32 = 1 << 0;
pub const FLAG_SITE: u32 = 1 << 1;
pub const FLAG_ADVISED: u32 = 1 << 2;
pub const FLAG_REPEATER: u32 = 1 << 3;
pub const FLAG_LAYOUT_HOOKED: u32 = 1 << 4;
pub const FLAG_WHEEL_HOOKED: u32 = 1 << 5;
pub const FLAG_FLOW: u32 = 1 << 6;

const FLAGS_MASK_ALL: u32 =
    FLAG_SITE | FLAG_ADVISED | FLAG_REPEATER | FLAG_LAYOUT_HOOKED | FLAG_WHEEL_HOOKED | FLAG_FLOW;

pub static FLAGS: AtomicU32 = AtomicU32::new(0);

/// How many sites XAML has handed over so far (see `set_site`).
static SITES: AtomicU32 = AtomicU32::new(0);

pub fn sites_seen() -> u32 {
    SITES.load(Ordering::SeqCst)
}

pub fn set_flag(flag: u32) {
    FLAGS.fetch_or(flag, Ordering::SeqCst);
}

pub fn clear_flag(flag: u32) {
    FLAGS.fetch_and(!flag, Ordering::SeqCst);
}

/// The diagnostics of one connection, and the callback advised on it. Plain
/// addresses, all kept by the mod (see `kept`).
#[derive(Clone, Copy)]
pub struct Watcher {
    /// The `IUnknown` XAML handed over in `SetSite`: the connection's identity.
    pub site: usize,
    pub callback: KeptRef,
    pub diag: KeptRef,
    pub hooks: KeptRef,
}

/// The watcher (at most one, see `set_site`). Only ever held for a moment:
/// retiring a watcher calls into XAML, which may come back here.
static WATCHERS: Mutex<Vec<Watcher>> = Mutex::new(Vec::new());

/// The diagnostics of the connections that aren't watched, kept alive for as
/// long as the watched one. XAML makes the TAP's site their only owner: once
/// nothing holds a diagnostics it is destroyed, and its destructor throws away
/// the object cache the diagnostics of a process share and switches the
/// signalling of tree changes off. The watcher that is left can't resolve a
/// single handle after that.
static OTHER_SITES: Mutex<Vec<KeptRef>> = Mutex::new(Vec::new());

fn watchers() -> Vec<Watcher> {
    crate::lock(&WATCHERS).clone()
}

/// Takes every watcher out. The lock is let go before the caller gets them:
/// nothing may hold it while XAML is called (see `retire`).
fn take_all() -> Vec<Watcher> {
    std::mem::take(&mut *crate::lock(&WATCHERS))
}

/// How many tree changes of each distinct type still get logged. Element types
/// repeat a lot (every hover adds and removes a few); only the first ones are
/// interesting.
const LOG_PER_TYPE: u32 = 4;
static TYPE_COUNTS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

fn should_log(kind: &str, type_name: &str) -> bool {
    let mut counts = crate::lock(&TYPE_COUNTS);
    let counts = counts.get_or_insert_with(HashMap::new);
    let key = format!("{kind} {type_name}");
    let count = counts.entry(key).or_insert(0);
    *count += 1;
    *count <= LOG_PER_TYPE
}

fn is_taskbar_related(type_name: &str) -> bool {
    type_name.starts_with("Taskbar.")
        || type_name.starts_with("SystemTray.")
        || type_name.starts_with("SearchUx.")
        || type_name.contains("ItemsRepeater")
}

/// The module this code lives in, without changing its reference count.
pub fn module_handle() -> windows::Win32::Foundation::HMODULE {
    let mut module = windows::Win32::Foundation::HMODULE::default();
    let address = (module_handle as *const () as usize) as *const u16;
    unsafe {
        let _ = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows_core::PCWSTR(address),
            &mut module,
        );
    }
    module
}

/// `IObjectWithSite::SetSite` on a TAP: XAML hands over the diagnostics of a
/// connection. `had` is the site that TAP was given before, 0 if none: a null
/// site takes that one away.
pub fn set_site(had: usize, site: *mut c_void) -> windows_core::HRESULT {
    let thread = unsafe { GetCurrentThreadId() };
    crate::log_info!("watcher: SetSite(site 0x{:x}) on thread {thread}", site as usize);

    if site.is_null() {
        // Only if it was the one being watched: the other connections' sites
        // come and go without touching it.
        let watched = watchers().first().is_some_and(|watcher| watcher.site == had);
        if watched {
            let watcher = take_all().into_iter().find(|watcher| watcher.site == had);
            if let Some(watcher) = watcher {
                retire(watcher);
            }
            if watchers().is_empty() {
                clear_flag(FLAGS_MASK_ALL);
            }
        }
        crate::log_info!("watcher: site cleared (watched: {watched})");
        return S_OK;
    }
    SITES.fetch_add(1, Ordering::SeqCst);

    // InitializeXamlDiagnosticsEx took a reference to this module for this
    // launch; give it back so the module can be unloaded later.
    unsafe {
        let _ = FreeLibrary(module_handle());
    }

    // Borrowed for the duration of the call.
    let Some(unknown) = crate::kept::borrowed::<IUnknown>(&site) else {
        return E_POINTER;
    };
    let diag: IXamlDiagnostics = match unknown.cast() {
        Ok(diag) => diag,
        Err(err) => {
            crate::log_error!("watcher: site is not IXamlDiagnostics: {err:?}");
            return err.code();
        }
    };

    // The first connection is watched for as long as the process run goes on.
    // The diagnostics of a later one belong to another XAML core: advised,
    // they'd report the first core's trees with handles they can't resolve,
    // and would take the place of the watcher that works. Not watched, but
    // kept (see `OTHER_SITES`).
    if !watchers().is_empty() {
        crate::lock(&OTHER_SITES).push(KeptRef::keep(diag));
        crate::log_info!("watcher: the site of another connection: not watched, kept alive");
        return S_OK;
    }
    let hooks = match diag.cast::<IXamlDiagnosticsTestHooks>() {
        Ok(hooks) => KeptRef::keep(hooks),
        Err(err) => {
            crate::log_warn!("watcher: IXamlDiagnosticsTestHooks unavailable, elements will be pinned: {err:?}");
            KeptRef::default()
        }
    };

    let watcher = Watcher {
        site: site as usize,
        callback: KeptRef::default(),
        diag: KeptRef::keep(diag.clone()),
        hooks,
    };
    let callback: IVisualTreeServiceCallback2 =
        TreeWatcher { diag: KeptRef::keep(diag.clone()), hooks }.into();
    let watcher = Watcher { callback: KeptRef::keep(callback), ..watcher };
    crate::lock(&WATCHERS).push(watcher);
    set_flag(FLAG_SITE);
    crate::log_info!(
        "watcher: site set (0x{:x}, {} watcher(s))",
        site as usize,
        watchers().len()
    );

    // Calling AdviseVisualTreeChange from the current thread can hang in
    // Advising::RunOnUIThread; a fresh thread avoids it.
    std::thread::spawn(move || advise(watcher));
    S_OK
}

/// How long a site waits before its tree changes are advised: never from
/// inside XAML's own `SetSite` call.
const ADVISE_DELAY: Duration = Duration::from_millis(250);

/// Watchers being advised right now. `retire` lets them finish first: to
/// unadvise in the middle of one would leave it advised with nothing behind it.
static ADVISING: AtomicU32 = AtomicU32::new(0);

/// Advises the tree changes of the site that is still current. Runs on a
/// thread of the mod's own.
fn advise(watcher: Watcher) {
    // XAML calls made here need COM on this thread.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    std::thread::sleep(ADVISE_DELAY);
    let advised = if claim(watcher.site) {
        let advised = advise_now(watcher);
        ADVISING.fetch_sub(1, Ordering::SeqCst);
        advised
    } else {
        // Replaced before it started, and its references were let go there.
        false
    };
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    // No use keeping a watcher nothing is reported from.
    if !advised && take(watcher.site) {
        crate::log_error!("watcher: 0x{:x}: no tree changes are being reported from it", watcher.site);
        retire(watcher);
        if watchers().is_empty() {
            clear_flag(FLAG_ADVISED | FLAG_SITE);
        }
    }
}

/// Takes the watcher of `site` out, if it is still there.
fn take(site: usize) -> bool {
    let mut watchers = crate::lock(&WATCHERS);
    let before = watchers.len();
    watchers.retain(|watcher| watcher.site != site);
    watchers.len() != before
}

/// Marks the watcher of `site` as being advised, if it is still current.
fn claim(site: usize) -> bool {
    let watchers = crate::lock(&WATCHERS);
    if watchers.iter().any(|watcher| watcher.site == site) {
        ADVISING.fetch_add(1, Ordering::SeqCst);
        true
    } else {
        false
    }
}

/// The work of `advise`: true when the tree changes are being reported.
fn advise_now(watcher: Watcher) -> bool {
    let (Some(diag), Some(callback)) = (
        watcher.diag.get::<IXamlDiagnostics>(),
        watcher.callback.get::<IVisualTreeServiceCallback2>(),
    ) else {
        return false;
    };
    let service: IVisualTreeService3 = match diag.cast() {
        Ok(service) => service,
        Err(err) => {
            crate::log_error!("watcher: no IVisualTreeService3: {err:?}");
            return false;
        }
    };
    let hr = crate::compdiag::while_faking(|| unsafe { service.AdviseVisualTreeChange(callback.as_raw()) });
    if hr.is_err() {
        crate::log_error!("watcher: 0x{:x}: AdviseVisualTreeChange failed: {hr:?}", watcher.site);
        return false;
    }
    set_flag(FLAG_ADVISED);
    crate::log_info!("watcher: 0x{:x}: advising visual tree changes", watcher.site);
    true
}

/// Unadvises a watcher and gives its references back. The watcher is no
/// longer among the current ones when this runs.
fn retire(watcher: Watcher) {
    wait_for(&ADVISING);
    unadvise(&watcher);
    // A callback that started before may still be running on a XAML thread,
    // using the objects released below.
    if !wait_for(&IN_FLIGHT) {
        // Keep the objects rather than pull them from under a callback.
        crate::log_error!("watcher: 0x{:x}: a tree change is still being reported; keeping its objects", watcher.site);
        return;
    }
    unsafe {
        watcher.callback.release::<IVisualTreeServiceCallback2>();
        watcher.hooks.release::<IXamlDiagnosticsTestHooks>();
        // The callback object kept a reference of its own to the diagnostics,
        // which nothing else lets go: the second release is that one.
        watcher.diag.release::<IXamlDiagnostics>();
        watcher.diag.release::<IXamlDiagnostics>();
    }
}

/// Waits (up to a couple of seconds) for the count to reach zero; false if
/// it never did.
fn wait_for(count: &AtomicU32) -> bool {
    let mut waited = 0;
    while count.load(Ordering::SeqCst) != 0 && waited < 2000 {
        std::thread::sleep(Duration::from_millis(1));
        waited += 1;
    }
    waited < 2000
}

fn unadvise(watcher: &Watcher) {
    let (Some(diag), Some(callback)) = (
        watcher.diag.get::<IXamlDiagnostics>(),
        watcher.callback.get::<IVisualTreeServiceCallback2>(),
    ) else {
        return;
    };
    let Ok(service) = diag.cast::<IVisualTreeService3>() else {
        return;
    };
    let hr = unsafe { service.UnadviseVisualTreeChange(callback.as_raw()) };
    crate::log_info!("watcher: 0x{:x}: UnadviseVisualTreeChange -> {hr:?}", watcher.site);
}

/// Stops every watcher for good (the mod is being ejected, or backing off).
pub fn shutdown() {
    for watcher in take_all() {
        retire(watcher);
    }
    // The same for the other connections' diagnostics, in the same state of mind:
    // nothing will be attached here again.
    for site in std::mem::take(&mut *crate::lock(&OTHER_SITES)) {
        unsafe {
            site.release::<IXamlDiagnostics>();
        }
    }
}

#[implement(IVisualTreeServiceCallback2)]
struct TreeWatcher {
    diag: KeptRef,
    /// The hooks of the same diagnostics object.
    hooks: KeptRef,
}

impl IVisualTreeServiceCallback_Impl for TreeWatcher_Impl {
    unsafe fn OnVisualTreeChange(
        &self,
        relation: *const ParentChildRelation,
        element: *const VisualElement,
        mutation_type: i32,
    ) -> windows_core::HRESULT {
        let _in_flight = InFlight::enter();
        if relation.is_null() || element.is_null() {
            return E_POINTER;
        }
        crate::guard_xaml(AssertUnwindSafe(|| self.on_change(&*relation, &*element, mutation_type)))
    }
}

impl IVisualTreeServiceCallback2_Impl for TreeWatcher_Impl {
    unsafe fn OnElementStateChanged(
        &self,
        _element: InstanceHandle,
        _element_state: i32,
        _context: PCWSTR,
    ) -> windows_core::HRESULT {
        S_OK
    }
}

static UNRESOLVED: AtomicU32 = AtomicU32::new(0);
static CHANGES: AtomicU32 = AtomicU32::new(0);

/// Tree changes being reported right now, on any thread. `retire` waits for
/// them before letting go of what a callback uses.
static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);

/// Counts a running tree change for as long as it lives.
struct InFlight;

impl InFlight {
    fn enter() -> InFlight {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        InFlight
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TreeWatcher {
    /// The hooks of this connection, with a reference of their own.
    fn hooks(&self) -> Option<crate::release::Hooks> {
        crate::release::Hooks::keep(self.hooks)
    }

    /// Called on a XAML UI thread for every element added or removed.
    ///
    /// Always returns success: an error would stop the notifications.
    unsafe fn on_change(&self, relation: &ParentChildRelation, element: &VisualElement, mutation_type: i32) -> windows_core::HRESULT {
        CHANGES.fetch_add(1, Ordering::Relaxed);
        let dry_run = crate::host::is_dry_run();
        let type_name = bstr_to_string(element.type_name);
        // For real only the taskbar matters, and other trees aren't even
        // resolved; in a dry run everything is looked at.
        if !dry_run && !is_taskbar_related(&type_name) {
            return S_OK;
        }
        let name = bstr_to_string(element.name);
        let thread_id = GetCurrentThreadId();

        if mutation_type != VISUAL_MUTATION_ADD {
            if should_log("remove", &type_name) {
                crate::log_info!(
                    "tree - {}#{} handle=0x{:x} parent=0x{:x}",
                    type_name, name, element.handle, relation.parent
                );
            }
            crate::taskbar::on_element_removed(element.handle, thread_id);
            // Arrives from inside a tree walk still visiting the subtree, so the
            // release is delayed (see `release`).
            crate::release::queue(element.handle, self.hooks());
            return S_OK;
        }

        if should_log("add", &type_name) {
            crate::log_info!(
                "tree + {}#{} handle=0x{:x} parent=0x{:x} index={}",
                type_name, name, element.handle, relation.parent, relation.child_index
            );
        }

        let Some(diag) = self.diag.get::<IXamlDiagnostics>() else {
            return S_OK;
        };
        let mut raw = std::ptr::null_mut();
        let hr = diag.GetIInspectableFromHandle(element.handle, &mut raw);
        if hr.is_err() || raw.is_null() {
            if UNRESOLVED.fetch_add(1, Ordering::Relaxed) < 5 {
                crate::log_warn!("watcher: GetIInspectableFromHandle(0x{:x}) failed: {hr:?}", element.handle);
            }
            return S_OK;
        }
        // Owned: released below, before the handle is given back.
        let inspectable = IInspectable::from_raw(raw);

        let report = crate::taskbar::Report {
            diag,
            handle: element.handle,
            parent: relation.parent,
            thread_id,
        };
        let held = crate::taskbar::on_element_added(&report, &inspectable, &type_name, &name);
        drop(inspectable);

        // Each queue call takes a reference of its own to the hooks.
        if !held.element && !crate::taskbar::is_held(element.handle) {
            crate::release::queue(element.handle, self.hooks());
        }
        // Reporting an element recreates the runtime object of its parent,
        // which is why the parent is released too: unless the mod keeps it.
        if !held.parent && !crate::taskbar::is_held(relation.parent) {
            crate::release::queue(relation.parent, self.hooks());
        }
        S_OK
    }
}
