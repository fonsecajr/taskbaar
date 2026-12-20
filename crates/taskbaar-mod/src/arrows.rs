//! The arrows that say the list goes on beyond what is seen.
//!
//! With buttons hidden before the window (above it along a vertical bar, to
//! its left along a horizontal one), a chevron at that edge of the list says
//! so; with buttons hidden after it, one at the other edge. A click on a
//! chevron goes straight to the end of the list it points at, the first button
//! or the last. The wheel is as it was.
//!
//! The chevrons are the mod's own elements: a canvas laid over the bar as the
//! last child of the panel the taskbar's list sits in (above the buttons, so a
//! click on a chevron is not the button's underneath), and in it two icons of
//! the taskbar's own symbol font. They are put up and taken down outside any
//! layout pass (`flow::attend`); where they are drawn is set from every
//! arrangement (`Attached::show`), as properties that only render again:
//! nothing in the tree is measured again for them.
//!
//! Putting elements into the taskbar's own tree is the one thing here that
//! could take the shell down if the tree isn't what it is taken for. So the
//! panel is asked what it is before anything is added to it, and the first
//! time the arrows are put up is written down (`trying`): a host that starts
//! over while that is still fresh didn't get past it, and the arrows stay off
//! until they are turned off and on again.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::thread::LocalKey;

use windows::Foundation::Rect;
use windows_core::{IInspectable, Interface, HSTRING};

use crate::flow::{Axis, Window};
use crate::kept::KeptRef;
use crate::xaml::{
    self, class_name, hstring_to_string, IActivationFactory, IDependencyObject, IFontIcon,
    IFrameworkElement, IPanel, ITranslateTransform, IUIElement, Raw,
};

/// How long an arrow is along the bar, in DIPs: the padding above a button's
/// icon, so the icon is not covered.
pub const BREADTH: f64 = 10.0;

/// How large the chevron is drawn, in DIPs. Larger than the arrow is long:
/// the chevron's ink is well under its em, and stays inside the arrow.
const DRAWN: f64 = 14.0;

/// How opaque a shown arrow is.
const OPAQUE: f64 = 0.8;

/// How long a host has to go on after the arrows were put up for its ending
/// to be no fault of theirs (see `may_try`).
const LATCH_MILLIS: u64 = 60_000;

/// An arrow at each end of the list.
pub(crate) const ARROWS: usize = 2;

/// The classes of the mod's own elements.
const CANVAS_CLASS: &str = "Windows.UI.Xaml.Controls.Canvas";
const FONT_ICON_CLASS: &str = "Windows.UI.Xaml.Controls.FontIcon";
const MOVE_CLASS: &str = "Windows.UI.Xaml.Media.TranslateTransform";

/// Which end of the list an arrow is at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// Before the first button in view.
    Before,
    /// After the last one in view.
    After,
}

impl End {
    /// The arrow's place among the two.
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Before => 0,
            Self::After => 1,
        }
    }
}

/// Both ends, in order.
pub(crate) const ENDS: [End; ARROWS] = [End::Before, End::After];

/// Which ends of the list have buttons out of view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ends {
    pub before: bool,
    pub after: bool,
}

impl Ends {
    /// Whether the arrow at `end` has buttons beyond it.
    pub(crate) fn at(self, end: End) -> bool {
        match end {
            End::Before => self.before,
            End::After => self.after,
        }
    }
}

/// Which ends of the list have buttons outside the window drawn at `drawn`.
pub fn ends(window: Window, drawn: f64, buttons: i32) -> Ends {
    // The first button's place tells of all before it, the last one's of all after.
    Ends {
        before: buttons > 0 && window.place(0, drawn).is_none(),
        after: buttons > 0 && window.place(buttons - 1, drawn).is_none(),
    }
}

/// The rect of the arrow at `end`, in the bar's own coordinates (DIPs).
pub fn rect(axis: Axis, window: Window, across: f64, end: End) -> Rect {
    let at = match end {
        End::Before => window.start,
        End::After => window.end - BREADTH,
    };
    match axis {
        Axis::Vertical => Rect {
            X: 0.0,
            Y: at as f32,
            Width: across as f32,
            Height: BREADTH as f32,
        },
        Axis::Horizontal => Rect {
            X: at as f32,
            Y: 0.0,
            Width: BREADTH as f32,
            Height: across as f32,
        },
    }
}

/// How long an arrow is across the bar, and along it: as wide as the bar and
/// as long as `BREADTH`, whichever way the bar runs.
fn foot(axis: Axis, across: f64) -> (f64, f64) {
    match axis {
        Axis::Vertical => (across, BREADTH),
        Axis::Horizontal => (BREADTH, across),
    }
}

/// The chevron of the arrow at `end`, from the taskbar's symbol font
/// (Segoe Fluent Icons): it points where the hidden buttons are. The codes
/// are as that font draws them: E70D down, E70E up, E76B left, E76C right.
pub fn chevron(axis: Axis, end: End) -> &'static str {
    match (axis, end) {
        (Axis::Vertical, End::Before) => "\u{E70E}",
        (Axis::Vertical, End::After) => "\u{E70D}",
        (Axis::Horizontal, End::Before) => "\u{E76B}",
        (Axis::Horizontal, End::After) => "\u{E76C}",
    }
}

/// The window's place after a click on the arrow at `end`: straight to the
/// end of the list it points at, the first button or the last, wherever the
/// window was.
pub fn leap(window: Window, buttons: i32, end: End) -> f64 {
    // `settle` takes what no list has as one end of it.
    let asked = match end {
        End::Before => f64::NEG_INFINITY,
        End::After => f64::INFINITY,
    };
    window.settle(asked, buttons)
}

