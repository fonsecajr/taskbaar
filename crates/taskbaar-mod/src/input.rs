//! Captures the mouse wheel over the taskbar, and two things of the mod's own.
//!
//! The XAML island of the taskbar receives wheel input on its
//! `Windows.UI.Input.InputSite.WindowClass` child window, as `WM_POINTERWHEEL`
//! (and `WM_MOUSEWHEEL` for some mice). That window must not be subclassed:
//! inputsite.dll checks that its window procedure wasn't changed and crashes
//! otherwise. A `WH_GETMESSAGE` hook on the taskbar's UI thread sees every
//! message before it is dispatched and leaves the window alone.
//!
//! The window a wheel message is addressed to is not always the bar's: over a
//! button whose preview is showing, it is the preview's. So where the pointer
//! is over the bar is asked of the bar itself (see `flow`), not of that window.
//!
//! A wheel turned over the buttons moves the window they are seen through.
//!
//! The mod's own asks for another arrangement of the bar are messages on the
//! same thread (see `flow::later`): a timer of the thread's. They are answered
//! here, and turned into nothing before anything else sees them.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicUsize, Ordering};

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetClassNameW, GetMessageW, GetWindowThreadProcessId, HHOOK, MSG,
    MSLLHOOKSTRUCT, PostThreadMessageW, RegisterWindowMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WindowFromPoint, EVENT_SYSTEM_FOREGROUND, WH_GETMESSAGE, WH_MOUSE_LL,
    WINEVENT_OUTOFCONTEXT, WM_LBUTTONUP, WM_QUIT,
};
use windows_core::Interface;

use crate::kept::KeptRef;
use crate::watcher::{clear_flag, set_flag, FLAG_WHEEL_HOOKED};
use crate::xaml::{IDependencyObject, IUIElement};

const WM_NULL: u32 = 0x0000;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const WM_POINTERWHEEL: u32 = 0x024E;

/// One notch of the wheel.
const WHEEL_DELTA: i32 = 120;

/// The taskbar's XAML thread, as told to `ensure_hook`.
static TASKBAR_THREAD: AtomicU32 = AtomicU32::new(0);
/// The thread that holds the low-level mouse hook, or 0.
static LL_THREAD: AtomicU32 = AtomicU32::new(0);
/// The message a forwarded wheel comes as (`RegisterWindowMessageW`), or 0.
static FORWARD_MESSAGE: AtomicU32 = AtomicU32::new(0);
/// The message that has the arrows of a thread's bars taken down
/// (`Taskbaar.Withdraw`), or 0.
static WITHDRAW_MESSAGE: AtomicU32 = AtomicU32::new(0);

/// In a forwarded message's wParam, where a wheel message keeps its keys:
/// this bit says it is a click, not a wheel.
const CLICK: usize = 1 << 1;
/// The times of the last wheels forwarded, so that one also met in the queue
/// is not counted twice.
static FORWARDED: Recent = Recent::new();

/// How many forwarded wheels are remembered.
const RECENT: usize = 16;

/// The times (`GetTickCount` ms, as messages carry them) of the last few
/// wheels forwarded. Time 0 is never one of them.
struct Recent {
    times: [AtomicU32; RECENT],
    next: AtomicUsize,
}

impl Recent {
    const fn new() -> Self {
        Self { times: [const { AtomicU32::new(0) }; RECENT], next: AtomicUsize::new(0) }
    }

    fn push(&self, time: u32) {
        let slot = self.next.fetch_add(1, Ordering::Relaxed) % RECENT;
        self.times[slot].store(time, Ordering::Relaxed);
    }

    fn contains(&self, time: u32) -> bool {
        time != 0 && self.times.iter().any(|slot| slot.load(Ordering::Relaxed) == time)
    }
}

/// A wheel's delta and screen point, as the forwarded message carries them.
fn pack(delta: i32, point: POINT) -> (WPARAM, LPARAM) {
    let wparam = (delta as i16 as u16 as usize) << 16;
    let lparam = ((point.y as i16 as u16 as isize) << 16) | (point.x as i16 as u16 as isize);
    (WPARAM(wparam), LPARAM(lparam))
}

