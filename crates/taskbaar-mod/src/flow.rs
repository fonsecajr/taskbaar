//! The mod's own arrangement of the taskbar buttons.
//!
//! The taskbar's layout (`TaskbarCollapsibleLayout`) lines the buttons up from
//! the Start button and, once they don't all fit, parks what doesn't in an
//! off-screen slot with no size, keeping a few of the last ones at the far end
//! of the bar. In the vertical bar there is no overflow button to find the
//! parked ones by: they are just gone.
//!
//! The mod gives that layout room rather than arguing with it. The taskbar is
//! measured and arranged as if the bar were long enough for every button
//! (`room`), so the native layout never collapses anything: it lays them all
//! out, full size, in the taskbar's own order. Once it is done, the buttons are
//! lined up the mod's way: the running programs right after the Start button,
//! the others behind them, each group in the taskbar's own order. They are seen
//! through a window as long as the stretch between the Start button and the
//! tray (`arrange`): those in the window get their place, the others the
//! off-screen slot. The wheel moves the window (see `input`), which stays
//! where it was left, except to bring a program that just started, or the
//! active window when it changes (`foreground`), into view. What the user
//! wants of all this is in their settings (see `config`).
//!
//! Nothing is realized, measured or arranged in here while the native layout is
//! at work: only what it laid out is moved, once it is done. A button whose
//! window closed is none of the mod's either: the repeater keeps it in the
//! tree, off the bar, to use it again, and there it stays.
//!
//! To have the bars arranged again later (the frames of a move, a second look
//! at the active window), a timer of the bar's own thread asks for it: its
//! message is taken by the mod's message hook (`input`), which asks the
//! repeater and nobody else.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use windows::Foundation::{Rect, Size};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetClassNameW, GetClientRect, IsWindowVisible, KillTimer, SetTimer,
};
use windows_core::{BOOL, Interface, IInspectable};

use crate::arrows::{self, End, Look, ARROWS, ENDS};
use crate::config::{self, Config};
use crate::kept::{borrowed, KeptRef};
use crate::taskbar::{BUTTON_TYPE, OVERFLOW_TYPE, START_TYPE, TRAY_TYPE};
use crate::watcher::{clear_flag, set_flag, FLAG_FLOW};
use crate::winui::{IItemsRepeater, IVirtualizingLayoutContext};
use crate::xaml::{
    self, class_name, IDependencyObject, IUIElement, VISIBILITY_COLLAPSED, VISIBILITY_VISIBLE,
};

/// Where an element is parked, far outside any screen. The taskbar's own
/// layout parks at the same distance.
const PARKED: f64 = -10000.0;

/// How many arrangements of one taskbar are logged button by button.
const ARRANGEMENTS_LOGGED: u32 = 8;

/// How many changes in what the running indicators show of one taskbar are
/// logged.
const INDICATORS_LOGGED: u32 = 60;

/// How many changes of the active window of one taskbar are logged.
const ACTIVE_CHANGES_LOGGED: u32 = 20;

/// How many items the first arrangement of a bar looks for a button of.
const ITEMS_LOOKED_AT: i32 = 80;

/// How soon after one arrangement of a move the next is asked for.
const FRAME_MILLIS: u32 = 16;

/// When the active window changes, the bar looks again this soon after, and
/// once more a little later: the taskbar takes a moment to show on its
/// buttons which window is the active one.
const LOOK_SOON_MILLIS: u32 = 60;
const LOOK_LATER_MILLIS: u32 = 240;
const LOOKS: u8 = 2;

/// The active window's indicator is this many times longer than the others'.
const ACTIVE_BY: f64 = 1.35;

/// What the taskbar's parts take along the bar, in DIPs, until its own
/// arrangement has said: the Start button, a button, the tray.
const START_GUESS: f64 = 64.0;
const PITCH_GUESS: f64 = 48.0;
const TRAY_GUESS: f64 = 512.0;

/// The dots per inch of a display at 100% scaling: XAML's units are those dots.
const DPI_AT_100_PERCENT: f64 = 96.0;

/// A running indicator is shown at all when it is at least this opaque.
const SHOWN: f64 = 0.01;

/// The classes of the taskbar's windows: the bar of the main display, and of
/// any other.
const BAR_CLASSES: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Which way the bar runs: the Start button at the top, or at the left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    fn of(size: Size) -> Self {
        if size.Height >= size.Width {
            Self::Vertical
        } else {
            Self::Horizontal
        }
    }

    /// A size's extent along the bar.
    fn along(self, size: Size) -> f64 {
        match self {
            Self::Vertical => f64::from(size.Height),
            Self::Horizontal => f64::from(size.Width),
        }
    }

    /// A size's extent across the bar.
    fn across(self, size: Size) -> f64 {
        match self {
            Self::Vertical => f64::from(size.Width),
            Self::Horizontal => f64::from(size.Height),
        }
    }

    /// `size` with `along` as its extent along the bar.
    fn stretch(self, size: Size, along: f64) -> Size {
        match self {
            Self::Vertical => Size { Height: along as f32, ..size },
            Self::Horizontal => Size { Width: along as f32, ..size },
        }
    }

    /// A slot's extent along the bar.
    fn length(self, slot: Rect) -> f64 {
        match self {
            Self::Vertical => f64::from(slot.Height),
            Self::Horizontal => f64::from(slot.Width),
        }
    }

    /// Where a slot begins along the bar.
    fn at(self, slot: Rect) -> f64 {
        match self {
            Self::Vertical => f64::from(slot.Y),
            Self::Horizontal => f64::from(slot.X),
        }
    }

    /// A point of the bar (in DIPs from its corner), as its place along the
    /// bar and across it.
    fn parts(self, point: (f64, f64)) -> (f64, f64) {
        match self {
            Self::Vertical => (point.1, point.0),
            Self::Horizontal => (point.0, point.1),
        }
    }

    /// A slot at `at` along the bar, of the across and along extents of
    /// `size`.
    fn slot(self, at: f64, size: Size) -> Rect {
        match self {
            Self::Vertical => Rect { X: 0.0, Y: at as f32, Width: size.Width, Height: size.Height },
            Self::Horizontal => Rect { X: at as f32, Y: 0.0, Width: size.Width, Height: size.Height },
        }
    }

    /// `slot` moved `by` along the bar.
    fn shifted(self, slot: Rect, by: f64) -> Rect {
        match self {
            Self::Vertical => Rect { Y: slot.Y + by as f32, ..slot },
            Self::Horizontal => Rect { X: slot.X + by as f32, ..slot },
        }
    }

    fn parked(desired: Size) -> Rect {
        // XAML's numbers are single precision: far enough to stay exact.
        Rect {
            X: (PARKED - f64::from(desired.Width)) as f32,
            Y: (PARKED - f64::from(desired.Height)) as f32,
            Width: 0.0,
            Height: 0.0,
        }
    }
}

/// The stretch of the bar the buttons are seen through, in DIPs along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// Where the buttons begin: the edge of the Start button.
    pub start: f64,
    /// Where they must end: the edge of the tray.
    pub end: f64,
    /// How long one button is along the bar, which is also how far apart two are.
    pub pitch: f64,
}

impl Window {
    pub(crate) fn new(start: f64, end: f64, pitch: f64) -> Option<Self> {
        (pitch > 0.0 && end > start).then_some(Self { start, end, pitch })
    }

    /// How many buttons fit.
    pub fn capacity(&self) -> i32 {
        ((self.end - self.start + 0.5) / self.pitch).floor() as i32
    }

    /// `offset` as it can be used: by whole buttons, and no further than what
    /// leaves the last button at the end of the window.
    pub fn settle(&self, offset: f64, buttons: i32) -> f64 {
        let furthest = (buttons - self.capacity()).max(0) as f64 * self.pitch;
        let whole = (offset / self.pitch).floor() * self.pitch;
        if !whole.is_finite() {
            // Asked for the impossible: one end of the list.
            return if offset.is_sign_negative() { 0.0 } else { furthest };
        }
        whole.clamp(0.0, furthest)
    }

    /// Where button `ordinal` (the first after the Start button is 0) goes
    /// with the window at `offset`: `None` when it is outside the window.
    pub fn place(&self, ordinal: i32, offset: f64) -> Option<f64> {
        let at = self.start + ordinal as f64 * self.pitch - offset;
        (at >= self.start - 0.5 && at + self.pitch <= self.end + 0.5).then_some(at)
    }

    /// `offset` moved as little as may be for button `ordinal` to be inside
    /// the window. A button above it becomes the first one in view, one below
    /// it the last.
    pub fn show(&self, ordinal: i32, offset: f64, buttons: i32) -> f64 {
        if self.place(ordinal, offset).is_some() {
            return offset;
        }
        let first = if ordinal as f64 * self.pitch < offset {
            ordinal
        } else {
            ordinal - self.capacity() + 1
        };
        self.settle(first.max(0) as f64 * self.pitch, buttons)
    }
}