/// Whether a point of the bar (in DIPs from its corner) is on an arrow.
pub fn holds(arrow: Rect, shown: bool, x: f64, y: f64) -> bool {
    shown
        && x >= f64::from(arrow.X)
        && x < f64::from(arrow.X + arrow.Width)
        && y >= f64::from(arrow.Y)
        && y < f64::from(arrow.Y + arrow.Height)
}

/// The file that says the arrows were put up, and when.
fn latch(dir: &Path) -> PathBuf {
    dir.join("arrows.try")
}

/// Whether the arrows may be put up: not while the last time they were is
/// still fresh and the host is starting over (see the module's note). A try
/// long past is no fault of theirs, and is forgotten.
pub fn may_try(dir: &Path) -> bool {
    may_try_as(dir, this_host())
}

/// This host, as the latch names it.
fn this_host() -> u32 {
    unsafe { windows::Win32::System::Threading::GetCurrentProcessId() }
}

/// `may_try` for host `pid`. A fresh try of this very host (a second bar's,
/// on another monitor) is no host that started over.
fn may_try_as(dir: &Path, pid: u32) -> bool {
    let Ok(meta) = std::fs::metadata(latch(dir)) else {
        return true;
    };
    let ours = std::fs::read_to_string(latch(dir)).ok().and_then(|text| text.trim().parse::<u32>().ok()) == Some(pid);
    if ours {
        return true;
    }
    let fresh = meta
        .modified()
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age.as_millis() < LATCH_MILLIS as u128);
    if fresh {
        false
    } else {
        let _ = std::fs::remove_file(latch(dir));
        true
    }
}

/// Notes that the arrows are being put up, and by which host.
pub fn trying(dir: &Path) {
    trying_as(dir, this_host());
}

fn trying_as(dir: &Path, pid: u32) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(latch(dir), pid.to_string());
}

/// Notes that the arrows are off by someone's will: the last try is forgotten.
pub fn given_up(dir: &Path) {
    let _ = std::fs::remove_file(latch(dir));
}

thread_local! {
    /// Activation factories of the mod's own elements, as kept addresses (see `xaml`).
    static CANVAS: Cell<usize> = const { Cell::new(0) };
    static FONT_ICON: Cell<usize> = const { Cell::new(0) };
    static MOVE: Cell<usize> = const { Cell::new(0) };
}

/// What became of a call: why it failed, if it did.
fn did(hr: xaml::HRESULT, what: &str) -> Result<(), String> {
    hr.ok().map_err(|err| format!("{what}: {err:?}"))
}

/// A new element of `class`, made on this thread: why not, if none was.
fn made(cache: &'static LocalKey<Cell<usize>>, class: &str) -> Result<IInspectable, String> {
    let factory = cache
        .with(|cache| xaml::factory::<IActivationFactory>(cache, class))
        .ok_or_else(|| format!("{class} has no factory here"))?;
    let mut raw: Raw = std::ptr::null_mut();
    did(
        unsafe { factory.ActivateInstance(&mut raw) },
        &format!("{class} can't be made"),
    )?;
    // Out parameters hand ownership over.
    if raw.is_null() {
        Err(format!("{class} came out as nothing"))
    } else {
        Ok(unsafe { IInspectable::from_raw(raw) })
    }
}

/// A panel's `Children`: `Windows.Foundation.Collections.IVector`1` of
/// `Windows.UI.Xaml.UIElement`, as a panel hands it out (its
/// `UIElementCollection`). It is never asked for its identity, so no interface
/// is declared for it: it is used through the pointer the panel gave, with its
/// methods as the machine's `Windows.Foundation.winmd` orders them.
#[repr(C)]
struct Children {
    QueryInterface:
        unsafe extern "system" fn(Raw, *const windows_core::GUID, *mut Raw) -> xaml::HRESULT,
    AddRef: unsafe extern "system" fn(Raw) -> u32,
    Release: unsafe extern "system" fn(Raw) -> u32,
    GetIids: unsafe extern "system" fn(Raw, *mut u32, *mut Raw) -> xaml::HRESULT,
    GetRuntimeClassName: unsafe extern "system" fn(Raw, *mut Raw) -> xaml::HRESULT,
    GetTrustLevel: unsafe extern "system" fn(Raw, *mut i32) -> xaml::HRESULT,
    GetAt: unsafe extern "system" fn(Raw, u32, *mut Raw) -> xaml::HRESULT,
    Size: unsafe extern "system" fn(Raw, *mut u32) -> xaml::HRESULT,
    GetView: unsafe extern "system" fn(Raw, *mut Raw) -> xaml::HRESULT,
    /// `Boolean IndexOf(T value, UInt32& index)`: whether it was found is the
    /// last parameter, and the only word on it.
    IndexOf: unsafe extern "system" fn(Raw, Raw, *mut u32, *mut bool) -> xaml::HRESULT,
    SetAt: unsafe extern "system" fn(Raw, u32, Raw) -> xaml::HRESULT,
    InsertAt: unsafe extern "system" fn(Raw, u32, Raw) -> xaml::HRESULT,
    RemoveAt: unsafe extern "system" fn(Raw, u32) -> xaml::HRESULT,
    Append: unsafe extern "system" fn(Raw, Raw) -> xaml::HRESULT,
    RemoveAtEnd: unsafe extern "system" fn(Raw) -> xaml::HRESULT,
    Clear: unsafe extern "system" fn(Raw) -> xaml::HRESULT,
    GetMany: unsafe extern "system" fn(Raw, u32, u32, *mut Raw, *mut u32) -> xaml::HRESULT,
    ReplaceAll: unsafe extern "system" fn(Raw, u32, *mut Raw) -> xaml::HRESULT,
}

/// A panel's children, for as long as they are used: the pointer the panel
/// handed out (given back when this ends) and how many they are.
struct Borrowed {
    raw: Raw,
    table: &'static Children,
    count: u32,
}

impl Drop for Borrowed {
    fn drop(&mut self) {
        unsafe {
            (self.table.Release)(self.raw);
        }
    }
}

