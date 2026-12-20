//! Tells the taskbar where the mod put its buttons.
//!
//! The taskbar's layout keeps, for each of its items, the bounds it arranged
//! it at, and at the end of every arrangement raises an event that has the
//! taskbar pass them on to explorer.exe. The jump list (the menu of a right
//! click) and the thumbnails open next to those bounds. The mod moves the
//! buttons after that, so explorer.exe would go on opening them where the
//! native layout had put each button: the bounds are written again with the
//! mod's places, and the event raised again.
//!
//! None of that is in an interface: the bounds are a `std::vector<Rect>` of
//! the layout's own object, and the event a C++/WinRT `event<delegate<>>`.
//! Where they are is read off the layout's own code, which the hook already
//! has: the override it replaced (`produce<...>::ArrangeOverride`), which
//! steps from the interface to the object and calls the implementation, and
//! that implementation, which fills the bounds and raises the event. Only
//! exact instruction sequences are taken; anything else, and the bounds are
//! left as the native layout wrote them (the menus open where they did).

use std::ffi::c_void;
use std::sync::Mutex;

use windows::Foundation::Rect;

/// Where the bounds and the event are, from the interface the layout's
/// overrides are called on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// From the interface to the object the implementation works on.
    pub shift: usize,
    /// The vector of bounds, in that object.
    pub bounds: usize,
    /// The event, in that object.
    pub event: usize,
    /// A flag of that object: the event is raised only while it is 0.
    pub quiet: usize,
    /// The code that raises the event (`event<delegate<>>::operator()`).
    pub raise: usize,
}

/// `add rcx, imm8` then the first `call rel32` after it: how far the
/// override steps from the interface, and the implementation it calls.
pub fn step_and_call(code: &[u8], at: usize) -> Option<(usize, usize)> {
    let add = find_one(code, &[0x48, 0x83, 0xC1])?;
    let shift = usize::from(*code.get(add + 3)?);
    let call = code[add + 4..].iter().position(|&byte| byte == 0xE8)? + add + 4;
    Some((shift, relative(code, at, call)?))
}

/// In the implementation: the vector of bounds (`lea rbx, [rsi + disp32]`,
/// then its first and last read), and the event raised at the end
/// (`cmp [rsi + quiet], dil; jne; lea rcx, [rsi + event]; call raise`).
pub fn bounds_and_event(code: &[u8], at: usize) -> Option<(usize, usize, usize, usize)> {
    let vector = find_one_masked(code, &[Some(0x48), Some(0x8D), Some(0x9E), None, None, None, None, Some(0x48), Some(0x8B), Some(0x0B), Some(0x48), Some(0x8B), Some(0x43), Some(0x08)])?;
    let bounds = u32::from_le_bytes(code[vector + 3..vector + 7].try_into().ok()?) as usize;
    let raise_at = find_one_masked(code, &[Some(0x40), Some(0x38), Some(0x7E), None, Some(0x75), None, Some(0x48), Some(0x8D), Some(0x4E), None, Some(0xE8)])?;
    let quiet = usize::from(code[raise_at + 3]);
    let event = usize::from(code[raise_at + 9]);
    Some((bounds, event, quiet, relative(code, at, raise_at + 10)?))
}

/// Where a `call rel32` at `call` (an offset into `code`, loaded at `at`) goes.
fn relative(code: &[u8], at: usize, call: usize) -> Option<usize> {
    let rel = i32::from_le_bytes(code.get(call + 1..call + 5)?.try_into().ok()?);
    Some((at + call + 5).wrapping_add_signed(rel as isize))
}

/// Where `pattern` is in `code`, when it is there exactly once.
fn find_one(code: &[u8], pattern: &[u8]) -> Option<usize> {
    let mask: Vec<Option<u8>> = pattern.iter().copied().map(Some).collect();
    find_one_masked(code, &mask)
}