/// Where the window of the buttons begins, and how far what comes before
/// them (the Start button, the search box, Task View) is moved along the
/// bar. The native arrangement left that part from `first` (its Start end) to
/// `edge` (where the buttons begin); the buttons may run on to `end`. A bar
/// that lines its buttons up from its Start end (a vertical one, a horizontal
/// one set to the left) has `first` at 0, and nothing moves. One that centers
/// them moves the whole toward its Start end as the list grows, as far as
/// that end: so does the mod when the buttons wouldn't all fit where Windows
/// left them. (André, 20/12/2026: "Todo o esquema da barra rolável, com as
/// setas deve estar disponível com ela na horizontal também.")
pub(crate) fn begins(edge: f64, first: f64, end: f64, pitch: f64, buttons: i32) -> (f64, f64) {
    // How many buttons fit where Windows left the list.
    let as_left = Window::new(edge, end.max(edge), pitch).map_or(0, |window| window.capacity());
    let shift = if first > 0.5 && buttons > as_left { -first } else { 0.0 };
    (edge.max(0.0) + shift, shift)
}

/// Whether an element the native arrangement left in `slot` is part of what
/// comes before the buttons: on the bar, not before where the Start button
/// begins (`first`), and over by where the list begins (`list_at`). Anything
/// else of the bar is no part of it: its background runs over the whole of it.
fn comes_before(slot: Rect, axis: Axis, first: f64, list_at: f64) -> bool {
    let at = axis.at(slot);
    at > PARKED / 2.0 && at >= first - 0.5 && at + axis.length(slot) <= list_at + 0.5
}

/// What a button's running indicator looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Indicator {
    visibility: i32,
    opacity: f64,
    /// What it asked for when it was last measured.
    size: Size,
}

impl Indicator {
    /// Whether the button's program is running: the indicator is there for
    /// all to see.
    fn running(self) -> bool {
        self.visibility == VISIBILITY_VISIBLE && self.opacity > SHOWN
    }

    fn describe(self) -> String {
        let visibility = match self.visibility {
            VISIBILITY_VISIBLE => "",
            VISIBILITY_COLLAPSED => ", collapsed",
            _ => ", hidden",
        };
        format!(" ({:.2}{visibility}, {:.0}x{:.0})", self.opacity, self.size.Width, self.size.Height)
    }
}

/// A button of the list as the native arrangement left it.
struct Button {
    /// The item the button is of.
    item: i32,
    /// Its running indicator, if it has one.
    indicator: Option<Indicator>,
    element: IDependencyObject,
    /// What it asked for when it was last measured.
    desired: Size,
    /// Where the native arrangement put it along the bar.
    at: f64,
}

impl Button {
    fn running(&self) -> bool {
        self.indicator.is_some_and(Indicator::running)
    }
}

/// Where a button comes in the mod's order: with `running_first`, the running
/// programs first, and in each group the taskbar's own order.
fn rank(item: i32, running: bool, running_first: bool) -> (bool, i32) {
    (running_first && !running, item)
}

/// The items whose window is the active one: the running buttons with the
/// longest indicator, when it is clearly longer than the shortest. The
/// taskbar marks the active window's button so.
fn active<'a>(buttons: impl Iterator<Item = (&'a i32, Option<Indicator>)>, axis: Axis) -> Vec<i32> {
    let lengths: Vec<(i32, f64)> = buttons
        .filter_map(|(item, indicator)| indicator.filter(|indicator| indicator.running()).map(|indicator| (*item, axis.along(indicator.size))))
        .collect();
    let (short, long) = lengths
        .iter()
        .fold((f64::INFINITY, 0.0_f64), |(short, long), (_, length)| (short.min(*length), long.max(*length)));
    if short <= 0.0 || long < short * ACTIVE_BY {
        return Vec::new();
    }
    let middle = (short + long) / 2.0;
    lengths.iter().filter(|(_, length)| *length >= middle).map(|(item, _)| *item).collect()
}

/// Where a move is at `part` of its time: quick to start, slow to end.
fn ease_out(part: f64) -> f64 {
    1.0 - (1.0 - part).powi(3)
}

/// A move of the window as it is drawn: from where it started, to where it is
/// going, and when it began.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Moving {
    from: f64,
    target: f64,
    /// In milliseconds, as Windows counts them.
    since: u64,
}

/// The window's place as it is drawn: where it is, and the move it may be in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawing {
    drawn: f64,
    moving: Option<Moving>,
}

impl Drawing {
    fn at(offset: f64) -> Self {
        Self { drawn: offset, moving: None }
    }

    /// The window goes to `target`: at once, or drawn as a move from where it
    /// is now. A move already under way to the same place is left to go on
    /// from where it is: every arrangement asks again for where the window is
    /// going, and that must not start the move over.
    fn aim(&mut self, target: f64, now: u64, animation_ms: u32) {
        if self.moving.is_some_and(|moving| moving.target == target) {
            return;
        }
        if animation_ms == 0 || self.drawn == target {
            self.drawn = target;
            self.moving = None;
        } else {
            self.moving = Some(Moving { from: self.drawn, target, since: now });
        }
    }

    /// What is drawn now of the move under way: how soon the next frame is
    /// wanted, if the move goes on.
    fn advance(&mut self, now: u64, animation_ms: u32) -> Option<u32> {
        let moving = self.moving?;
        let part = (now.saturating_sub(moving.since) as f64 / f64::from(animation_ms)).min(1.0);
        self.drawn = moving.from + (moving.target - moving.from) * ease_out(part);
        if part >= 1.0 {
            self.drawn = moving.target;
            self.moving = None;
            None
        } else {
            Some(FRAME_MILLIS)
        }
    }
}

/// Whether a running button's program started since the list was last seen:
/// the button wasn't in the list, or was in it not running.
fn started(item: i32, running: bool, seen: &[(i32, bool)]) -> bool {
    running && !seen.is_empty() && !seen.contains(&(item, true))
}

/// A running button's indicator as the log compares and shows it: how opaque
/// it is (in tenths) and its size (in half pixels).
type Shown = (i32, [i32; 3]);

fn shown(buttons: &[Button]) -> Vec<Shown> {
    buttons
        .iter()
        .filter_map(|button| {
            let indicator = button.indicator.filter(|indicator| indicator.running())?;
            Some((
                button.item,
                [
                    (indicator.opacity * 10.0).round() as i32,
                    (indicator.size.Width * 2.0).round() as i32,
                    (indicator.size.Height * 2.0).round() as i32,
                ],
            ))
        })
        .collect()
}

fn shown_text(shown: &[Shown]) -> String {
    shown
        .iter()
        .map(|&(item, [opacity, width, height])| {
            format!(" {item}:({}.{}, {:.1}x{:.1})", opacity / 10, opacity % 10, width as f64 / 2.0, height as f64 / 2.0)
        })
        .collect()
}

/// A taskbar as its last arrangement left it.
#[derive(Debug)]
struct Bar {
    /// The bar's repeater. The reference is `taskbar`'s, which outlasts this.
    repeater: KeptRef,
    /// The bar's own window (`Shell_TrayWnd`), as an `HWND`: the pointer's
    /// place over the bar is told from it. 0 until it is found.
    hwnd: isize,
    /// The XAML thread the bar lives on.
    thread: u32,
    axis: Axis,
    window: Window,
    /// How long the bar is, along and across.
    length: f64,
    across: f64,
    /// How long the tray is along the bar.
    tray: f64,
    /// How long what comes before the buttons is, from the bar's Start end:
    /// the Start button, and on a horizontal bar the search box and Task View.
    before: f64,
    /// How many buttons the list has.
    buttons: i32,
    /// How far the window is from the first button: where it is going, and
    /// where it is drawn on the way.
    offset: f64,
    drawing: Drawing,
    /// What the list held after the last arrangement: each button's item, and
    /// whether its program was running.
    seen: Vec<(i32, bool)>,
    /// The items judged the active window's after the last arrangement.
    active: Vec<i32>,
    /// How many more arrangements are looks at the active window: set when
    /// the foreground window changes (see `foreground`).
    wake: u8,
    /// How many arrangements have said nothing (see `arrange`): every
    /// fiftieth of them is logged, as the fiftieth turn of the wheel is.
    quiet: u64,
    /// How many changes of the active window have been logged.
    active_logged: u32,
    /// What the running indicators showed after the last arrangement.
    indicators: Vec<Shown>,
    logged: u32,
    indicators_logged: u32,
    /// The arrows at the ends of the list (see `arrows`).
    arrows: arrows::State,
}

impl Bar {
    /// The dots of a window's display per XAML unit.
    unsafe fn scale_of(hwnd: HWND) -> f64 {
        (GetDpiForWindow(hwnd) as f64 / DPI_AT_100_PERCENT).max(f64::MIN_POSITIVE)
    }

    /// Where the pointer is over the bar, in DIPs from the bar's corner.
    unsafe fn place(&self, point: POINT) -> (f64, f64) {
        let mut point = point;
        let hwnd = HWND(self.hwnd as *mut c_void);
        let _ = ScreenToClient(hwnd, &mut point);
        let scale = Self::scale_of(hwnd);
        (point.x as f64 / scale, point.y as f64 / scale)
    }

    /// Whether a point of the screen, in pixels, is over this bar.
    unsafe fn holds(&self, point: POINT) -> bool {
        if self.hwnd == 0 {
            return false;
        }
        let (along, across) = self.axis.parts(self.place(point));
        along >= 0.0 && along < self.length && across >= 0.0 && across < self.across
    }