fn unpack(wparam: WPARAM, lparam: LPARAM) -> (i32, POINT) {
    let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (delta, POINT { x, y })
}

/// What the wheel turned so far, and when it last moved the window.
static PACE: std::sync::Mutex<Pace> = std::sync::Mutex::new(Pace { carried: 0, last: None });

/// Turns wheel deltas into notches that move the window, at most one per
/// `pace` milliseconds. A smooth-scrolling mouse (Logi Options+) sends a whole
/// notch every 15 ms or so: counted one by one, a light flick ran the whole
/// list. Within the pace, what was turned waits (never more than a notch of
/// it); a fine wheel's small deltas add up; turning the other way starts
/// over, so going back is never held up.
#[derive(Default)]
struct Pace {
    /// Turned short of a notch, or waiting for the pace.
    carried: i32,
    /// When a notch last went through, in milliseconds.
    last: Option<u64>,
}

impl Pace {
    /// The notches `delta`, turned at `now`, lets through.
    fn admit(&mut self, now: u64, delta: i32, pace: u64) -> i32 {
        if delta.signum() != 0 && delta.signum() == -self.carried.signum() {
            self.carried = 0;
        }
        self.carried = self.carried.saturating_add(delta);
        if pace == 0 {
            let notches = self.carried / WHEEL_DELTA;
            self.carried -= notches * WHEEL_DELTA;
            return notches;
        }
        self.carried = self.carried.clamp(-WHEEL_DELTA, WHEEL_DELTA);
        if self.last.is_some_and(|last| now.saturating_sub(last) < pace) {
            return 0;
        }
        let notches = self.carried / WHEEL_DELTA;
        if notches != 0 {
            self.carried -= notches * WHEEL_DELTA;
            self.last = Some(now);
        }
        notches
    }
}

/// The hook handles, or 0 when not installed.
static HOOK: AtomicIsize = AtomicIsize::new(0);
static FOREGROUND: AtomicIsize = AtomicIsize::new(0);

static LOGS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Installs the message hook on `thread_id` (a taskbar XAML thread), once.
pub fn ensure_hook(thread_id: u32) {
    if HOOK.load(Ordering::SeqCst) != 0 {
        return;
    }
    let module = crate::watcher::module_handle();
    let hook = unsafe {
        SetWindowsHookExW(
            WH_GETMESSAGE,
            Some(message_hook),
            Some(windows::Win32::Foundation::HINSTANCE(module.0)),
            thread_id,
        )
    };
    let hook = match hook {
        Ok(hook) => hook,
        Err(err) => {
            crate::log_error!("input: SetWindowsHookExW failed on thread {thread_id}: {err:?}");
            return;
        }
    };
    HOOK.store(hook.0 as isize, Ordering::SeqCst);
    set_flag(FLAG_WHEEL_HOOKED);
    crate::log_info!("input: message hook installed on taskbar thread {thread_id}");
    if WITHDRAW_MESSAGE.load(Ordering::SeqCst) == 0 {
        WITHDRAW_MESSAGE.store(unsafe { RegisterWindowMessageW(w!("Taskbaar.Withdraw")) }, Ordering::SeqCst);
    }
    watch_foreground(thread_id);
    start_low_level(thread_id);
}

/// The wheel of a real mouse never passes the taskbar thread's queue: XAML
/// takes it by another road, so the message hook doesn't see it (only a
/// posted wheel does). A low-level mouse hook sees every wheel on the
/// desktop, and every click. It lives on a thread of its own, so that a busy
/// taskbar never stalls the mouse, and it only forwards: a wheel or a click
/// over a window of the taskbar's thread goes to that thread as
/// `Taskbaar.Wheel`, where the message hook treats it as the taskbar's
/// (`flow::wheel` decides whether the wheel is over the bar's buttons,
/// `flow::click` whether the click is on one of its arrows). Nothing is
/// swallowed: the wheel still reaches whatever it reached before.
fn start_low_level(taskbar_thread: u32) {
    if LL_THREAD.load(Ordering::SeqCst) != 0 {
        return;
    }
    let message = unsafe { RegisterWindowMessageW(w!("Taskbaar.Wheel")) };
    if message == 0 {
        crate::log_warn!("input: RegisterWindowMessageW failed: only a wheel in the taskbar's queue scrolls");
        return;
    }
    FORWARD_MESSAGE.store(message, Ordering::SeqCst);
    TASKBAR_THREAD.store(taskbar_thread, Ordering::SeqCst);
    std::thread::spawn(|| {
        let _ = std::panic::catch_unwind(low_level_thread);
    });
}