/// Where `pattern` (`None` matches any byte) is in `code`, when it is there
/// exactly once.
fn find_one_masked(code: &[u8], pattern: &[Option<u8>]) -> Option<usize> {
    let mut found = None;
    for start in 0..code.len().saturating_sub(pattern.len() - 1) {
        let matches = pattern.iter().zip(&code[start..]).all(|(want, byte)| want.is_none_or(|want| want == *byte));
        if matches {
            if found.is_some() {
                return None;
            }
            found = Some(start);
        }
    }
    found
}

/// The bounds of each item the mod placed, written over what the native
/// layout left: `placed` holds an item and where it went. An item the list
/// has no room for is left out.
pub fn rewrite(bounds: &mut [Rect], placed: &[(i32, Rect)]) {
    for (item, rect) in placed {
        if let Some(slot) = usize::try_from(*item).ok().and_then(|item| bounds.get_mut(item)) {
            *slot = *rect;
        }
    }
}

/// What was read off the layout's code, by the override it was read from:
/// found once, used for every arrangement after.
static REACH: Mutex<Option<(usize, Option<Reach>)>> = Mutex::new(None);

/// The longest the code read for an override or its implementation may be.
const LONGEST_CODE: usize = 0x4000;

/// Where the bounds and the event are, for layouts whose override is
/// `arrange` (the original, not the mod's hook).
fn reach(arrange: usize) -> Option<Reach> {
    let mut cached = crate::lock(&REACH);
    if let Some((of, reach)) = *cached {
        if of == arrange {
            return reach;
        }
    }
    let reach = unsafe { read_reach(arrange) };
    match reach {
        Some(reach) => crate::log_info!(
            "bounds: the layout keeps its bounds at +0x{:x}+0x{:x} and raises its event at +0x{:x}+0x{:x} with 0x{:x}: the menus will open by the mod's places",
            reach.shift, reach.bounds, reach.shift, reach.event, reach.raise
        ),
        None => crate::log_error!(
            "bounds: the layout's code isn't what was expected (override 0x{arrange:x}): menus and thumbnails open where the native layout put the buttons"
        ),
    }
    *cached = Some((arrange, reach));
    reach
}

/// The function `address` is in, as code to read: from its start to its end,
/// as the image's unwind data has it.
unsafe fn function_code(address: usize) -> Option<(usize, &'static [u8])> {
    use windows::Win32::System::Diagnostics::Debug::RtlLookupFunctionEntry;
    let mut image = 0u64;
    let entry = RtlLookupFunctionEntry(address as u64, &mut image, None);
    if entry.is_null() {
        return None;
    }
    let start = image as usize + (*entry).BeginAddress as usize;
    let end = image as usize + (*entry).EndAddress as usize;
    if start != address || end <= start || end - start > LONGEST_CODE {
        return None;
    }
    Some((start, std::slice::from_raw_parts(start as *const u8, end - start)))
}

unsafe fn read_reach(arrange: usize) -> Option<Reach> {
    let (at, code) = function_code(arrange)?;
    let (shift, implementation) = step_and_call(code, at)?;
    let (at, code) = function_code(implementation)?;
    let (bounds, event, quiet, raise) = bounds_and_event(code, at)?;
    Some(Reach { shift, bounds, event, quiet, raise })
}