    /// Whether the wheel is this bar's to turn: a tilted wheel only turns a
    /// horizontal bar.
    fn takes(&self, tilt: bool) -> bool {
        !tilt || self.axis == Axis::Horizontal
    }
}

static BARS: Mutex<Vec<Bar>> = Mutex::new(Vec::new());

/// The window goes to `target`, as far along the list as it may: at once, or
/// drawn as a move, as the settings say.
fn aim(bar: &mut Bar, window: Window, target: f64, total: i32, config: &Config, now: u64) {
    bar.offset = window.settle(target, total);
    bar.drawing.aim(bar.offset, now, config.animation_ms);
}

/// The timer that will ask for the bars' next arrangement: its id and the
/// milliseconds it was given, (0, 0) while none is pending.
static PENDING: Mutex<(usize, u32)> = Mutex::new((0, 0));

/// Asks for the bars of this thread to arrange again in about `millis`, in
/// place of any such ask still pending. Runs on the bar's XAML thread: the
/// timer is that thread's own.
pub fn later(millis: u32) {
    let pending = crate::lock(&PENDING).0;
    unsafe {
        if pending != 0 {
            let _ = KillTimer(None, pending);
        }
        let id = SetTimer(None, 0, millis, Some(timer_proc));
        *crate::lock(&PENDING) = (id, millis);
    }
}

/// Whether a `WM_TIMER` message is the ask made for, which it ends: a timer
/// goes on asking until it is stopped, and one frame's ask is all it was.
/// Runs on the bar's XAML thread.
pub fn fired(id: usize) -> bool {
    let mut pending = crate::lock(&PENDING);
    let mine = id != 0 && id == pending.0;
    if mine {
        *pending = (0, 0);
        unsafe {
            let _ = KillTimer(None, id);
        }
    }
    mine
}

/// What becomes of the ask if no hook is there to take its message (the mod
/// has been stopped in the meantime): it asks no more.
unsafe extern "system" fn timer_proc(_hwnd: HWND, _message: u32, id: usize, _time: u32) {
    let _ = KillTimer(None, id);
}

/// The timer ran out: the bars of XAML thread `thread` that are moving, or
/// owe a look at the active window, arrange again. Their repeaters.
pub fn tick(thread: u32) -> Vec<KeptRef> {
    crate::lock(&BARS)
        .iter()
        .filter(|bar| bar.thread == thread && (bar.drawing.moving.is_some() || bar.wake > 0))
        .map(|bar| bar.repeater)
        .collect()
}

/// The foreground window changed: each bar of this thread looks twice more at
/// which button is the active window's, to bring it into view. Runs on the
/// bar's XAML thread, from the WinEvent hook.
pub fn foreground() {
    let thread = unsafe { GetCurrentThreadId() };
    let mut ours = false;
    {
        let mut bars = crate::lock(&BARS);
        for bar in bars.iter_mut().filter(|bar| bar.thread == thread) {
            bar.wake = LOOKS;
            ours = true;
        }
    }
    if ours {
        later(LOOK_SOON_MILLIS);
    }
}

/// Whether a client area, in DIPs, is the bar's: alike to within a pixel.
fn same_size(client: Size, size: Size) -> bool {
    (f64::from(client.Width) - f64::from(size.Width)).abs() <= 1.0
        && (f64::from(client.Height) - f64::from(size.Height)).abs() <= 1.0
}

/// What `EnumThreadWindows` found of the taskbar's windows: each with its
/// client area in DIPs.
type Found = Vec<(isize, Size)>;

unsafe extern "system" fn note_bar(hwnd: HWND, found: LPARAM) -> BOOL {
    let found = &mut *(found.0 as *mut Found);
    let mut class = [0u16; 32];
    let len = GetClassNameW(hwnd, &mut class) as usize;
    let class = String::from_utf16_lossy(&class[..len.min(class.len())]);
    if !BAR_CLASSES.contains(&class.as_str()) || !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    if GetClientRect(hwnd, &mut rect).is_ok() {
        let scale = Bar::scale_of(hwnd);
        found.push((
            hwnd.0 as isize,
            Size { Width: rect.right as f32 / scale as f32, Height: rect.bottom as f32 / scale as f32 },
        ));
    }
    BOOL(1)
}

/// The bar's own window on XAML thread `thread`, as an `HWND` (0 when there
/// is none): the one whose client area is `size`, which tells the bars of
/// several displays apart.
unsafe fn bar_window(thread: u32, size: Size) -> isize {
    let mut found: Found = Vec::new();
    let _ = EnumThreadWindows(thread, Some(note_bar), LPARAM(&mut found as *mut Found as isize));
    found
        .iter()
        .find(|(_, client)| same_size(*client, size))
        .or(found.first())
        .map_or(0, |(hwnd, _)| *hwnd)
}

/// The item an element is the button of, or -1 when it is none. A button
/// whose window closed is not taken out of the tree: it is handed back to be
/// used again, and until then it is in no item.
fn item_index(repeater: &IItemsRepeater, element: &IDependencyObject) -> i32 {
    let mut index = -1;
    if let Ok(ui) = element.cast::<IUIElement>() {
        let _ = unsafe { repeater.GetElementIndex(ui.as_raw(), &mut index) };
    }
    index
}

/// A button's running indicator, under its icon panel: `None` when the button
/// has none. It is the taskbar's own mark of a running program.
fn indicator(button: &IDependencyObject) -> Option<Indicator> {
    for panel in 0..xaml::children_count(button) {
        let Some(panel) = xaml::child(button, panel) else {
            continue;
        };
        for index in 0..xaml::children_count(&panel) {
            let Some(part) = xaml::child(&panel, index) else {
                continue;
            };
            if !xaml::named(&part, "RunningIndicator") {
                continue;
            }
            let ui: IUIElement = part.cast().ok()?;
            let (mut visibility, mut opacity) = (-1, 0.0);
            let read = unsafe {
                ui.Visibility(&mut visibility).is_ok() && ui.Opacity(&mut opacity).is_ok()
            };
            if !read {
                return None;
            }
            return Some(Indicator { visibility, opacity, size: xaml::desired_size(&part).unwrap_or_default() });
        }
    }
    None
}

/// How long a button is along the bar: what most of them ask for, to half a
/// pixel. One that asks for more is drawn like the others, as the native bar
/// draws it when everything fits.
fn common(mut lengths: Vec<f64>) -> f64 {
    lengths.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let (mut best, mut best_run) = (0.0_f64, 0_usize);
    let (mut current, mut run) = (f64::NAN, 0_usize);
    for length in lengths {
        if length == current {
            run += 1;
        } else {
            current = length;
            run = 1;
        }
        if run > best_run {
            best = length;
            best_run = run;
        }
    }
    best
}

/// What the taskbar's layout is told the bar measures: `size`, with as much
/// room along the bar as all its items could take. Runs on the bar's XAML
/// thread, before the native measure or arrange.
pub unsafe fn room(context: *mut c_void, repeater: KeptRef, size: Size) -> Size {
    let axis = Axis::of(size);
    let Some(layout_context) = borrowed::<IVirtualizingLayoutContext>(&context) else {
        return size;
    };
    let mut items = 0i32;
    if layout_context.ItemCount(&mut items).is_err() || items <= 0 {
        return size;
    }
    let (before, pitch, tray) = crate::lock(&BARS)
        .iter()
        .find(|bar| bar.repeater == repeater)
        .map_or((START_GUESS, PITCH_GUESS, TRAY_GUESS), |bar| {
            (bar.before, bar.window.pitch, bar.tray)
        });
    // One button to spare: the Start button and the tray may ask for a little
    // more than they did last time. No more than that: given room to spare,
    // a button asks for more than its share. What comes before the buttons is
    // counted from the bar's Start end, not from where Windows centered it.
    let needed = before + items as f64 * pitch + tray + pitch;
    axis.stretch(size, axis.along(size).max(needed))
}

/// What the native layout asked for, fitted back into the bar as it is.
pub fn fitted(asked: Size, available: Size) -> Size {
    let fit = |asked: f32, available: f32| {
        if asked.is_finite() && available.is_finite() {
            asked.min(available).max(0.0)
        } else {
            asked
        }
    };
    Size { Width: fit(asked.Width, available.Width), Height: fit(asked.Height, available.Height) }
}

