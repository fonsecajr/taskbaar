//! Finds the taskbar's item repeater and keeps what each XAML UI thread has
//! shown us.
//!
//! In current Windows 11 builds the taskbar is an `ItemsRepeater` named
//! `TaskbarFrameRepeater` whose children are the Start button, every
//! `Taskbar.TaskListButton`, the overflow button and the tray frame, all
//! arranged by one `TaskbarCollapsibleLayout`.
//!
//! The diagnostics only report changes: an element that was already in the
//! tree when the mod arrived shows up once something below it is added. So
//! the repeater is found either when it is added itself (explorer starting
//! with the mod already in place) or by walking up from a task button that
//! appears later (a window being opened).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use windows_core::{Interface, IInspectable};

use crate::kept::KeptRef;
use crate::watcher::{clear_flag, set_flag, FLAG_REPEATER};
use crate::xaml::{self, dependency_object, IDependencyObject};
use crate::xamlom::{InstanceHandle, IXamlDiagnostics};

pub const REPEATER_NAME: &str = "TaskbarFrameRepeater";
pub const BUTTON_TYPE: &str = "Taskbar.TaskListButton";
/// The Start button, the first item of the repeater.
pub const START_TYPE: &str = "Taskbar.ExperienceToggleButton";
/// What the bar keeps at its far end, after the buttons: the tray.
pub const TRAY_TYPE: &str = "Taskbar.TaskbarExtensionElement";
/// The "..." button the taskbar shows when its buttons don't all fit.
pub const OVERFLOW_TYPE: &str = "Taskbar.OverflowToggleButton";

/// How many repeaters a dry run hooks (observe only) per process.
const DRY_RUN_HOOKS: u32 = 3;

/// A repeater the mod follows.
struct Repeater {
    /// Held, so that it outlives its tree until its removal is reported.
    element: KeptRef,
    /// Its diagnostics handle, kept registered for the same reason: a removal
    /// is reported only while the diagnostics hold the element.
    handle: InstanceHandle,
    /// The taskbar's own: the one the mod is for.
    target: bool,
    /// Its entry in `layout::PATCHED`, when its layout is hooked.
    hooked: Option<usize>,
    /// No more looks at its layout: hooked, or refused for good.
    done: bool,
}

#[derive(Default)]
struct ThreadState {
    repeaters: Vec<Repeater>,
    /// Elements dumped so far on this thread (dry runs).
    dumped: usize,
    button_dumped: bool,
}

static THREADS: Mutex<Option<HashMap<u32, ThreadState>>> = Mutex::new(None);
static DRY_RUNS: AtomicU32 = AtomicU32::new(0);

/// What the callback knows about the element it reports.
pub struct Report<'a> {
    pub diag: &'a IXamlDiagnostics,
    /// The element's own diagnostics handle.
    pub handle: InstanceHandle,
    /// The handle of its parent, as reported.
    pub parent: InstanceHandle,
    pub thread_id: u32,
}

/// What the mod keeps after an element was reported. A handle it keeps must
/// not be released back to the diagnostics, or the removal goes unreported.
#[derive(Default)]
pub struct Held {
    pub element: bool,
    pub parent: bool,
}

fn is_repeater(element: &IDependencyObject) -> bool {
    xaml::name(element).is_some_and(|name| name == REPEATER_NAME)
}

/// Walks up from a taskbar button to the repeater that owns it.
fn ancestor_repeater(inspectable: &IInspectable) -> Option<IDependencyObject> {
    let mut current = dependency_object(inspectable)?;
    for _ in 0..12 {
        let parent = xaml::parent(&current)?;
        if is_repeater(&parent) {
            return Some(parent);
        }
        current = parent;
    }
    None
}

/// The diagnostics handle of an element the mod is about to keep: asking
/// makes the diagnostics hold it, which is what gets its removal reported.
fn handle_of(diag: &IXamlDiagnostics, element: &IDependencyObject) -> InstanceHandle {
    let mut handle = 0;
    let hr = unsafe { diag.GetHandleFromIInspectable(element.as_raw(), &mut handle) };
    if hr.is_err() || handle == 0 {
        return 0;
    }
    handle
}