/// Writes where the mod placed each item into the layout's bounds and has the
/// taskbar pass them on. `this` is the interface the arrange override was
/// called on, `arrange` that override (the original), `items` how many items
/// the layout has. Runs on the bar's XAML thread, at the end of an
/// arrangement, as the native layout's own raising of the event does.
///
/// # Safety
/// `this` must be the interface a `TaskbarCollapsibleLayout`'s arrange
/// override was just called on, whose original is `arrange`.
pub unsafe fn tell(this: *mut c_void, arrange: usize, items: i32, placed: &[(i32, Rect)]) {
    let Some(reach) = reach(arrange) else {
        return;
    };
    let object = this as usize + reach.shift;
    let vector = (object + reach.bounds) as *const *mut Rect;
    let (first, last) = (*vector, *vector.add(1));
    let length = (last as usize).wrapping_sub(first as usize) / std::mem::size_of::<Rect>();
    // The native arrangement sizes the vector to the items: anything else and
    // this isn't the vector it was read to be.
    if first.is_null() || last < first || length != usize::try_from(items).unwrap_or(usize::MAX) {
        crate::log_error!("bounds: the layout's bounds hold {length} items, not {items}: left alone");
        return;
    }
    rewrite(std::slice::from_raw_parts_mut(first, length), placed);
    if *((object + reach.quiet) as *const u8) == 0 {
        let raise: unsafe extern "system" fn(*mut c_void) = std::mem::transmute(reach.raise);
        raise((object + reach.event) as *mut c_void);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `produce<TaskbarCollapsibleLayout, IVirtualizingLayoutOverrides>::ArrangeOverride`
    /// of Taskbar.View.dll as this machine has it, at RVA 0x18c850.
    const OVERRIDE: &str = "40 53 48 83 ec 40 48 8b 05 e3 37 7a 00 48 33 c4 48 89 44 24 30 49 8b d9 48 8b c1 48 89 54 24 28 48 83 c1 08 ba 28 00 00 00 48 85 c0 48 0f 44 ca 4d 8b c8 4c 8d 44 24 28 48 8d 54 24 20 e8 36 00 00 00 f3 0f 10 48 04 f3 0f 10 00 f3 0f 11 03 f3 0f 11 4b 04 33 c0 48 8b 4c 24 30 48 33 cc e8 0d 4a 16 00 48 83 c4 40 5b c3 8b 44 24 20 eb e7";

    /// Two pieces of the implementation (RVA 0x18c8c8): the bounds read at
    /// 0x18ca70, the event raised at 0x18d6c1.
    const BOUNDS: &str = "48 8d 9e b8 00 00 00 48 8b 0b 48 8b 43 08 48 2b";
    const EVENT: &str = "40 38 7e 44 75 09 48 8d 4e 08 e8 d0 52 e9 ff 48 8d 8e 00 01 00 00";

    fn bytes(text: &str) -> Vec<u8> {
        text.split(' ').map(|byte| u8::from_str_radix(byte, 16).unwrap()).collect()
    }

    /// The implementation with the two pieces at their places, and filler
    /// (`int3`) in between.
    fn implementation() -> Vec<u8> {
        let mut code = vec![0xCC; 0x18d76f - 0x18c8c8];
        let bounds = bytes(BOUNDS);
        let event = bytes(EVENT);
        code[0x18ca70 - 0x18c8c8..][..bounds.len()].copy_from_slice(&bounds);
        code[0x18d6c1 - 0x18c8c8..][..event.len()].copy_from_slice(&event);
        code
    }

    #[test]
    fn the_override_steps_eight_bytes_into_the_object_and_calls_the_implementation() {
        assert_eq!(step_and_call(&bytes(OVERRIDE), 0x18c850), Some((8, 0x18c8c8)));
    }

    #[test]
    fn the_implementation_says_where_the_bounds_and_the_event_are() {
        assert_eq!(bounds_and_event(&implementation(), 0x18c8c8), Some((0xb8, 8, 0x44, 0x229a0)));
    }

    #[test]
    fn code_that_isnt_what_was_expected_says_nothing() {
        assert_eq!(step_and_call(&[0xC3; 64], 0), None, "no step, no call");
        let mut code = implementation();
        code[0x18d6c1 - 0x18c8c8] = 0x90;
        assert_eq!(bounds_and_event(&code, 0x18c8c8), None, "no event raised");
        let mut twice = implementation();
        let bounds = bytes(BOUNDS);
        twice[0x10..][..bounds.len()].copy_from_slice(&bounds);
        assert_eq!(bounds_and_event(&twice, 0x18c8c8), None, "two vectors: which one?");
    }

    #[test]
    fn the_places_of_the_mod_replace_those_of_the_native_layout() {
        let rect = |y: f32| Rect { X: 0.0, Y: y, Width: 48.0, Height: 44.0 };
        let mut bounds = vec![rect(0.0); 4];
        rewrite(&mut bounds, &[(1, rect(55.0)), (3, rect(99.0)), (7, rect(143.0)), (-1, rect(1.0))]);
        assert_eq!(bounds, vec![rect(0.0), rect(55.0), rect(0.0), rect(99.0)], "items outside the list are left out");
    }
}