/// Moves the buttons the mod's way, once the native layout has arranged the
/// taskbar as if the bar had room for them all. `final_size` is the bar as it
/// is. Runs on the bar's XAML thread, from the arrange hook. What it moved:
/// how many items the layout has, and each item it placed with where (see
/// `bounds`).
pub unsafe fn arrange(context: *mut c_void, repeater: KeptRef, final_size: Size) -> (i32, Vec<(i32, Rect)>) {
    let scan_began = std::time::Instant::now();
    let mut moved = Vec::new();
    let Some(element) = repeater.get::<IDependencyObject>() else {
        return (0, moved);
    };
    let Ok(repeater_items) = element.cast::<IItemsRepeater>() else {
        return (0, moved);
    };
    let axis = Axis::of(final_size);
    let along = axis.along(final_size);
    let mut items = 0i32;
    if let Some(layout_context) = borrowed::<IVirtualizingLayoutContext>(&context) {
        let _ = layout_context.ItemCount(&mut items);
    }
    // The first arrangement of a bar is the one to look into.
    let first = crate::lock(&BARS).iter().all(|bar| bar.repeater != repeater);

    // What the native arrangement made of the bar: what comes before the
    // buttons, how long the tray is, and the buttons, each with its running
    // indicator. A button handed back for reuse is in the tree and in no
    // item: it stays where the native layout put it, off the bar.
    let mut leading: Vec<(IDependencyObject, Rect)> = Vec::new();
    let mut starts: Vec<f64> = Vec::new();
    let mut tray: Option<(IDependencyObject, Rect, f64)> = None;
    let mut buttons: Vec<Button> = Vec::new();
    let mut overflow: Option<(IDependencyObject, Size)> = None;
    let mut recycled = 0;
    let mut others: Vec<String> = Vec::new();
    let mut seen = String::new();
    for index in 0..xaml::children_count(element) {
        let Some(child) = xaml::child(element, index) else {
            continue;
        };
        let Ok(inspectable) = child.cast::<IInspectable>() else {
            continue;
        };
        let class = class_name(&inspectable);
        let desired = xaml::desired_size(&child).unwrap_or_default();
        let slot = xaml::layout_slot(&child).unwrap_or_default();
        let item = if class == BUTTON_TYPE { item_index(&repeater_items, &child) } else { -1 };
        let indicator = if class == BUTTON_TYPE && item >= 0 { indicator(&child) } else { None };
        if first {
            let indicator = indicator.map_or_else(|| " none".to_string(), Indicator::describe);
            seen.push_str(&format!(
                "\n     [{index:>3}] 0x{:x} {class} item={item} {:.1}x{:.1} slot=({},{},{},{}) indicator:{indicator}",
                child.as_raw() as usize,
                desired.Width,
                desired.Height,
                slot.X,
                slot.Y,
                slot.Width,
                slot.Height
            ));
        }
        match class.as_str() {
            START_TYPE => {
                starts.push(axis.at(slot));
                leading.push((child, slot));
            }
            TRAY_TYPE => {
                // The tray is the one of its kind furthest along the bar: on
                // a horizontal bar the search box is of the same class, and
                // comes before the buttons.
                let len = axis.length(slot).max(axis.along(desired));
                match tray.take() {
                    Some((earlier, earlier_slot, earlier_len)) if axis.at(earlier_slot) > axis.at(slot) => {
                        leading.push((child, slot));
                        tray = Some((earlier, earlier_slot, earlier_len));
                    }
                    Some((earlier, earlier_slot, _)) => {
                        leading.push((earlier, earlier_slot));
                        tray = Some((child, slot, len));
                    }
                    None => tray = Some((child, slot, len)),
                }
            }
            OVERFLOW_TYPE => overflow = Some((child, desired)),
            BUTTON_TYPE if item >= 0 => buttons.push(Button { item, indicator, element: child, desired, at: axis.at(slot) }),
            BUTTON_TYPE => recycled += 1,
            _ => {
                others.push(class);
                leading.push((child, slot));
            }
        }
    }
    LAST_SCAN_MICROS.store(scan_began.elapsed().as_micros() as u64, Ordering::Relaxed);
    // The order the user wants: by default the running programs right after
    // the Start button; in each group, the taskbar's own order.
    let config = config::current();
    buttons.sort_by_key(|button| rank(button.item, button.running(), config.running_first));
    let pitch = common(buttons.iter().map(|button| (axis.along(button.desired) * 2.0).round() / 2.0).collect());

    if first {
        // Which items have a button in the tree at all.
        let mut found = String::new();
        for item in 0..items.min(ITEMS_LOOKED_AT) {
            let mut raw = std::ptr::null_mut();
            let _ = repeater_items.TryGetElement(item, &mut raw);
            found.push_str(&format!(" {item}:{}", if raw.is_null() { "-".into() } else { format!("0x{:x}", raw as usize) }));
        }
        crate::log_info!(
            "flow: first sight of the bar: {items} items, {} buttons, {recycled} handed back, {others:?}; items -> elements\n     {found}\n     children:{seen}",
            buttons.len()
        );
    }

    let tray_len = tray.as_ref().map_or(0.0, |(_, _, len)| *len);
    let total = buttons.len() as i32;
    // Where the list begins as Windows laid it out: the first of its buttons.
    let list_at = buttons.iter().map(|button| button.at).fold(f64::INFINITY, f64::min);
    // Where the Start button begins, the first item of the repeater; at the
    // bar's end without one.
    let first_at = starts.iter().copied().reduce(f64::min).unwrap_or(0.0);
    // What comes before the buttons: the Start button, and on a horizontal
    // bar the search box and Task View as well, as far as the list begins.
    // `edge` is where the last of them ends.
    let leading: Vec<(IDependencyObject, Rect)> = leading
        .into_iter()
        .filter(|(_, slot)| comes_before(*slot, axis, first_at, list_at))
        .collect();
    // Not past where the list begins, whatever XAML's single precision makes of the two.
    let edge = leading.iter().map(|(_, slot)| axis.at(*slot) + axis.length(*slot)).reduce(f64::max).unwrap_or(0.0).min(list_at);
    // How long that part is: what the native layout is given room for, from
    // the bar's Start end.
    let before_len = (edge - first_at).max(0.0);
    let (begin, shift) = begins(edge, first_at, along - tray_len, pitch, total);
    let window = Window::new(begin, (along - tray_len).max(begin), pitch);
    let running = buttons.iter().filter(|button| button.running()).count();

    // The tray goes back to the end of the bar as it is: the native layout put
    // it at the end of the room it was given. Before anything else, tray or no
    // buttons: without it the tray would be off the bar.
    if let Some((tray, _, len)) = tray.as_ref() {
        if let Ok(ui) = tray.cast::<IUIElement>() {
            let rect = axis.slot(along - *len, axis.stretch(final_size, *len));
            let _ = ui.Arrange(rect);
            moved.push((item_index(&repeater_items, tray), rect));
        }
    }
    // What comes before the buttons goes to the bar's Start end when the
    // buttons need the room there (see `begins`): a centered bar's own answer
    // to a list that outgrew its place.
    if shift != 0.0 {
        for (element, slot) in &leading {
            if let Ok(ui) = element.cast::<IUIElement>() {
                let rect = axis.shifted(*slot, shift);
                let _ = ui.Arrange(rect);
                moved.push((item_index(&repeater_items, element), rect));
            }
        }
    }
    let Some(window) = window else {
        return (items, moved);
    };
    // Nothing is handed over to the "..." button: the mod shows every button
    // itself. It gets the off-screen slot, whatever the native layout did
    // with it before its first measure with room.
    if let Some((overflow, desired)) = overflow {
        if let Ok(ui) = overflow.cast::<IUIElement>() {
            let _ = ui.Arrange(Axis::parked(desired));
        }
    }

    let seen_now: Vec<(i32, bool)> = buttons.iter().map(|button| (button.item, button.running())).collect();
    let shown_now = shown(&buttons);
    let active_now = if config.follow_active {
        active(buttons.iter().map(|button| (&button.item, button.indicator)), axis)
    } else {
        Vec::new()
    };
    let now = unsafe { GetTickCount64() };
    let (offset, drawn, log_it, brought, followed, active_line, indicators_line, ask, arrow_state) = {
        let mut bars = crate::lock(&BARS);
        let known = bars.iter().position(|bar| bar.repeater == repeater);
        let seen_before = match known {
            Some(at) => std::mem::take(&mut bars[at].seen),
            None => {
                bars.push(Bar {
                    repeater,
                    hwnd: 0,
                    thread: GetCurrentThreadId(),
                    axis,
                    window,
                    length: along,
                    across: axis.across(final_size),
                    tray: tray_len,
                    before: before_len,
                    buttons: total,
                    offset: 0.0,
                    drawing: Drawing::at(0.0),
                    seen: Vec::new(),
                    active: Vec::new(),
                    wake: 0,
                    quiet: 0,
                    active_logged: 0,
                    indicators: Vec::new(),
                    logged: 0,
                    indicators_logged: 0,
                    arrows: arrows::State::default(),
                });
                Vec::new()
            }
        };
        let last = bars.len() - 1;
        let bar = &mut bars[known.unwrap_or(last)];
        let was_moving = bar.drawing.moving.is_some();
        // A program that started since the last arrangement is brought into
        // view. The window is left where it is for everything else: a button
        // that joins the list further down is no reason to go and look for it.
        let mut brought = Vec::new();
        for (ordinal, button) in buttons.iter().enumerate() {
            if started(button.item, button.running(), &seen_before) {
                let target = window.show(ordinal as i32, bar.offset, total);
                aim(bar, window, target, total, &config, now);
                brought.push(button.item);
            }
        }
        // One of the looks after the active window changed (see `foreground`):
        // its button is brought into view if it isn't in it. An arrangement
        // for any other reason doesn't follow it: the user may have scrolled
        // away on purpose.
        let looked = bar.wake > 0;
        bar.wake = bar.wake.saturating_sub(1);
        let mut followed = None;
        let mut active_line = None;
        if looked && active_now != bar.active {
            if bar.active_logged < ACTIVE_CHANGES_LOGGED {
                bar.active_logged += 1;
                active_line = Some(format!("{active_now:?} (was {:?})", bar.active));
            }
            let found = buttons.iter().enumerate().find(|(_, button)| active_now.contains(&button.item));
            if let Some((ordinal, button)) = found {
                if window.place(ordinal as i32, bar.drawing.drawn).is_none() {
                    let target = window.show(ordinal as i32, bar.offset, total);
                    aim(bar, window, target, total, &config, now);
                    followed = Some(button.item);
                }
            }
        }
        bar.active = active_now;
        if bar.hwnd == 0 {
            bar.hwnd = bar_window(bar.thread, final_size);
        }
        bar.axis = axis;
        bar.window = window;
        bar.length = along;
        bar.across = axis.across(final_size);
        bar.tray = tray_len;
        bar.before = before_len;
        bar.thread = GetCurrentThreadId();
        bar.buttons = total;
        // The list may have grown shorter under the window.
        let target = bar.offset;
        aim(bar, window, target, total, &config, now);
        // What is drawn now of a move, and when to draw it again: or a later
        // look at the active window, if one is still owed.
        let ask = bar.drawing.advance(now, config.animation_ms).or_else(|| (bar.wake > 0).then_some(LOOK_LATER_MILLIS));
        bar.logged += 1;
        bar.seen = seen_now;
        let indicators_line = (shown_now != bar.indicators && bar.indicators_logged < INDICATORS_LOGGED).then(|| {
            bar.indicators_logged += 1;
            shown_text(&shown_now)
        });
        bar.indicators = shown_now;
        // A frame in the middle of a move, or a look that found nothing to do,
        // says nothing: the wheel, or what brought a button into view, already
        // did. Every fiftieth of them does, so that it can be seen they go on.
        let frame = was_moving && ask == Some(FRAME_MILLIS);
        let muted = frame || (looked && followed.is_none());
        let log_it = bar.logged <= ARRANGEMENTS_LOGGED || !muted || bar.quiet.is_multiple_of(50);
        bar.quiet += u64::from(muted);
        // The arrows at the ends of the list follow what is drawn. Whether
        // they are up at all is seen to outside a layout pass: when the
        // settings change their mind, or they should be up and aren't.
        let setting = config.overflow_arrows;
        let arrows_pending = bar.arrows.pending
            || setting != bar.arrows.wanted
            || (setting && bar.arrows.up.is_none() && !bar.arrows.refused);
        bar.arrows.wanted = setting;
        bar.arrows.pending = arrows_pending;
        bar.arrows.shown = arrows::ends(window, bar.drawing.drawn, total);
        bar.arrows.places = arrows::places(axis, window, bar.across);
        (
            bar.offset,
            bar.drawing.drawn,
            log_it,
            brought,
            followed,
            active_line,
            indicators_line,
            ask,
            bar.arrows.clone(),
        )
    };
    // The frames of a move, a later look at the active window, or the arrows
    // to be put up or taken down.
    if let Some(millis) = ask.or(arrow_state.pending.then_some(1)) {
        later(millis);
    }
    // The arrows follow what is drawn. What they were last set to stays with
    // the bar: the copy they are drawn through is gone with the arrangement.
    if let Some(mut up) = arrow_state.up.clone() {
        let mut look = arrow_state.look;
        let changed = unsafe { arrows::drawn(&mut up, &mut look, axis, arrow_state.shown, arrow_state.places) };
        if let Some(bar) = crate::lock(&BARS).iter_mut().find(|bar| bar.repeater == repeater) {
            bar.arrows.look = look;
        }
        for (end, changed) in ENDS.into_iter().zip(changed) {
            if changed.is_some_and(|changed| changed.seen) {
                crate::log_info!(
                    "arrows: the {} arrow {}",
                    if end == End::Before { "first" } else { "last" },
                    if arrow_state.shown.at(end) { "comes out" } else { "goes back in" }
                );
            }
        }
    }
    if let Some(line) = active_line {
        crate::log_info!("flow: the active window's button is now {line}");
    }
    set_flag(FLAG_FLOW);

    let mut text = String::new();
    let mut shown_count = 0;
    for (ordinal, button) in buttons.iter().enumerate() {
        let placed = window.place(ordinal as i32, drawn);
        shown_count += usize::from(placed.is_some());
        // Drawn as long as the others, whatever it asked for.
        let size = axis.stretch(button.desired, pitch);
        let rect = placed.map_or_else(|| Axis::parked(size), |at| axis.slot(at, size));
        if let Ok(ui) = button.element.cast::<IUIElement>() {
            let _ = ui.Arrange(rect);
            moved.push((button.item, rect));
        }
        if log_it {
            text.push_str(&format!(
                " {}{}:{}",
                button.item,
                if button.running() { "+" } else { "-" },
                placed.map(|at| format!("{at:.0}")).unwrap_or_else(|| "-".into())
            ));
        }
    }
    let others_text = if others.is_empty() {
        String::new()
    } else if shift == 0.0 {
        format!(" (and {others:?} left where the native layout put them)")
    } else {
        format!(" (and {others:?} moved with what comes before the buttons)")
    };
    let brought_text = if brought.is_empty() {
        String::new()
    } else {
        format!("; brought into view: {brought:?}")
    };
    let followed_text = followed.map_or_else(String::new, |item| format!("; the active window's button {item} brought into view"));
    let before_text = if shift == 0.0 {
        String::new()
    } else {
        format!("; what comes before the buttons moved {shift:.0} to the bar's start end")
    };
    let moving_text = if drawn == offset { String::new() } else { format!(" (drawn at {drawn:.0})") };
    let laid_out = total as usize + usize::from(tray.is_some()) + usize::from(!leading.is_empty());
    let missing = (items as usize).saturating_sub(laid_out);
    // An arrangement says what it did when the bar is new to the log or
    // something happened; scrolling alone is the wheel's line. A line per
    // notch was a write to the disk on the bar's thread at every notch.
    let shape = Shape {
        items: i64::from(items),
        missing: missing as i64,
        buttons: total as i64,
        running: running as i64,
        recycled: recycled as i64,
        pitch: pitch as i64,
        start: window.start.round() as i64,
        end: window.end.round() as i64,
        fits: window.capacity() as i64,
    };
    let eventful = !brought.is_empty() || followed.is_some();
    let speak = {
        let mut last = crate::lock(&LAST_SHAPE);
        let speak = says_something(*last, shape, eventful);
        *last = Some(shape);
        speak
    };
    if speak && log_it {
        crate::log_info!(
            "flow: {items} items ({missing} with no button), {total} buttons ({running} running), {recycled} handed back, pitch {pitch}, window {:.0}..{:.0} fits {}, offset {:.0}{moving_text}: {shown_count} shown{others_text}{brought_text}{followed_text}{before_text}\n     {text}",
            window.start,
            window.end,
            window.capacity(),
            offset
        );
    } else if speak {
        crate::log_info!(
            "flow: {items} items ({missing} with no button), {total} buttons ({running} running), {recycled} handed back, pitch {pitch}, window {:.0}..{:.0} fits {}, offset {:.0}{moving_text}: {shown_count} shown{others_text}{brought_text}{followed_text}{before_text}",
            window.start,
            window.end,
            window.capacity(),
            offset
        );
    }
    if let Some(line) = indicators_line {
        crate::log_info!("flow: indicators changed:{line}");
    }
    (items, moved)
}