fn same_element(kept: KeptRef, element: &IDependencyObject) -> bool {
    kept.get::<IDependencyObject>().is_some_and(|kept| kept.as_raw() == element.as_raw())
}

/// Called on a XAML UI thread for every added element.
pub fn on_element_added(report: &Report, inspectable: &IInspectable, type_name: &str, name: &str) -> Held {
    let dry_run = crate::host::is_dry_run();
    let mut held = Held::default();

    let mut look_at: Vec<(KeptRef, bool, bool)> = Vec::new();
    {
        let mut threads = crate::lock(&THREADS);
        let map = threads.get_or_insert_with(HashMap::new);
        let state = map.entry(report.thread_id).or_default();

        if name == REPEATER_NAME || (dry_run && type_name.contains("ItemsRepeater")) {
            if let Some(element) = dependency_object(inspectable) {
                if !state.repeaters.iter().any(|r| same_element(r.element, &element)) {
                    let target = name == REPEATER_NAME;
                    // Reported as the child of something: the parent's handle says nothing about this element.
                    let handle = if report.handle != 0 { report.handle } else { handle_of(report.diag, &element) };
                    if handle == 0 {
                        crate::log_warn!("taskbar: no diagnostics handle for {type_name}#{name}; not keeping it");
                    } else {
                        state.repeaters.push(Repeater {
                            element: KeptRef::keep(element.clone()),
                            handle,
                            target,
                            hooked: None,
                            done: false,
                        });
                        held.element = report.handle != 0;
                        if target {
                            set_flag(FLAG_REPEATER);
                            // This thread is the taskbar's: that's where its wheel messages come.
                            crate::input::ensure_hook(report.thread_id);
                            crate::log_info!("taskbar: repeater found on thread {}", report.thread_id);
                        }
                        crate::probe::dump(&element, &format!("{type_name}#{name} on thread {}", report.thread_id), 2, 160);
                    }
                }
            }
        } else if type_name == BUTTON_TYPE {
            if let Some(repeater) = ancestor_repeater(inspectable).filter(|_| !state.repeaters.iter().any(|r| r.target)) {
                let handle = handle_of(report.diag, &repeater);
                if handle == 0 {
                    crate::log_warn!("taskbar: no diagnostics handle for the repeater above a button; not keeping it");
                } else {
                    state.repeaters.push(Repeater {
                        element: KeptRef::keep(repeater.clone()),
                        handle,
                        target: true,
                        hooked: None,
                        done: false,
                    });
                    held.parent = handle == report.parent;
                    set_flag(FLAG_REPEATER);
                    crate::input::ensure_hook(report.thread_id);
                    crate::log_info!("taskbar: repeater found by walking up from a button on thread {}", report.thread_id);
                    crate::probe::dump(&repeater, &format!("repeater on thread {}", report.thread_id), 2, 200);
                }
            }
            if !state.button_dumped {
                state.button_dumped = true;
                if let Some(button) = dependency_object(inspectable) {
                    crate::probe::dump(&button, "task list button", 6, 140);
                }
            }
        } else if dry_run && state.dumped < 5 {
            // A dry run dumps a few elements of any kind: that exercises the
            // tree walking on real XAML before any of it runs in explorer.
            if let Some(element) = dependency_object(inspectable) {
                state.dumped += 1;
                crate::probe::dump(
                    &element,
                    &format!("dry run element #{}: {type_name}#{name}", state.dumped),
                    3,
                    50,
                );
            }
        }

        // Whatever has no verdict on its layout yet gets another look. Only
        // the taskbar's own repeater gets its layout hooked, and not in a
        // probe; a dry run hooks a few to observe them. The buttons are
        // rearranged only on the taskbar's own.
        let hook_dry_run = dry_run && !crate::host::is_probe() && DRY_RUNS.load(Ordering::Relaxed) < DRY_RUN_HOOKS;
        let hook_target = !crate::host::is_probe();
        for repeater in &state.repeaters {
            if !repeater.done {
                look_at.push((
                    repeater.element,
                    (repeater.target && hook_target) || hook_dry_run,
                    repeater.target && hook_target,
                ));
            }
        }
    }

    for (element, hook, flow) in look_at {
        let verdict = match crate::layout::attach(element, hook, flow) {
            crate::layout::Attach::Retry => None,
            crate::layout::Attach::Hooked(key) => {
                if dry_run {
                    DRY_RUNS.fetch_add(1, Ordering::Relaxed);
                }
                Some(key)
            }
            _ => Some(0),
        };
        if let Some(key) = verdict {
            settle(element, key);
        }
        if asked_again(verdict, flow) {
            // On the repeater's own XAML thread, as this whole walk is.
            unsafe { crate::input::arrange_again(element) };
        }
    }
    held
}