fn low_level_thread() {
    let module = crate::watcher::module_handle();
    let hook = unsafe {
        SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_hook), Some(windows::Win32::Foundation::HINSTANCE(module.0)), 0)
    };
    let hook = match hook {
        Ok(hook) => hook,
        Err(err) => {
            crate::log_error!("input: low-level mouse hook failed: {err:?}; only a wheel in the taskbar's queue scrolls");
            return;
        }
    };
    let me = unsafe { GetCurrentThreadId() };
    LL_THREAD.store(me, Ordering::SeqCst);
    crate::log_info!("input: low-level mouse hook on thread {me}, forwarding to taskbar thread {}", TASKBAR_THREAD.load(Ordering::SeqCst));
    let mut message = MSG::default();
    // The hook's calls come through this loop; WM_QUIT (from `remove_hook`) ends it.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {}
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
    LL_THREAD.store(0, Ordering::SeqCst);
    crate::log_info!("input: low-level mouse hook removed");
}

const WM_MOUSEWHEEL_LL: usize = WM_MOUSEWHEEL as usize;
const WM_MOUSEHWHEEL_LL: usize = WM_MOUSEHWHEEL as usize;
const WM_LBUTTONUP_LL: usize = WM_LBUTTONUP as usize;

unsafe extern "system" fn low_level_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wparam.0, WM_MOUSEWHEEL_LL | WM_MOUSEHWHEEL_LL | WM_LBUTTONUP_LL) {
        let _ = std::panic::catch_unwind(|| forward(wparam.0 as u32, &*(lparam.0 as *const MSLLHOOKSTRUCT)));
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Sends a wheel, or a click, over one of the taskbar thread's windows to that
/// thread. Kept short: every mouse event on the desktop waits for this hook.
unsafe fn forward(kind: u32, info: &MSLLHOOKSTRUCT) {
    let taskbar = TASKBAR_THREAD.load(Ordering::Relaxed);
    let message = FORWARD_MESSAGE.load(Ordering::Relaxed);
    if taskbar == 0 || message == 0 {
        return;
    }
    let under = WindowFromPoint(info.pt);
    if under.is_invalid() || GetWindowThreadProcessId(under, None) != taskbar {
        return;
    }
    // A click rides as a wheel of no delta, with a bit of its own.
    let click = kind == WM_LBUTTONUP;
    let delta = if click { 0 } else { ((info.mouseData >> 16) & 0xFFFF) as u16 as i16 as i32 };
    let tilt = kind == WM_MOUSEHWHEEL;
    // The tilt and the click ride in wParam's low word, where a wheel message keeps its keys.
    let (wparam, lparam) = pack(delta, info.pt);
    let wparam = WPARAM(wparam.0 | usize::from(tilt) | if click { CLICK } else { 0 });
    if !click {
        FORWARDED.push(info.time);
    }
    let _ = PostThreadMessageW(taskbar, message, wparam, lparam);
}

/// Has the taskbar's thread told of every foreground change on the desktop: a
/// bar then looks again at which button is the active window's (see
/// `flow::foreground`). The hook's callbacks come to the thread that set it,
/// so this must run on the taskbar's own.
fn watch_foreground(thread_id: u32) {
    if unsafe { GetCurrentThreadId() } != thread_id {
        crate::log_warn!("input: not on taskbar thread {thread_id} to be told of foreground changes: the active window is not followed");
        return;
    }
    let hook = unsafe {
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(foreground_hook), 0, 0, WINEVENT_OUTOFCONTEXT)
    };
    if hook.is_invalid() {
        crate::log_warn!("input: SetWinEventHook failed: the active window is not followed");
        return;
    }
    FOREGROUND.store(hook.0 as isize, Ordering::SeqCst);
    crate::log_info!("input: foreground changes told to taskbar thread {thread_id}");
}