/// How many turns of the wheel are logged before only every fiftieth is.
const WHEELS_LOGGED: u32 = 40;
static WHEEL_LOGS: AtomicU32 = AtomicU32::new(0);

/// Where `notches` of the wheel ask the window to go from `offset`, each
/// notch moving it `by`. A notch up brings buttons closer to the Start button,
/// so the window goes back. A tilted wheel (`tilt`) is a horizontal bar's
/// only, and is counted the other way round: its count grows to the right
/// (WM_MOUSEHWHEEL), and tilted that way the list moves left, as a page
/// scrolled sideways does.
fn turned(offset: f64, notches: i32, tilt: bool, by: f64) -> f64 {
    let toward_start = if tilt { notches.saturating_neg() } else { notches };
    offset - f64::from(toward_start) * by
}

/// A wheel turned `notches` over the bar on XAML thread `thread`, the pointer
/// at `point` on the screen. A tilted wheel (`tilt`) is a horizontal bar's
/// only. The repeater to arrange again, if the window moved.
pub fn wheel(thread: u32, point: POINT, notches: i32, tilt: bool) -> Option<KeptRef> {
    if notches == 0 {
        return None;
    }
    let count = WHEEL_LOGS.fetch_add(1, Ordering::Relaxed) + 1;
    let log_it = count <= WHEELS_LOGGED || count.is_multiple_of(50);
    let mut bars = crate::lock(&BARS);
    let Some(bar) = bars.iter_mut().find(|bar| bar.thread == thread && bar.takes(tilt) && unsafe { bar.holds(point) }) else {
        if log_it {
            crate::log_info!("wheel #{count}: no bar on thread {thread} under ({},{})", point.x, point.y);
        }
        return None;
    };
    let config = config::current();
    let before = bar.drawing.drawn;
    // A notch up brings buttons closer to the Start button: the window goes
    // back. With the wheel inverted in the settings, a notch down does.
    let notches = if config.invert { -notches } else { notches };
    let by = f64::from(config.buttons_per_notch) * bar.window.pitch;
    aim(bar, bar.window, turned(bar.offset, notches, tilt, by), bar.buttons, &config, unsafe { GetTickCount64() });
    let moved = bar.drawing.drawn != before || bar.drawing.moving.is_some();
    if log_it {
        let (x, y) = unsafe { bar.place(point) };
        crate::log_info!(
            "wheel #{count}: {notches} notch(es) at ({x:.0},{y:.0}) over the bar: offset {before:.0} -> {:.0}, {} buttons, {} fit",
            bar.offset,
            bar.buttons,
            bar.window.capacity()
        );
    }
    moved.then_some(bar.repeater)
}