/// Whether a repeater whose layout was just looked at is asked to arrange
/// again at once: only one whose layout was hooked for real (`flow`), so that
/// the buttons are the mod's from that moment. The taskbar lays its buttons
/// out only when something changes, and on 20/12/2026 a bar loaded with
/// `inject` stayed as Windows had it until a window opened half a minute later.
fn asked_again(verdict: Option<usize>, flow: bool) -> bool {
    verdict.is_some_and(|key| key != 0) && flow
}

/// Records the verdict on a repeater's layout. `0` means "left alone".
fn settle(element: KeptRef, key: usize) {
    let mut threads = crate::lock(&THREADS);
    let Some(state) = threads.as_mut().and_then(|map| map.values_mut().find(|s| {
        s.repeaters.iter().any(|r| r.element == element)
    })) else {
        return;
    };
    if let Some(repeater) = state.repeaters.iter_mut().find(|r| r.element == element) {
        repeater.done = true;
        repeater.hooked = (key != 0).then_some(key);
    }
}

/// Whether the mod keeps the element of this diagnostics handle.
pub fn is_held(handle: InstanceHandle) -> bool {
    crate::lock(&THREADS)
        .as_ref()
        .is_some_and(|map| map.values().any(|s| s.repeaters.iter().any(|r| r.handle == handle)))
}

/// Called on a XAML UI thread for every removed element.
pub fn on_element_removed(handle: InstanceHandle, thread_id: u32) {
    let (unhook, target) = {
        let mut threads = crate::lock(&THREADS);
        let Some(state) = threads.as_mut().and_then(|map| map.get_mut(&thread_id)) else {
            return;
        };
        let Some(index) = state.repeaters.iter().position(|r| r.handle == handle) else {
            return;
        };
        let repeater = state.repeaters.remove(index);
        let unhook = repeater.hooked;
        let target = repeater.target;
        let element = repeater.element;
        crate::log_info!("taskbar: repeater removed on thread {thread_id} (taskbar's own: {target})");
        // Given back once the tree walk reporting this is over; it is this
        // thread's element, so it is this thread that lets it go.
        crate::release::later(move || unsafe { element.release::<IDependencyObject>() });
        (unhook, target)
    };
    if let Some(key) = unhook {
        crate::layout::detach(key);
    }
    if target {
        clear_flag(FLAG_REPEATER);
    }
}

#[cfg(test)]
mod tests {
    use super::asked_again;

    /// A repeater whose layout was hooked for real arranges again at once, so
    /// that the buttons are the mod's from that moment; one whose layout was
    /// left alone, or hooked only to be watched, is not.
    #[test]
    fn a_repeater_just_hooked_for_real_is_asked_to_arrange_again_at_once() {
        assert!(asked_again(Some(0x16cb2340), true), "hooked for real");
        assert!(!asked_again(Some(0), true), "its layout left alone: nothing of the mod's to lay out");
        assert!(!asked_again(Some(0x16cb2340), false), "hooked only to be watched, in a dry run: the buttons stay Windows'");
        assert!(!asked_again(None, true), "not looked into yet: it comes round again on its own");
    }
}