impl Borrowed {
    /// Appends `element` to the children.
    unsafe fn append(&self, element: Raw) -> xaml::HRESULT {
        unsafe { (self.table.Append)(self.raw, element) }
    }

    /// Takes `element` out of the children if it is among them: whether it
    /// was, or why the collection couldn't say. A place handed back without
    /// finding the element is worth nothing: the first child of the taskbar's
    /// panel is its background.
    unsafe fn remove(&self, element: Raw) -> Result<bool, xaml::HRESULT> {
        let mut at = 0u32;
        let mut found = false;
        let answered = unsafe { (self.table.IndexOf)(self.raw, element, &mut at, &mut found) };
        if answered.is_err() {
            return Err(answered);
        }
        if !found || at >= self.count {
            return Ok(false);
        }
        let removed = unsafe { (self.table.RemoveAt)(self.raw, at) };
        if removed.is_ok() {
            Ok(true)
        } else {
            Err(removed)
        }
    }
}

/// The children of the panel `panel` (`element` as a dependency object), if
/// they are what they are taken for: a `UIElementCollection` holding as many
/// as the panel has. `None` otherwise, and then they are not touched.
unsafe fn children_of(panel: &IPanel, element: &IDependencyObject) -> Option<Borrowed> {
    let mut raw: Raw = std::ptr::null_mut();
    if unsafe { panel.Children(&mut raw) }.is_err() || raw.is_null() {
        return None;
    }
    let table = unsafe { &*(*(raw as *const *const Children)) };
    let mut name: Raw = std::ptr::null_mut();
    // The class name handed over is let go as it is read.
    let named = unsafe { (table.GetRuntimeClassName)(raw, &mut name) }.is_ok()
        && hstring_to_string(name)
            .is_some_and(|name| name == "Windows.UI.Xaml.Controls.UIElementCollection");
    let mut count = 0u32;
    let sized = named
        && unsafe { (table.Size)(raw, &mut count) }.is_ok()
        && i32::try_from(count).is_ok_and(|count| count == xaml::children_count(element));
    if !sized {
        unsafe {
            (table.Release)(raw);
        }
        return None;
    }
    Some(Borrowed { raw, table, count })
}

/// What an arrow shows. Kept by the bar (`State::look`), not by the arrows an
/// arrangement draws through: those are a copy, gone with the arrangement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    shown: bool,
    x: f64,
    y: f64,
    chevron: Option<&'static str>,
}

/// What an arrow was told to change about itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Changed {
    pub glyph: bool,
    /// Whether it came out or went back in.
    pub seen: bool,
    pub place: bool,
}

impl Look {
    /// An arrow as it is made: out of sight, unmoved, pointing nowhere.
    pub const HIDDEN: Look = Look {
        shown: false,
        x: 0.0,
        y: 0.0,
        chevron: None,
    };

    /// What has to be set on an arrow that showed this to show `now`: nothing,
    /// if it already does.
    fn going(self, now: Look) -> Option<Changed> {
        (self != now).then(|| Changed {
            glyph: self.chevron != now.chevron,
            seen: self.shown != now.shown,
            place: self.x != now.x || self.y != now.y,
        })
    }
}

/// The arrows as they stand in the taskbar's tree: references kept as what
/// they are (see `kept`) and let go on the bar's thread.
#[derive(Clone, Debug)]
pub struct Attached {
    /// The panel of the taskbar's the canvas was added to.
    panel: KeptRef,
    /// The canvas: as the panel's child, and as the icons' panel.
    canvas: KeptRef,
    inside: KeptRef,
    /// Each icon: as a UI element (how it shows) and as an icon (what it shows).
    icons: [KeptRef; ARROWS],
    faces: [KeptRef; ARROWS],
    /// Each icon's move.
    moves: [KeptRef; ARROWS],
}