/// A click at `point` on the screen over a bar on XAML thread `thread`: on one
/// of its arrows, the window goes straight to the end of the list it points
/// at. The repeater to arrange again, if it moved.
pub fn click(thread: u32, point: POINT) -> Option<KeptRef> {
    let mut bars = crate::lock(&BARS);
    let bar = bars.iter_mut().find(|bar| bar.thread == thread && bar.arrows.up.is_some() && unsafe { bar.holds(point) })?;
    let (x, y) = unsafe { bar.place(point) };
    let end = ENDS.into_iter().find(|end| arrows::holds(bar.arrows.places[end.index()], bar.arrows.shown.at(*end), x, y))?;
    let config = config::current();
    let before = bar.offset;
    let target = arrows::leap(bar.window, bar.buttons, end);
    aim(bar, bar.window, target, bar.buttons, &config, unsafe { GetTickCount64() });
    crate::log_info!(
        "arrows: a click on the {} arrow at ({x:.0},{y:.0}): offset {before:.0} -> {:.0}",
        if end == End::Before { "first" } else { "last" },
        bar.offset
    );
    (bar.offset != before || bar.drawing.moving.is_some()).then_some(bar.repeater)
}

/// Puts the arrows up, or takes them down, where the settings changed their
/// mind about them: for the bars of XAML thread `thread`, outside any layout
/// pass (which an arrangement is). The repeaters of the bars that were seen
/// to, to arrange again.
pub fn attend(thread: u32) -> Vec<KeptRef> {
    let mut again = Vec::new();
    loop {
        // One bar at a time, and nothing held while XAML is called.
        let seen = crate::lock(&BARS).iter_mut().find(|bar| bar.thread == thread && bar.arrows.pending).map(|bar| {
            bar.arrows.pending = false;
            (bar.repeater, bar.axis, bar.across, bar.arrows.wanted, bar.arrows.refused, std::mem::take(&mut bar.arrows.up))
        });
        let Some((repeater, axis, across, setting, refused, up)) = seen else {
            break;
        };
        let (up, refused) = see_to(&repeater, axis, across, setting, refused, up);
        if let Some(bar) = crate::lock(&BARS).iter_mut().find(|bar| bar.repeater == repeater) {
            // Up before and not now, or the other way: the bar arranges again.
            if bar.arrows.up.is_some() != up.is_some() {
                again.push(bar.repeater);
                // Arrows newly up were never set anything.
                bar.arrows.look = [Look::HIDDEN; ARROWS];
            }
            bar.arrows.up = up;
            bar.arrows.refused = refused;
        }
    }
    again
}

/// What becomes of a bar's arrows once the settings are looked at: `setting`
/// is what they say, `refused` whether the arrows were given up on (the
/// taskbar's tree isn't one they fit, or the host didn't get past putting
/// them up), which lasts until they are turned off and on again. They are
/// given back with the refusal as it stands.
fn see_to(repeater: &KeptRef, axis: Axis, across: f64, setting: bool, refused: bool, up: Option<arrows::Attached>) -> (Option<arrows::Attached>, bool) {
    if !setting {
        if let Some(up) = up {
            // Off by someone's will: the last try is no fault to remember.
            arrows::given_up(&crate::log::dir());
            unsafe { up.take_down() };
            crate::log_info!("arrows: taken down");
        }
        return (None, false);
    }
    if refused || up.is_some() {
        return (up, refused);
    }
    let dir = crate::log::dir();
    if !arrows::may_try(&dir) {
        arrows::given_up(&dir);
        crate::log_error!("arrows: the host started over while they were being put up: off until turned off and on again");
        return (None, true);
    }
    let Some(element) = repeater.get::<IDependencyObject>() else {
        return (None, true);
    };
    match unsafe { arrows::put_up(element, axis, across) } {
        Ok(up) => {
            arrows::trying(&dir);
            (Some(up), false)
        }
        Err(why) => {
            arrows::given_up(&dir);
            crate::log_error!("arrows: not put up: {why}");
            (None, true)
        }
    }
}

/// The mod is stopping: the arrows of the bars on XAML thread `thread` come
/// out of the taskbar, which would keep them as they last were. Runs on that
/// thread, from the message hook.
pub fn withdraw(thread: u32) {
    let taken: Vec<arrows::Attached> = crate::lock(&BARS)
        .iter_mut()
        .filter(|bar| bar.thread == thread)
        .filter_map(|bar| std::mem::take(&mut bar.arrows.up))
        .collect();
    if taken.is_empty() {
        return;
    }
    // The mod's own will, not a fall: the last try is no fault to remember.
    arrows::given_up(&crate::log::dir());
    for up in taken {
        unsafe { up.take_down() };
    }
    crate::log_info!("arrows: taken down on thread {thread}: the mod is stopping");
}

/// The XAML threads whose bars have arrows up: the ones to tell before the
/// hook that tells them is gone.
pub fn threads_with_arrows() -> Vec<u32> {
    crate::lock(&BARS).iter().filter(|bar| bar.arrows.up.is_some()).map(|bar| bar.thread).collect()
}

/// Whether any bar still has arrows up.
pub fn arrows_up() -> bool {
    crate::lock(&BARS).iter().any(|bar| bar.arrows.up.is_some())
}

/// The bar is gone (its repeater left the tree): nothing left to scroll.
pub fn forget(repeater: KeptRef) {
    let arrows = {
        let mut bars = crate::lock(&BARS);
        bars.iter().position(|bar| bar.repeater == repeater).and_then(|at| std::mem::take(&mut bars[at].arrows.up))
    };
    // The panel they were added to goes with the list. Their references are
    // let go once the tree walk reporting the removal is over.
    if let Some(up) = arrows {
        crate::release::later(move || unsafe { up.take_down() });
    }
    let mut bars = crate::lock(&BARS);
    bars.retain(|bar| bar.repeater != repeater);
    if bars.is_empty() {
        clear_flag(FLAG_FLOW);
    }
}

/// What an arrangement's summary line says of the bar, without where it is
/// scrolled to: the line is written when this changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    pub items: i64,
    pub missing: i64,
    pub buttons: i64,
    pub running: i64,
    pub recycled: i64,
    pub pitch: i64,
    pub start: i64,
    pub end: i64,
    pub fits: i64,
}

/// Whether an arrangement's summary goes in the log: when the bar's shape is
/// new, or something happened (a button brought into view, the active
/// window's followed). A turn of the wheel alone is the wheel's line.
pub(crate) fn says_something(last: Option<Shape>, now: Shape, eventful: bool) -> bool {
    eventful || last != Some(now)
}

/// How long the last arrangement took reading the bar, in microseconds (see
/// the arrange hook's timing).
pub static LAST_SCAN_MICROS: AtomicU64 = AtomicU64::new(0);

/// The shape the last summary line described.
static LAST_SHAPE: Mutex<Option<Shape>> = Mutex::new(None);

#[cfg(test)]
mod tests {
    use super::*;

    fn shape() -> Shape {
        Shape { items: 42, missing: 12, buttons: 28, running: 8, recycled: 2, pitch: 44, start: 55, end: 1328, fits: 28 }
    }

    #[test]
    fn the_summary_is_written_when_the_bar_changes_not_when_it_scrolls() {
        assert!(says_something(None, shape(), false), "the first one");
        assert!(!says_something(Some(shape()), shape(), false), "the same bar, scrolled or not");
        assert!(says_something(Some(shape()), Shape { running: 9, ..shape() }, false), "one more running");
        assert!(says_something(Some(shape()), Shape { fits: 27, ..shape() }, false), "the window shrank");
        assert!(says_something(Some(shape()), shape(), true), "a button brought into view");
    }

    /// The stretch of a 1728-pixel-tall bar, as this machine's has it.
    fn window() -> Window {
        Window::new(55.0, 1360.0, 44.0).unwrap()
    }

    /// The bar as this machine's has it, 48 by 1728.
    const BAR: Size = Size { Width: 48.0, Height: 1728.0 };

    #[test]
    fn as_many_buttons_fit_as_the_stretch_holds() {
        assert_eq!(window().capacity(), 29);
        assert_eq!(Window::new(55.0, 1360.0, 0.0), None, "no button, no window");
        assert_eq!(Window::new(1360.0, 55.0, 44.0), None, "a stretch of nothing");
    }

    #[test]
    fn the_window_starts_at_the_first_button_and_never_leaves_the_list() {
        let window = window();
        assert_eq!(window.settle(0.0, 34), 0.0);
        assert_eq!(window.settle(-500.0, 34), 0.0);
        assert_eq!(window.settle(f64::MIN, 34), 0.0);
        // 34 buttons, 29 of them fit: five can be scrolled past, by whole buttons.
        assert_eq!(window.settle(1000.0, 34), 5.0 * 44.0);
        assert_eq!(window.settle(30.0, 34), 0.0, "less than a button is nothing");
        assert_eq!(window.settle(30.0 + 44.0, 34), 44.0);
        assert_eq!(window.settle(f64::MAX, 34), 5.0 * 44.0);
        assert_eq!(window.settle(f64::MAX, 10), 0.0, "fewer buttons than fit: nothing to scroll");
    }