pub fn remove_hook() {
    let handle = HOOK.swap(0, Ordering::SeqCst);
    if handle != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(handle as *mut c_void));
        }
        clear_flag(FLAG_WHEEL_HOOKED);
        crate::log_info!("input: message hook removed");
    }
    // No more forwarding: the low-level thread unhooks and ends on WM_QUIT.
    TASKBAR_THREAD.store(0, Ordering::SeqCst);
    let ll = LL_THREAD.load(Ordering::SeqCst);
    if ll != 0 {
        unsafe {
            let _ = PostThreadMessageW(ll, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    let handle = FOREGROUND.swap(0, Ordering::SeqCst);
    if handle != 0 {
        unsafe {
            let _ = UnhookWinEvent(HWINEVENTHOOK(handle as *mut c_void));
        }
        crate::log_info!("input: no longer told of foreground changes");
    }
}

unsafe extern "system" fn message_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let message = &mut *(lparam.0 as *mut MSG);
        let forwarded = FORWARD_MESSAGE.load(Ordering::Relaxed);
        let withdraw = WITHDRAW_MESSAGE.load(Ordering::Relaxed);
        if forwarded != 0 && message.message == forwarded && message.hwnd.is_invalid() {
            // A wheel or a click from the low-level hook: seen to, then made into no message.
            let (wparam, lparam) = (message.wParam, message.lParam);
            message.message = WM_NULL;
            let _ = std::panic::catch_unwind(|| scroll_forwarded(wparam, lparam));
        } else if withdraw != 0 && message.message == withdraw && message.hwnd.is_invalid() {
            // The mod is stopping: the bars of this thread take their arrows down.
            message.message = WM_NULL;
            let _ = std::panic::catch_unwind(|| crate::flow::withdraw(GetCurrentThreadId()));
        } else if matches!(message.message, WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_POINTERWHEEL) {
            if FORWARDED.contains(message.time) {
                // Already forwarded by the low-level hook.
                return CallNextHookEx(None, code, wparam, lparam);
            }
            let _ = std::panic::catch_unwind(|| log_wheel(message));
            // A panic in here would unwind into Windows: it is caught and the
            // wheel simply does nothing this time.
            let _ = std::panic::catch_unwind(|| scroll(message));
        } else if message.message == WM_TIMER && message.hwnd.is_invalid() {
            // A panic in here would unwind into Windows: it is caught, and
            // the ask is simply dropped.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(message)));
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Answers the mod's own ask for another arrangement (see `flow::later`), if
/// the message is one: the bars that asked are arranged again, and the
/// message is made into no message at all, so that no window or thread loop
/// sees it.
unsafe fn answer(message: &mut MSG) {
    if !crate::flow::fired(message.wParam.0) {
        return;
    }
    message.message = WM_NULL;
    let thread = GetCurrentThreadId();
    // The arrows first: an arrangement draws what they are.
    for repeater in crate::flow::attend(thread) {
        arrange_again(repeater);
    }
    for repeater in crate::flow::tick(thread) {
        arrange_again(repeater);
    }
}

/// Has the arrows of every bar taken down before the hook that tells their
/// threads to goes: the taskbar would keep them as they last were. Each XAML
/// thread with some up is told, and waited for up to a second.
pub fn withdraw_arrows() {
    let (own, threads) = who_withdraws(crate::flow::threads_with_arrows(), unsafe { GetCurrentThreadId() });
    if own {
        crate::flow::withdraw(unsafe { GetCurrentThreadId() });
    }
    if threads.is_empty() {
        return;
    }
    let message = WITHDRAW_MESSAGE.load(Ordering::SeqCst);
    if message == 0 {
        return;
    }
    for thread in threads {
        unsafe {
            let _ = PostThreadMessageW(thread, message, WPARAM(0), LPARAM(0));
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while crate::flow::arrows_up() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The foreground window changed: the bars of this thread look again at
/// which button is the active window's.
unsafe extern "system" fn foreground_hook(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    let _ = std::panic::catch_unwind(crate::flow::foreground);
}

/// Moves the taskbar's buttons when the wheel turns over them. Runs on the
/// taskbar's thread, from the message hook: the repeater is only marked for a
/// new arrangement here; the next layout pass does the work (see `flow`).
unsafe fn scroll(message: &MSG) {
    if message.hwnd.is_invalid() {
        return;
    }
    let delta = ((message.wParam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    turn(delta, message.pt, message.message == WM_MOUSEHWHEEL);
}

/// A wheel, or a click, forwarded by the low-level hook (see `forward`).
unsafe fn scroll_forwarded(wparam: WPARAM, lparam: LPARAM) {
    let (delta, point) = unpack(wparam, lparam);
    let tilt = wparam.0 & 1 != 0;
    if wparam.0 & CLICK != 0 {
        // A click on one of the bar's arrows goes straight to the end of the
        // list it points at; anywhere else it is the taskbar's own, and
        // nothing of the mod's.
        if let Some(repeater) = crate::flow::click(GetCurrentThreadId(), point) {
            arrange_again(repeater);
        }
        return;
    }
    let count = LOGS.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= 40 || count.is_multiple_of(50) {
        crate::log_info!("wheel #{count}: forwarded {} delta={delta} at ({},{})", if tilt { "tilt" } else { "wheel" }, point.x, point.y);
    }
    turn(delta, point, tilt);
}

/// `delta` of the wheel turned with the pointer at `point` (screen).
unsafe fn turn(delta: i32, point: POINT, tilt: bool) {
    let pace = u64::from(crate::config::current().pace_ms);
    let now = windows::Win32::System::SystemInformation::GetTickCount64();
    let notches = crate::lock(&PACE).admit(now, delta, pace);
    if notches == 0 {
        return;
    }

    if let Some(repeater) = crate::flow::wheel(GetCurrentThreadId(), point, notches, tilt) {
        arrange_again(repeater);
    }
}

/// Has the repeater arranged again, on the thread it lives on. Only the
/// places of the buttons change from one arrangement of the mod's to the
/// next: no button needs measuring again.
pub unsafe fn arrange_again(repeater: KeptRef) {
    // The repeater is kept as what it is to the tree, a dependency object;
    // arranging it again is a UI element's doing, so it is asked for one.
    if let Some(ui) = repeater.get::<IDependencyObject>().and_then(|element| element.cast::<IUIElement>().ok()) {
        let _ = ui.InvalidateArrange();
    }
}

/// Which of `threads` take their arrows down here, on thread `here`, and
/// which are told to.
fn who_withdraws(threads: Vec<u32>, here: u32) -> (bool, Vec<u32>) {
    let own = threads.contains(&here);
    (own, threads.into_iter().filter(|thread| *thread != here).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;

    /// The mod stopping on a bar's own thread: told by a message, that thread
    /// would be waited for while it waits, and the arrows left on the bar.
    /// It takes its own down there and then; the others are told.
    #[test]
    fn a_bar_s_own_thread_takes_its_arrows_down_itself() {
        assert_eq!(who_withdraws(vec![7, 9], 7), (true, vec![9]));
        assert_eq!(who_withdraws(vec![7, 9], 3), (false, vec![7, 9]), "another thread tells them all");
        assert_eq!(who_withdraws(vec![7], 7), (true, vec![]), "only its own: nothing to wait for");
    }

    #[test]
    fn a_forwarded_wheel_keeps_its_delta_and_its_point() {
        for (delta, x, y) in [(120, 9, 946), (-120, 30, 972), (-360, -1920, 5), (240, 6143, 3239), (-1, -32768, 32767)] {
            let (wparam, lparam) = pack(delta, POINT { x, y });
            assert_eq!(unpack(wparam, lparam), (delta, POINT { x, y }), "delta {delta} at ({x},{y})");
        }
    }

    #[test]
    fn a_wheel_already_forwarded_is_not_counted_twice() {
        let recent = Recent::new();
        assert!(!recent.contains(1000), "nothing forwarded yet");
        recent.push(1000);
        recent.push(1016);
        assert!(recent.contains(1000));
        assert!(recent.contains(1016));
        assert!(!recent.contains(1032));
        // Only the last few are kept: an old time is forgotten.
        for time in 2000..2000 + RECENT as u32 {
            recent.push(time);
        }
        assert!(!recent.contains(1000), "forgotten after {RECENT} newer ones");
        assert!(recent.contains(2000));
    }

    /// Feeds `(time ms, delta)` events to a pace, returning the notches it lets through.
    fn steps(pace_ms: u64, events: &[(u64, i32)]) -> Vec<(u64, i32)> {
        let mut pace = Pace::default();
        events
            .iter()
            .filter_map(|&(time, delta)| {
                let notches = pace.admit(time, delta, pace_ms);
                (notches != 0).then_some((time, notches))
            })
            .collect()
    }

    #[test]
    fn a_burst_of_a_fast_wheel_moves_at_most_one_notch_per_pace() {
        // Logi Options+ smooth scrolling: one full notch every 15 ms, for 300 ms.
        let burst: Vec<(u64, i32)> = (0..20).map(|i| (1000 + i * 15, -120)).collect();
        let taken = steps(80, &burst);
        assert_eq!(taken.first(), Some(&(1000, -1)), "the first notch moves at once");
        assert!(taken.iter().all(|&(_, notches)| notches == -1), "never more than one notch at a time: {taken:?}");
        assert!(taken.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 80), "never closer than the pace: {taken:?}");
        assert_eq!(taken.len(), 4, "300 ms at one notch per 80 ms: {taken:?}");
    }

    #[test]
    fn a_wheel_turned_slowly_moves_every_notch() {
        let slow = [(0, 120), (200, 120), (400, 120)];
        assert_eq!(steps(80, &slow), vec![(0, 1), (200, 1), (400, 1)]);
    }

    #[test]
    fn small_deltas_add_up_to_a_notch() {
        // A high-resolution wheel: 30 at a time, 40 ms apart.
        let fine = [(0, 30), (40, 30), (80, 30), (120, 30), (160, 30)];
        assert_eq!(steps(80, &fine), vec![(120, 1)]);
    }

    #[test]
    fn turning_back_is_not_held_up_by_what_went_the_other_way() {
        let back = [(0, 120), (20, 120), (40, 120), (100, -120)];
        assert_eq!(steps(80, &back), vec![(0, 1), (100, -1)]);
    }

    #[test]
    fn no_pace_lets_every_notch_through() {
        let burst = [(0, 120), (0, 120), (15, 240)];
        assert_eq!(steps(0, &burst), vec![(0, 1), (0, 1), (15, 2)]);
    }

    #[test]
    fn time_zero_is_never_taken_for_a_forwarded_wheel() {
        // A message posted by hand has time 0; nothing forwarded must hide it.
        let recent = Recent::new();
        assert!(!recent.contains(0));
    }
}

fn log_wheel(message: &MSG) {
    let count = LOGS.fetch_add(1, Ordering::Relaxed) + 1;
    if count > 40 && !count.is_multiple_of(50) {
        return;
    }
    let delta = ((message.wParam.0 >> 16) & 0xFFFF) as u16 as i16;
    let kind = match message.message {
        WM_MOUSEWHEEL => "WM_MOUSEWHEEL",
        WM_MOUSEHWHEEL => "WM_MOUSEHWHEEL",
        _ => "WM_POINTERWHEEL",
    };
    let mut class = [0u16; 96];
    let len = unsafe { GetClassNameW(message.hwnd, &mut class) } as usize;
    let class = String::from_utf16_lossy(&class[..len.min(class.len())]);
    crate::log_info!(
        "wheel #{count}: {kind} delta={delta} hwnd=0x{:x} class={class} at ({},{})",
        message.hwnd.0 as usize,
        message.pt.x,
        message.pt.y
    );
}