impl Attached {
    /// Puts the two icons in the canvas, each out of sight and under a move
    /// of its own: why not, if none was.
    unsafe fn filled(&mut self, canvas: &IInspectable, wide: f64, high: f64) -> Result<(), String> {
        let own_element: IDependencyObject = canvas
            .cast()
            .map_err(|_| "the canvas is no element".to_string())?;
        let inside: IPanel = canvas
            .cast()
            .map_err(|_| "the canvas is no panel".to_string())?;
        let own = unsafe { children_of(&inside, &own_element) }
            .ok_or_else(|| "the canvas's own children aren't as they are taken for".to_string())?;
        for end in [End::Before, End::After] {
            let icon = made(&FONT_ICON, FONT_ICON_CLASS)?;
            let face: IFontIcon = icon
                .cast()
                .map_err(|_| "the icon is no font icon".to_string())?;
            did(
                unsafe { face.SetFontSize(DRAWN) },
                "the icon's size can't be set",
            )?;
            let framework: IFrameworkElement = icon
                .cast()
                .map_err(|_| "the icon has no framework element".to_string())?;
            did(
                unsafe { framework.SetWidth(wide) },
                "the icon's width can't be set",
            )?;
            did(
                unsafe { framework.SetHeight(high) },
                "the icon's height can't be set",
            )?;
            let shown: IUIElement = icon
                .cast()
                .map_err(|_| "the icon is no element".to_string())?;
            did(unsafe { shown.SetOpacity(0.0) }, "the icon can't be hidden")?;
            did(
                unsafe { shown.SetIsHitTestVisible(0) },
                "the icon can't be made no target",
            )?;
            let shift = made(&MOVE, MOVE_CLASS)?;
            let r#move: ITranslateTransform = shift
                .cast()
                .map_err(|_| "the move is no translate".to_string())?;
            did(
                unsafe { shown.SetRenderTransform(r#move.as_raw()) },
                "the icon can't be given its move",
            )?;
            did(
                unsafe { own.append(shown.as_raw()) },
                "the icon can't be added to the canvas",
            )?;
            let at = end.index();
            self.icons[at] = KeptRef::keep(shown);
            self.faces[at] = KeptRef::keep(face);
            self.moves[at] = KeptRef::keep(r#move);
        }
        Ok(())
    }

    /// Draws one arrow over `rect` of the bar (its own coordinates): shown or
    /// not, pointing `chevron`. `look` is what it was last set to, and becomes
    /// what it is now. Only what changed is set, and what that was is given back.
    pub unsafe fn show(&mut self, at: usize, look: &mut Look, rect: Rect, shown: bool, chevron: &'static str) -> Option<Changed> {
        let now = Look {
            shown,
            x: f64::from(rect.X),
            y: f64::from(rect.Y),
            chevron: Some(chevron),
        };
        let changed = look.going(now)?;
        unsafe {
            if changed.glyph {
                if let Some(face) = self.faces[at].get::<IFontIcon>() {
                    // The handle is a pointer: passed as the raw one it is, and still owned here.
                    let text = HSTRING::from(chevron);
                    let _ = face.SetGlyph(std::mem::transmute_copy(&text));
                }
            }
            if changed.seen {
                if let Some(icon) = self.icons[at].get::<IUIElement>() {
                    let _ = icon.SetOpacity(if shown { OPAQUE } else { 0.0 });
                    // A hidden arrow is no target: the button underneath has the click.
                    let _ = icon.SetIsHitTestVisible(i32::from(shown));
                }
            }
            if changed.place {
                if let Some(r#move) = self.moves[at].get::<ITranslateTransform>() {
                    let _ = r#move.SetX(now.x);
                    let _ = r#move.SetY(now.y);
                }
            }
        }
        *look = now;
        Some(changed)
    }

    /// Takes the arrows out of the taskbar and lets go of them. Runs on the
    /// bar's XAML thread, outside any layout pass.
    pub unsafe fn take_down(self) {
        let canvas = self.canvas.get::<IUIElement>();
        let panel = self.panel.get::<IPanel>();
        if let (Some(canvas), Some(panel)) = (canvas, panel) {
            let taken = panel
                .cast::<IDependencyObject>()
                .ok()
                .and_then(|element| unsafe { children_of(panel, &element) })
                // The children aren't as they are taken for: not touched.
                .map(|children| unsafe { children.remove(canvas.as_raw()) });
            match taken {
                Some(Ok(true)) => {}
                Some(Ok(false)) => {
                    crate::log_warn!("arrows: the canvas is no longer among the panel's children: left where it is");
                }
                Some(Err(hr)) => {
                    crate::log_warn!(
                        "arrows: the canvas couldn't be taken out of the panel: {hr:?}"
                    );
                }
                None => {
                    crate::log_warn!("arrows: the panel's children aren't as they are taken for: the canvas is left where it is");
                }
            }
        }
        // Let go: the thread they belong to is this one.
        unsafe {
            self.panel.release::<IPanel>();
            self.canvas.release::<IUIElement>();
            self.inside.release::<IPanel>();
            for icon in self.icons {
                icon.release::<IUIElement>();
            }
            for face in self.faces {
                face.release::<IFontIcon>();
            }
            for r#move in self.moves {
                r#move.release::<ITranslateTransform>();
            }
        }
    }
}

/// Puts the arrows up over the bar whose list is `repeater`: a canvas as the
/// last child of the panel the list sits in, with an icon at each end of it.
/// Runs on the bar's XAML thread, outside any layout pass. Nothing is left in
/// the taskbar when it fails: why it did.
pub unsafe fn put_up(
    repeater: &IDependencyObject,
    axis: Axis,
    across: f64,
) -> Result<Attached, String> {
    let parent = xaml::parent(repeater).ok_or_else(|| "the list has no parent".to_string())?;
    let class = parent
        .cast::<IInspectable>()
        .map(|parent| class_name(&parent))
        .unwrap_or_default();
    let panel: IPanel = parent
        .cast()
        .map_err(|_| format!("the list sits in a {class}, which is no panel"))?;
    let children = unsafe { children_of(&panel, &parent) }
        .ok_or_else(|| format!("the children of the {class} aren't as they are taken for"))?;
    let before = children.count;
    let (wide, high) = foot(axis, across);

    let canvas = made(&CANVAS, CANVAS_CLASS)?;
    let element: IUIElement = canvas
        .cast()
        .map_err(|_| "the canvas is no element".to_string())?;
    let placed = element.as_raw();
    let inside: IPanel = canvas
        .cast()
        .map_err(|_| "the canvas is no panel".to_string())?;
    let mut arrows = Attached {
        panel: KeptRef::keep(panel),
        canvas: KeptRef::keep(element),
        inside: KeptRef::keep(inside),
        icons: [KeptRef::default(); ARROWS],
        faces: [KeptRef::default(); ARROWS],
        moves: [KeptRef::default(); ARROWS],
    };
    // Nothing is left half-made: whatever goes wrong takes it all back out.
    if let Err(why) = unsafe { arrows.filled(&canvas, wide, high) } {
        unsafe { arrows.take_down() };
        return Err(why);
    }
    if let Err(why) = did(
        unsafe { children.append(placed) },
        &format!("the canvas can't be added to the {class}"),
    ) {
        unsafe { arrows.take_down() };
        return Err(why);
    }
    crate::log_info!("arrows: up over the bar, the last child of a {class} that held {before}");
    Ok(arrows)
}

/// Where the two arrows are for the window, in the bar's own coordinates.
pub fn places(axis: Axis, window: Window, across: f64) -> [Rect; ARROWS] {
    [
        rect(axis, window, across, End::Before),
        rect(axis, window, across, End::After),
    ]
}

/// Draws the arrows `up` at `places`, each showing what `ends` says of the
/// buttons beyond it: what each was told to change. `looks` is what each was
/// last set to, and becomes what each is now.
pub unsafe fn drawn(
    up: &mut Attached,
    looks: &mut [Look; ARROWS],
    axis: Axis,
    ends: Ends,
    places: [Rect; ARROWS],
) -> [Option<Changed>; ARROWS] {
    let mut changed = [None; ARROWS];
    for (end, place) in ENDS.into_iter().zip(places) {
        let at = end.index();
        changed[at] = up.show(at, &mut looks[at], place, ends.at(end), chevron(axis, end));
    }
    changed
}

/// What a bar keeps of its arrows from one arrangement to the next.
#[derive(Clone, Debug)]
pub struct State {
    /// Whether the settings want them, as last looked at.
    pub wanted: bool,
    /// They are to be put up, or taken down, at the next chance outside a
    /// layout pass.
    pub pending: bool,
    /// The taskbar's tree isn't one they fit, or the host didn't get past
    /// putting them up: off until they are turned off and on again.
    pub refused: bool,
    /// The arrows as they stand in the taskbar's tree.
    pub up: Option<Attached>,
    /// What each arrow was last set to: kept here, since the arrows an
    /// arrangement draws through are a copy.
    pub look: [Look; ARROWS],
    /// Which of them show, and where each is: for a click.
    pub shown: Ends,
    pub places: [Rect; ARROWS],
}

impl Default for State {
    fn default() -> Self {
        Self {
            wanted: false,
            pending: false,
            refused: false,
            up: None,
            look: [Look::HIDDEN; ARROWS],
            shown: Ends::default(),
            places: [Rect::default(); ARROWS],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xaml::{IFontIcon_Vtbl, IPanel_Vtbl, ITranslateTransform_Vtbl};

    /// The stretch of a 1728-pixel-tall bar, as this machine's has it: 29 buttons fit.
    fn window() -> Window {
        Window::new(55.0, 1360.0, 44.0).unwrap()
    }

    fn breadth() -> f32 {
        BREADTH as f32
    }

    /// How many arguments the function pointer a slot holds takes: read off the
    /// type's name, since stable Rust can't be asked that directly. The slot is
    /// only named (a dangling pointer to it), never read.
    unsafe fn arity<F>(_slot: *const F) -> usize {
        let name = std::any::type_name::<F>();
        let open = name.find("fn(").expect("a function pointer") + "fn".len();
        let (mut depth, mut commas, mut any, mut previous) = (0usize, 0usize, false, ' ');
        for c in name[open..].chars() {
            match c {
                '(' | '[' | '<' => depth += 1,
                ')' | ']' if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                // Not the ">" of an arrow: the return type is no argument.
                '>' if previous != '-' && depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                ',' if depth == 1 => commas += 1,
                c if depth == 1 && !c.is_whitespace() => any = true,
                _ => {}
            }
            previous = c;
        }
        usize::from(any) + commas
    }

    /// Every slot of the vtables written by hand, with how many arguments the
    /// metadata gives it (`this` included). A slot asked with fewer hands
    /// Windows whatever the registers hold as a pointer to write to: on
    /// 20/12/2026 `IndexOf` was asked without its `found`, and the byte it
    /// wrote through the garbage in r9 took explorer.exe down two minutes
    /// later.
    #[test]
    fn every_slot_of_a_hand_written_vtable_is_asked_with_as_many_arguments_as_it_takes() {
        // Each vtable through a dangling pointer to it: the slots are named, never read.
        let vector = std::ptr::NonNull::<Children>::dangling().as_ptr();
        let panel = std::ptr::NonNull::<IPanel_Vtbl>::dangling().as_ptr();
        let icon = std::ptr::NonNull::<IFontIcon_Vtbl>::dangling().as_ptr();
        let shift = std::ptr::NonNull::<ITranslateTransform_Vtbl>::dangling().as_ptr();
        macro_rules! asks {
            ($slot:expr) => {
                unsafe { arity(std::ptr::addr_of!($slot)) }
            };
        }
        #[rustfmt::skip]
        let slots: [(&str, usize, usize); 38] = [
            ("IVector::QueryInterface", asks!((*vector).QueryInterface), 3),
            ("IVector::AddRef", asks!((*vector).AddRef), 1),
            ("IVector::Release", asks!((*vector).Release), 1),
            ("IVector::GetIids", asks!((*vector).GetIids), 3),
            ("IVector::GetRuntimeClassName", asks!((*vector).GetRuntimeClassName), 2),
            ("IVector::GetTrustLevel", asks!((*vector).GetTrustLevel), 2),
            ("IVector::GetAt", asks!((*vector).GetAt), 3),
            ("IVector::Size", asks!((*vector).Size), 2),
            ("IVector::GetView", asks!((*vector).GetView), 2),
            ("IVector::IndexOf", asks!((*vector).IndexOf), 4),
            ("IVector::SetAt", asks!((*vector).SetAt), 3),
            ("IVector::InsertAt", asks!((*vector).InsertAt), 3),
            ("IVector::RemoveAt", asks!((*vector).RemoveAt), 2),
            ("IVector::Append", asks!((*vector).Append), 2),
            ("IVector::RemoveAtEnd", asks!((*vector).RemoveAtEnd), 1),
            ("IVector::Clear", asks!((*vector).Clear), 1),
            ("IVector::GetMany", asks!((*vector).GetMany), 5),
            ("IVector::ReplaceAll", asks!((*vector).ReplaceAll), 3),
            ("IPanel::Children", asks!((*panel).Children), 2),
            ("IPanel::Background", asks!((*panel).Background), 2),
            ("IPanel::SetBackground", asks!((*panel).SetBackground), 2),
            ("IPanel::IsItemsHost", asks!((*panel).IsItemsHost), 2),
            ("IPanel::ChildrenTransitions", asks!((*panel).ChildrenTransitions), 2),
            ("IPanel::SetChildrenTransitions", asks!((*panel).SetChildrenTransitions), 2),
            ("IFontIcon::Glyph", asks!((*icon).Glyph), 2),
            ("IFontIcon::SetGlyph", asks!((*icon).SetGlyph), 2),
            ("IFontIcon::FontSize", asks!((*icon).FontSize), 2),
            ("IFontIcon::SetFontSize", asks!((*icon).SetFontSize), 2),
            ("IFontIcon::FontFamily", asks!((*icon).FontFamily), 2),
            ("IFontIcon::SetFontFamily", asks!((*icon).SetFontFamily), 2),
            ("IFontIcon::FontWeight", asks!((*icon).FontWeight), 2),
            ("IFontIcon::SetFontWeight", asks!((*icon).SetFontWeight), 2),
            ("IFontIcon::FontStyle", asks!((*icon).FontStyle), 2),
            ("IFontIcon::SetFontStyle", asks!((*icon).SetFontStyle), 2),
            ("ITranslateTransform::X", asks!((*shift).X), 2),
            ("ITranslateTransform::SetX", asks!((*shift).SetX), 2),
            ("ITranslateTransform::Y", asks!((*shift).Y), 2),
            ("ITranslateTransform::SetY", asks!((*shift).SetY), 2),
        ];
        for (slot, takes, needs) in slots {
            assert_eq!(takes, needs, "{slot}");
        }
    }

    /// A click is told from the bar's own corner, and on a horizontal bar the
    /// list runs along x: there too only a point on a shown arrow is on it.
    #[test]
    fn a_point_on_an_arrow_of_a_horizontal_bar_is_on_it() {
        let places = places(Axis::Horizontal, window(), 48.0);
        let (first, last) = (places[End::Before.index()], places[End::After.index()]);
        assert!(holds(first, true, window().start + 4.0, 24.0), "on the first arrow, across the bar");
        assert!(!holds(first, true, window().start + BREADTH, 24.0), "just past it: the button's");
        assert!(!holds(first, false, window().start + 4.0, 24.0), "hidden: the button's");
        assert!(holds(last, true, window().end - 4.0, 24.0), "on the last arrow");
        assert!(!holds(last, true, window().start + 4.0, 24.0), "the first arrow's place is not the last arrow's");
    }

    /// The arrows as the bar holds them, with nothing behind: every reference
    /// empty, so that nothing is ever set, only asked for.
    fn held() -> Attached {
        Attached {
            panel: KeptRef::default(),
            canvas: KeptRef::default(),
            inside: KeptRef::default(),
            icons: [KeptRef::default(); ARROWS],
            faces: [KeptRef::default(); ARROWS],
            moves: [KeptRef::default(); ARROWS],
        }
    }

    /// Whether an arrangement of `ends` had to tell the last arrow to come out
    /// or to go back in.
    fn last_arrow(up: &mut Attached, looks: &mut [Look; ARROWS], ends: Ends) -> Option<bool> {
        let places = places(Axis::Vertical, window(), 48.0);
        let changed = unsafe { drawn(up, looks, Axis::Vertical, ends, places) };
        changed[End::After.index()].map(|changed| changed.seen)
    }

    /// The list overflowed and the last arrow came out; then everything fit
    /// again and it has to go back in. An arrangement works on a copy of the
    /// arrows (see `flow::arrange`), so what they were last set to is kept by
    /// the bar: on 20/12/2026 it was kept in the copy, and once out the arrows
    /// never went back in.
    #[test]
    fn an_arrow_that_came_out_goes_back_in_once_the_list_fits_again() {
        let overflow = Ends {
            before: false,
            after: true,
        };
        let fits = Ends::default();
        // What the bar keeps of what each arrow was last set to.
        let mut looks = [Look::HIDDEN; ARROWS];
        let mut first = held();
        assert_eq!(last_arrow(&mut first, &mut looks, overflow), Some(true), "the list overflows: the last arrow comes out");
        let mut next = held();
        assert_eq!(last_arrow(&mut next, &mut looks, fits), Some(true), "everything fits: the last arrow is told to go back in");
        let mut again = held();
        assert_eq!(last_arrow(&mut again, &mut looks, fits), None, "nothing changed since: nothing to set");
    }

    /// A collection of the test's own behind a `Children` vtable: what it
    /// holds, what was taken out of it, and a place it may claim without finding.
    struct Mock {
        items: Vec<usize>,
        taken: Vec<u32>,
        claim: Option<u32>,
    }

    thread_local! {
        static MOCK: std::cell::RefCell<Mock> = const {
            std::cell::RefCell::new(Mock { items: Vec::new(), taken: Vec::new(), claim: None })
        };
    }

    const FINE: xaml::HRESULT = windows::Win32::Foundation::S_OK;
    /// What a slot says when the test asks it for something it isn't there for.
    const NO: xaml::HRESULT = windows::Win32::Foundation::E_NOTIMPL;

    unsafe extern "system" fn kept(_this: Raw) -> u32 {
        1
    }

    unsafe extern "system" fn not_asked(_this: Raw) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn index_of(
        _this: Raw,
        element: Raw,
        index: *mut u32,
        found: *mut bool,
    ) -> xaml::HRESULT {
        // A claim of u32::MAX is the collection saying nothing.
        if MOCK.with_borrow(|mock| mock.claim == Some(u32::MAX)) {
            return NO;
        }
        MOCK.with_borrow(|mock| {
            let at = mock.claim.or_else(|| {
                mock.items
                    .iter()
                    .position(|item| *item == element as usize)
                    .map(|at| at as u32)
            });
            // As the real one answers: found is the word on it; the place is left alone when it isn't.
            if let Some(at) = at {
                unsafe {
                    *index = at;
                    *found = true;
                }
            } else {
                unsafe {
                    *found = false;
                }
            }
        });
        FINE
    }

    unsafe extern "system" fn remove_at(_this: Raw, index: u32) -> xaml::HRESULT {
        MOCK.with_borrow_mut(|mock| mock.taken.push(index));
        FINE
    }

    static MOCK_TABLE: Children = Children {
        QueryInterface: not_asked_with,
        AddRef: kept,
        Release: kept,
        GetIids: not_asked_size,
        GetRuntimeClassName: not_asked_raw,
        GetTrustLevel: not_asked_level,
        GetAt: not_asked_at,
        Size: not_asked_count,
        GetView: not_asked_raw,
        IndexOf: index_of,
        SetAt: not_asked_value,
        InsertAt: not_asked_value,
        RemoveAt: remove_at,
        Append: not_asked_element,
        RemoveAtEnd: not_asked,
        Clear: not_asked,
        GetMany: not_asked_many,
        ReplaceAll: not_asked_array,
    };

    unsafe extern "system" fn not_asked_with(
        _this: Raw,
        _iid: *const windows_core::GUID,
        _out: *mut Raw,
    ) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_size(
        _this: Raw,
        _count: *mut u32,
        _out: *mut Raw,
    ) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_raw(_this: Raw, _out: *mut Raw) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_level(_this: Raw, _level: *mut i32) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_at(
        _this: Raw,
        _index: u32,
        _out: *mut Raw,
    ) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_count(_this: Raw, _count: *mut u32) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_value(
        _this: Raw,
        _index: u32,
        _value: Raw,
    ) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_element(_this: Raw, _element: Raw) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_many(
        _this: Raw,
        _start: u32,
        _capacity: u32,
        _values: *mut Raw,
        _actual: *mut u32,
    ) -> xaml::HRESULT {
        NO
    }

    unsafe extern "system" fn not_asked_array(
        _this: Raw,
        _count: u32,
        _items: *mut Raw,
    ) -> xaml::HRESULT {
        NO
    }

    /// The mock holding `count` children, as a panel hands them out.
    fn children(count: u32) -> Borrowed {
        MOCK.with_borrow_mut(|mock| {
            *mock = Mock {
                items: (1..=count).map(|n| 0x1000 * n as usize).collect(),
                taken: Vec::new(),
                claim: None,
            };
        });
        Borrowed {
            raw: 0x1 as Raw,
            table: &MOCK_TABLE,
            count,
        }
    }

    fn taken() -> Vec<u32> {
        MOCK.with_borrow(|mock| mock.taken.clone())
    }

    /// The canvas is no longer among the children (a panel that started over),
    /// and the place the collection leaves behind still reads like one of
    /// them: nothing is taken out. The first child of the taskbar's panel is
    /// its background.
    #[test]
    fn an_element_that_is_not_among_the_children_takes_nothing_out() {
        let children = children(4);
        assert_eq!(unsafe { children.remove(0x9000 as Raw) }.ok(), Some(false));
        assert!(
            taken().is_empty(),
            "a child was taken out at a place that was never found"
        );
    }

    #[test]
    fn an_element_that_is_among_the_children_is_taken_out_at_its_place() {
        let children = children(4);
        assert_eq!(unsafe { children.remove(0x2000 as Raw) }.ok(), Some(true));
        assert_eq!(taken(), [1], "the second child");
    }

    #[test]
    fn a_place_beyond_the_children_takes_nothing_out() {
        let children = children(4);
        MOCK.with_borrow_mut(|mock| mock.claim = Some(9));
        assert_eq!(unsafe { children.remove(0x2000 as Raw) }.ok(), Some(false));
        assert!(taken().is_empty(), "no ninth child among four");
    }

    #[test]
    fn a_collection_that_cannot_say_leaves_the_children_alone() {
        let children = children(4);
        MOCK.with_borrow_mut(|mock| mock.claim = Some(u32::MAX));
        assert!(unsafe { children.remove(0x2000 as Raw) }.is_err());
        assert!(taken().is_empty());
    }

    #[test]
    fn an_end_of_the_list_is_marked_when_a_button_lies_beyond_it() {
        assert_eq!(
            ends(window(), 0.0, 34),
            Ends {
                before: false,
                after: true
            },
            "the first button in view, the last out of it"
        );
        assert_eq!(
            ends(window(), 5.0 * 44.0, 34),
            Ends {
                before: true,
                after: false
            },
            "scrolled to the end"
        );
        assert_eq!(
            ends(window(), 2.0 * 44.0, 34),
            Ends {
                before: true,
                after: true
            }
        );
        assert_eq!(
            ends(window(), 0.0, 29),
            Ends {
                before: false,
                after: false
            },
            "everything fits: nothing to point at"
        );
        assert_eq!(
            ends(window(), 0.0, 0),
            Ends {
                before: false,
                after: false
            },
            "no buttons at all"
        );
    }

    #[test]
    fn an_arrow_takes_the_edge_of_the_list_where_the_hidden_buttons_are() {
        let (window, across) = (window(), 48.0);
        assert_eq!(
            rect(Axis::Vertical, window, across, End::Before),
            Rect {
                X: 0.0,
                Y: 55.0,
                Width: 48.0,
                Height: breadth()
            }
        );
        assert_eq!(
            rect(Axis::Vertical, window, across, End::After),
            Rect {
                X: 0.0,
                Y: 1360.0 - breadth(),
                Width: 48.0,
                Height: breadth()
            },
            "inside the window, over its last button's edge"
        );
        assert_eq!(
            rect(Axis::Horizontal, window, across, End::Before),
            Rect {
                X: 55.0,
                Y: 0.0,
                Width: breadth(),
                Height: 48.0
            }
        );
        assert_eq!(
            rect(Axis::Horizontal, window, across, End::After),
            Rect {
                X: 1360.0 - breadth(),
                Y: 0.0,
                Width: breadth(),
                Height: 48.0
            }
        );
    }

    #[test]
    fn an_arrow_points_where_the_hidden_buttons_are() {
        // The codes as the font draws them (Segoe Fluent Icons): E70D points
        // down and E70E up; E76B left and E76C right.
        assert_eq!(
            chevron(Axis::Vertical, End::Before),
            "\u{E70E}",
            "up, toward the Start button"
        );
        assert_eq!(chevron(Axis::Vertical, End::After), "\u{E70D}", "down");
        assert_eq!(chevron(Axis::Horizontal, End::Before), "\u{E76B}", "left");
        assert_eq!(chevron(Axis::Horizontal, End::After), "\u{E76C}", "right");
    }

    /// Each arrow is a sliver of the bar as wide as the bar, whichever way the
    /// bar runs: along a horizontal bar its length is its width.
    #[test]
    fn an_arrow_is_as_wide_as_the_bar_and_a_sliver_long_whichever_way_it_runs() {
        assert_eq!(foot(Axis::Vertical, 48.0), (48.0, BREADTH), "across, then along");
        assert_eq!(foot(Axis::Horizontal, 48.0), (BREADTH, 48.0));
        assert_eq!(foot(Axis::Horizontal, 40.0), (BREADTH, 40.0), "a bar 40 high");
    }

    /// An arrangement of a horizontal bar draws its arrows the way a vertical
    /// one does: each at its edge of the list, pointing left and right, and
    /// what they were set to stays with the bar.
    #[test]
    fn the_arrows_of_a_horizontal_bar_are_drawn_at_its_edges_pointing_sideways() {
        let across = 48.0;
        let places = places(Axis::Horizontal, window(), across);
        let both = Ends {
            before: true,
            after: true,
        };
        let mut looks = [Look::HIDDEN; ARROWS];
        let mut up = held();
        let changed = unsafe { drawn(&mut up, &mut looks, Axis::Horizontal, both, places) };
        assert_eq!(
            changed.map(|changed| changed.map(|changed| (changed.seen, changed.glyph))),
            [Some((true, true)), Some((true, true))],
            "both come out"
        );
        assert_eq!(
            (looks[0].x, looks[0].y, looks[0].chevron),
            (window().start, 0.0, Some("\u{E76B}")),
            "the first arrow at the list's left edge, pointing left"
        );
        assert_eq!(
            (looks[1].x, looks[1].y, looks[1].chevron),
            (window().end - BREADTH, 0.0, Some("\u{E76C}")),
            "the last arrow at its right edge, pointing right"
        );
        // The list came to fit: both go back in, and nothing else of them is set.
        let changed = unsafe { drawn(&mut up, &mut looks, Axis::Horizontal, Ends::default(), places) };
        assert_eq!(
            changed.map(|changed| changed.map(|changed| (changed.seen, changed.glyph, changed.place))),
            [Some((true, false, false)), Some((true, false, false))]
        );
    }

    /// A click on the last arrow takes the window straight to the last button,
    /// and on the first arrow straight to the first one, right after the
    /// Start button: wherever the window was. (André, 20/12/2026: "ela vai
    /// direto para encontrar o ponto mais alto, ou na seta de baixo o ponto
    /// mais baixo".)
    #[test]
    fn a_click_on_an_arrow_goes_straight_to_the_end_of_the_list_it_points_at() {
        // 34 buttons, 29 in view.
        assert_eq!(leap(window(), 34, End::After), 5.0 * 44.0, "the last button at the end of the window");
        // 80 buttons: not a page, the whole way.
        assert_eq!(leap(window(), 80, End::After), 51.0 * 44.0, "the last arrow: the last button");
        assert_eq!(leap(window(), 80, End::Before), 0.0, "the first arrow: the first button");
        assert_eq!(leap(window(), 29, End::After), 0.0, "everything fits: nowhere to go");
        assert_eq!(leap(window(), 29, End::Before), 0.0);
    }

    #[test]
    fn only_a_point_on_a_shown_arrow_is_on_it() {
        let arrow = Rect {
            X: 0.0,
            Y: 55.0,
            Width: 48.0,
            Height: breadth(),
        };
        assert!(holds(arrow, true, 24.0, 60.0));
        assert!(
            !holds(arrow, false, 24.0, 60.0),
            "hidden: a click there is the button's"
        );
        assert!(
            !holds(arrow, true, 24.0, 55.0 + BREADTH),
            "just below it: the button's"
        );
        assert!(!holds(arrow, true, 48.0, 60.0), "outside the bar's width");
    }

    /// Two bars in one host (a second monitor's): the first one's arrows were
    /// put up a moment ago, by this host. That is no host that started over,
    /// and the second bar gets its arrows too. Only another host's fresh try
    /// keeps them off.
    #[test]
    fn a_second_bar_of_the_same_host_gets_its_arrows_too() {
        let dir = std::env::temp_dir().join(format!("taskbaar-arrows-two-bars-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        trying_as(&dir, 100);
        assert!(may_try_as(&dir, 100), "the same host, a second bar");
        assert!(!may_try_as(&dir, 200), "another host, started over a moment later");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_arrow_stays_off_after_a_host_that_did_not_get_past_putting_it_up() {
        let dir = std::env::temp_dir().join(format!("taskbaar-arrows-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(may_try_as(&dir, 2), "nothing tried yet");
        trying_as(&dir, 1);
        assert!(
            !may_try_as(&dir, 2),
            "put up a moment ago by another host, and this one is starting over: not again"
        );
        given_up(&dir);
        assert!(may_try_as(&dir, 2), "turned off: the next try is allowed");

        // A host that went on a good while after the arrows were put up ended for other reasons.
        trying_as(&dir, 1);
        let past =
            std::time::SystemTime::now() - std::time::Duration::from_millis(LATCH_MILLIS + 1000);
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .open(latch(&dir))
            .unwrap()
            .set_modified(past);
        assert!(may_try_as(&dir, 2), "an old try is no fault of the arrows");
        assert!(!latch(&dir).exists(), "and it is forgotten");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