    #[test]
    fn only_whole_buttons_inside_the_stretch_are_shown() {
        let window = window();
        assert_eq!(window.place(0, 0.0), Some(55.0));
        assert_eq!(window.place(28, 0.0), Some(55.0 + 28.0 * 44.0));
        assert_eq!(window.place(29, 0.0), None, "would run into the tray");

        // At the end of 34 buttons: the last 29 are in, the first five out.
        let offset = window.settle(f64::MAX, 34);
        assert_eq!(window.place(4, offset), None);
        assert_eq!(window.place(5, offset), Some(55.0));
        assert_eq!(window.place(33, offset), Some(55.0 + 28.0 * 44.0));
    }

    #[test]
    fn the_wheel_moves_the_window_by_whole_buttons_and_no_further() {
        let window = window();
        let one_notch = 3.0 * 44.0;
        assert_eq!(window.settle(0.0 - one_notch, 34), 0.0, "up at the top: nothing");
        assert_eq!(window.settle(44.0 + one_notch, 34), 44.0 + one_notch);
        assert_eq!(window.settle(5.0 * 44.0 + one_notch, 34), 5.0 * 44.0, "down at the end: nothing");
    }

    #[test]
    fn a_program_that_started_is_brought_into_view_by_the_least_move() {
        let window = window();
        // 40 buttons, 29 in view at a time.
        assert_eq!(window.show(3, 0.0, 40), 0.0, "in view already: nothing moves");
        assert_eq!(window.show(39, 0.0, 40), 11.0 * 44.0, "far below the end: the last one in view");
        assert!(window.place(39, 11.0 * 44.0).is_some());
        assert_eq!(window.show(2, 11.0 * 44.0, 40), 2.0 * 44.0, "above the window: the first one in view");
        assert_eq!(window.show(39, 0.0, 29), 0.0, "everything fits: nowhere to go");
    }

    #[test]
    fn the_running_buttons_come_first_and_each_group_keeps_the_taskbar_s_order() {
        let mut list = vec![(1, true), (3, false), (4, true), (5, false), (2, true)];
        list.sort_by_key(|(item, running)| rank(*item, *running, true));
        assert_eq!(list, vec![(1, true), (2, true), (4, true), (3, false), (5, false)]);
    }

    #[test]
    fn without_running_first_the_taskbar_s_order_is_the_mod_s() {
        let mut list = vec![(4, true), (1, false), (3, false), (2, true)];
        list.sort_by_key(|(item, running)| rank(*item, *running, false));
        assert_eq!(list, vec![(1, false), (2, true), (3, false), (4, true)]);
    }

    #[test]
    fn the_active_window_s_button_is_the_running_one_with_the_long_indicator() {
        let short = Some(Indicator { visibility: VISIBILITY_VISIBLE, opacity: 1.0, size: Size { Width: 5.5, Height: 9.0 } });
        let long = Some(Indicator { visibility: VISIBILITY_VISIBLE, opacity: 1.0, size: Size { Width: 5.5, Height: 18.5 } });
        let (one, two, three, four) = (1, 2, 3, 4);
        assert_eq!(active([(&one, short), (&two, long), (&three, short), (&four, None)].into_iter(), Axis::Vertical), vec![2]);
        // Along a horizontal bar it is the indicator's width that counts: there, nothing stands out.
        assert_eq!(active([(&one, short), (&two, long)].into_iter(), Axis::Horizontal), Vec::<i32>::new());
        assert!(active([(&one, short), (&two, short)].into_iter(), Axis::Vertical).is_empty(), "all alike: no window is marked active");
        assert!(active([(&one, short)].into_iter(), Axis::Vertical).is_empty(), "one running button: nothing to tell it from");
        assert!(active([(&one, None)].into_iter(), Axis::Vertical).is_empty(), "nothing running");
    }

    #[test]
    fn a_move_eases_out() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.25) > 0.5, "a quarter of the time, more than half the way");
        assert!(ease_out(0.25) < ease_out(0.5) && ease_out(0.5) < ease_out(0.75));
    }

    #[test]
    fn a_move_is_drawn_from_where_the_window_is_to_where_it_goes() {
        let mut drawing = Drawing::at(0.0);
        drawing.aim(132.0, 1000, 0);
        assert_eq!(drawing, Drawing::at(132.0), "no animation asked for: a jump");

        drawing.aim(0.0, 2000, 150);
        assert_eq!(drawing.advance(2000, 150), Some(FRAME_MILLIS), "the move has just begun");
        assert_eq!(drawing.drawn, 132.0, "nothing of it drawn yet");
        // Asked for the same place again on the way, as every arrangement
        // does: the move goes on from where and when it was.
        drawing.aim(0.0, 2020, 150);
        assert_eq!(drawing.moving, Some(Moving { from: 132.0, target: 0.0, since: 2000 }));
        drawing.advance(2075, 150);
        let halfway = drawing.drawn;
        assert!(halfway > 0.0 && halfway < 66.0, "quick to start: past the middle at half the time ({halfway})");

        // Told to go elsewhere on the way: from where it is drawn now.
        drawing.aim(132.0, 2076, 150);
        assert_eq!(drawing.moving, Some(Moving { from: halfway, target: 132.0, since: 2076 }));
        assert_eq!(drawing.advance(2076, 150), Some(FRAME_MILLIS));
        assert_eq!(drawing.drawn, halfway);
        assert_eq!(drawing.advance(2300, 150), None, "the move is over");
        assert_eq!(drawing, Drawing::at(132.0));
        assert_eq!(drawing.advance(2400, 150), None, "nothing moves: nothing is asked for");

        // Animation turned off on the way: the window lands at once.
        drawing.aim(0.0, 2400, 150);
        assert_eq!(drawing.advance(2410, 0), None);
        assert_eq!(drawing, Drawing::at(0.0));
    }

    #[test]
    fn only_a_running_button_that_was_not_running_before_is_a_program_that_started() {
        let seen = [(1, true), (3, false), (4, false)];
        assert!(started(7, true, &seen), "a new button, running");
        assert!(started(4, true, &seen), "a pinned one whose program started");
        assert!(!started(1, true, &seen), "running before as well");
        assert!(!started(7, false, &seen), "only pinned: nothing opened");
        assert!(!started(1, true, &[]), "nothing was seen of this bar yet");
    }

    #[test]
    fn an_indicator_shows_a_running_program_only_when_it_can_be_seen() {
        let size = Size { Width: 3.0, Height: 6.0 };
        assert!(Indicator { visibility: VISIBILITY_VISIBLE, opacity: 1.0, size }.running());
        assert!(!Indicator { visibility: VISIBILITY_COLLAPSED, opacity: 1.0, size }.running(), "collapsed");
        assert!(!Indicator { visibility: VISIBILITY_VISIBLE, opacity: 0.0, size }.running(), "faded out");
        assert_eq!(Indicator { visibility: VISIBILITY_VISIBLE, opacity: 1.0, size }.describe(), " (1.00, 3x6)");
        assert_eq!(Indicator { visibility: VISIBILITY_COLLAPSED, opacity: 0.5, size }.describe(), " (0.50, collapsed, 3x6)");
    }

    #[test]
    fn the_pointer_s_place_along_the_bar_is_told_by_the_bar_s_axis() {
        assert_eq!(Axis::Vertical.parts((48.0, 1728.0)), (1728.0, 48.0));
        assert_eq!(Axis::Horizontal.parts((48.0, 1728.0)), (48.0, 1728.0));
        assert_eq!(Axis::Vertical.across(BAR), 48.0);
    }

    #[test]
    fn a_bar_s_window_is_known_by_its_size() {
        assert!(same_size(BAR, BAR));
        assert!(same_size(Size { Width: 48.6, Height: 1728.4 }, BAR), "close enough: XAML's numbers are single precision");
        assert!(!same_size(Size { Width: 48.0, Height: 1040.0 }, BAR), "another display's bar");
    }

    #[test]
    fn room_is_added_along_the_bar_and_never_taken_away() {
        assert_eq!(Axis::Vertical.stretch(BAR, 3592.0), Size { Width: 48.0, Height: 3592.0 });
        assert_eq!(Axis::Horizontal.stretch(BAR, 100.0), Size { Width: 100.0, Height: 1728.0 }, "across the bar is not the mod's");
    }

    #[test]
    fn nothing_is_told_to_a_layout_without_a_context() {
        // No context to count the items of: the bar as it is, so the layout is none the wiser.
        assert_eq!(unsafe { room(std::ptr::null_mut(), KeptRef::default(), BAR) }, BAR);
    }

    #[test]
    fn a_button_is_as_long_as_most_of_them_ask() {
        assert_eq!(common(vec![44.0, 48.5, 44.0, 44.0]), 44.0);
        assert_eq!(common(vec![48.5, 48.5, 44.0]), 48.5);
        assert_eq!(common(vec![40.0, 48.0]), 40.0, "a tie keeps the shorter");
        assert_eq!(common(vec![]), 0.0, "no button");
    }

    #[test]
    fn what_the_layout_asked_for_is_fitted_back_into_the_bar() {
        let asked = Size { Width: 48.0, Height: 3592.0 };
        assert_eq!(fitted(asked, BAR), BAR);
        assert_eq!(fitted(Size { Width: 40.0, Height: 1600.0 }, BAR), Size { Width: 40.0, Height: 1600.0 }, "smaller asks are kept");
        let endless = Size { Width: f32::INFINITY, Height: f32::INFINITY };
        assert_eq!(fitted(endless, BAR), endless, "what can't be measured can't be fitted");
        assert_eq!(fitted(Size { Width: -1.0, Height: 10.0 }, BAR), Size { Width: 0.0, Height: 10.0 });
    }

    #[test]
    fn a_tilt_to_the_right_shows_what_is_to_the_right_of_the_list() {
        let notch = 3.0 * 44.0;
        // A notch up brings buttons closer to the Start button: the window
        // goes back, whatever way the bar runs.
        assert_eq!(turned(5.0 * 44.0, 1, false, notch), 2.0 * 44.0, "a notch up");
        assert_eq!(turned(2.0 * 44.0, -2, false, notch), 8.0 * 44.0, "two notches down");
        // A tilt is counted the other way round (WM_MOUSEHWHEEL's delta grows
        // to the right): tilted to the right, the list moves left, as a page
        // scrolled sideways does. Tilted to the left, closer to the Start.
        assert_eq!(turned(5.0 * 44.0, 1, true, notch), 8.0 * 44.0, "a tilt to the right");
        assert_eq!(turned(5.0 * 44.0, -1, true, notch), 2.0 * 44.0, "a tilt to the left");
        // Past either end is left for the window to settle, where the list is known.
        assert_eq!(turned(0.0, 1, false, notch), -notch, "a notch up at the very top asks for less than nothing");
    }

    #[test]
    fn a_bar_is_known_by_which_way_it_is_long() {
        assert_eq!(Axis::of(BAR), Axis::Vertical, "48 by 1728: the Start button on top");
        assert_eq!(Axis::of(Size { Width: 1280.0, Height: 48.0 }), Axis::Horizontal, "1280 by 48: the Start button at the left");
    }

    /// The window is read off the native arrangement's slots along the bar: it
    /// runs from the Start button's far edge to the tray's. Along a horizontal
    /// bar a slot's length is its width, not its height.
    #[test]
    fn a_slot_is_read_along_the_bar_whichever_way_it_runs() {
        // A horizontal bar 1280 long: the Start button in the middle of it, the tray at the right end.
        let start = Rect { X: 300.0, Y: 0.0, Width: 60.0, Height: 48.0 };
        let tray = Rect { X: 1180.0, Y: 0.0, Width: 100.0, Height: 48.0 };
        let (axis, along) = (Axis::Horizontal, 1280.0);
        let begin = axis.at(start) + axis.length(start);
        let tray_len = axis.length(tray);
        assert_eq!((begin, tray_len), (360.0, 100.0));
        let stretch = Window::new(begin, (along - tray_len).max(begin), 44.0).unwrap();
        assert_eq!((stretch.start, stretch.end, stretch.capacity()), (360.0, 1180.0, 18));

        // The bar on this machine: the Start button 55 long on top, the tray 368 long at the bottom.
        let top = Rect { X: 0.0, Y: 0.0, Width: 48.0, Height: 55.0 };
        let bottom = Rect { X: 0.0, Y: 1360.0, Width: 48.0, Height: 368.0 };
        let begin = Axis::Vertical.at(top) + Axis::Vertical.length(top);
        let tray_len = Axis::Vertical.length(bottom);
        assert_eq!(
            Window::new(begin, (1728.0 - tray_len).max(begin), 44.0).unwrap(),
            window(),
            "the stretch as this machine's bar has it"
        );
    }

    /// What comes before the buttons is moved along the bar, not across it.
    #[test]
    fn what_comes_before_the_buttons_is_moved_along_the_bar() {
        // The Start button of a centered bar, 45 long, as Windows left it.
        let start = Rect { X: 760.8, Y: 0.0, Width: 44.8, Height: 48.0 };
        assert_eq!(
            Axis::Horizontal.shifted(start, -760.8),
            Rect { X: 0.0, Y: 0.0, Width: 44.8, Height: 48.0 },
            "to the left end of the bar"
        );
        let top = Rect { X: 0.0, Y: 0.0, Width: 48.0, Height: 55.0 };
        assert_eq!(Axis::Vertical.shifted(top, 0.0), top, "not moved: as it was");
        assert_eq!(
            Axis::Vertical.shifted(Rect { X: 0.0, Y: 100.0, Width: 48.0, Height: 55.0 }, -60.0),
            Rect { X: 0.0, Y: 40.0, Width: 48.0, Height: 55.0 },
            "up a vertical bar"
        );
    }

    /// A horizontal bar 1922 long, as a Windows Sandbox had it on 20/12/2026
    /// with its buttons centered: the Start button, a search box and Task View
    /// before the buttons, 312 long together; the tray 240 long at the right
    /// end. The numbers are rounded to halves, to compare them exactly.
    const WIDE: f64 = 1921.5;
    const BEFORE_TRAY: f64 = WIDE - 240.0;
    /// ...with two buttons, Windows centers the whole: the Start button at
    /// 760.5, the list beginning at 1072.5.
    const CENTERED_START: f64 = 760.5;
    const CENTERED_LIST: f64 = 1072.5;

    #[test]
    fn a_centered_bar_keeps_its_place_while_the_buttons_fit_after_it() {
        assert_eq!(begins(CENTERED_LIST, CENTERED_START, BEFORE_TRAY, 44.0, 2), (CENTERED_LIST, 0.0));
        // 13 fit between it and the tray (1681.5 - 1072.5 = 609).
        assert_eq!(begins(CENTERED_LIST, CENTERED_START, BEFORE_TRAY, 44.0, 13), (CENTERED_LIST, 0.0), "as many as fit");
    }

    /// On 20/12/2026, with 22 buttons the window had shrunk to 1653..1682:
    /// the Start button had drifted to the tray as the list grew, and no
    /// button was in view.
    #[test]
    fn a_centered_bar_goes_to_its_start_end_when_the_buttons_no_longer_fit_after_it() {
        // Fourteen don't fit after a Start button at 760.5: as Windows does when the centered list outgrows its room, the whole goes to the left end, and the buttons have all the room there is.
        assert_eq!(begins(CENTERED_LIST, CENTERED_START, BEFORE_TRAY, 44.0, 14), (312.0, -CENTERED_START));
        // However far along the list had drifted: the Start button's place decides.
        assert_eq!(begins(1652.5, 1340.5, BEFORE_TRAY, 44.0, 22), (312.0, -1340.5));
        assert!(Window::new(312.0, BEFORE_TRAY, 44.0).unwrap().capacity() >= 22, "and there they fit");
        // Past what the bar holds even then, it is still at the left end: the most buttons in view.
        assert_eq!(begins(CENTERED_LIST, CENTERED_START, BEFORE_TRAY, 44.0, 80), (312.0, -CENTERED_START));
    }

    #[test]
    fn a_bar_that_lines_its_buttons_up_from_its_end_moves_nothing() {
        // This machine's: the Start button on top, 55 long. The list overflows and everything stays.
        assert_eq!(begins(55.0, 0.0, 1360.0, 44.0, 80), (55.0, 0.0));
        assert_eq!(begins(55.0, 0.0, 1360.0, 44.0, 20), (55.0, 0.0));
        assert_eq!(begins(0.0, 0.0, 1360.0, 44.0, 20), (0.0, 0.0), "no Start button seen");
    }

    /// Only what lies between the Start button and the list is part of what
    /// comes before the buttons. The bar's own background, or anything that
    /// runs on past the list, is not: on 20/12/2026 it would have set the
    /// window's beginning past the end of the bar.
    #[test]
    fn only_what_lies_between_the_start_button_and_the_list_comes_before_the_buttons() {
        // The centered bar as Windows left it: the Start button, the search box, Task View, then the list.
        let (start, search, view, list) = (760.8, 805.6, 1028.8, 1072.8);
        let at = |x: f64, wide: f64| Rect { X: x as f32, Y: 0.0, Width: wide as f32, Height: 48.0 };
        assert!(comes_before(at(start, 44.8), Axis::Horizontal, start, list), "the Start button");
        assert!(comes_before(at(search, 224.0), Axis::Horizontal, start, list), "the search box, of the tray's class");
        assert!(comes_before(at(view, 44.0), Axis::Horizontal, start, list), "Task View");
        assert!(!comes_before(at(0.0, 1921.6), Axis::Horizontal, start, list), "the bar's background: over the whole of it");
        assert!(!comes_before(at(0.0, 500.0), Axis::Horizontal, start, list), "something before the Start button");
        assert!(!comes_before(Axis::parked(Size { Width: 44.0, Height: 48.0 }), Axis::Horizontal, start, list), "parked off the bar");
        assert!(comes_before(at(0.0, 55.0), Axis::Vertical, 0.0, 55.0), "this machine's Start button, on top: read along y");
    }
}
