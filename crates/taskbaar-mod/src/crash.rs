//! Says where the host threw or crashed: `crash.log`, next to the main log.
//!
//! The mod's code runs inside explorer.exe. When it goes wrong, the shell dies
//! with an access violation somewhere in Windows.UI.Xaml.dll, and nothing says
//! which call led there. A vectored exception handler is told of every
//! exception on every thread before anything else is; the first ones of each
//! kind are written down with the stack they happened on, as `module+0xoffset`
//! lines that `tools/symbolize.ps1` turns into names.
//!
//! The handler runs on a thread that may be in any state — in the middle of a
//! heap operation, holding the loader lock — so it may not allocate, may not
//! ask the loader or the registry anything and may not wait for a lock: what
//! it needs is prepared when it is installed, and whatever it reads of the
//! process it reads through `ReadProcessMemory`, which fails where a plain
//! read would fault. Times are UTC, straight from the system's shared page.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::Write as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, TryLockError};

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, EXCEPTION_RECORD,
    PVECTORED_EXCEPTION_HANDLER, ReadProcessMemory,
};
use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_IMAGE};
use windows::Win32::System::SystemInformation::{GetSystemTime, GetTickCount64};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadStackLimits, GetCurrentThreadId,
};

/// How much of a thread's stack is searched for callers.
const STACK_BYTES: usize = 96 * 1024;

/// How many callers are written, at most.
const CALLERS: usize = 48;

/// What is written of each kind of exception: C++ ones (0), which a process
/// throws and catches all the time; the rest (1); those nothing goes on
/// after (2); and the Win32 errors a host originates to tell a debugger (3).
const REPORTS: [u32; 4] = [32, 6, 6, 12];

/// What MSVC raises for `throw`, and the first parameter of every such throw.
const CPP_EXCEPTION: u32 = 0xE06D_7363;
const CPP_MAGIC: usize = 0x1993_0520;

const ACCESS_VIOLATION: u32 = 0xC000_0005;
const STACK_OVERFLOW: u32 = 0xC000_00FD;
/// `EXCEPTION_NONCONTINUABLE`: nothing goes on after this one.
const NONCONTINUABLE: u32 = 1;
/// `EXCEPTION_SOFTWARE_ORIGINATE`: raised to tell a debugger, and swallowed.
const ORIGINATED: u32 = 0x80;

/// Raised all the time for their own reasons — thread names, debug output,
/// breakpoints — and none of the mod's business.
const IGNORED: [u32; 5] = [0x406D_1388, 0x4001_0006, 0x4001_000A, 0x8000_0003, 0x8000_0004];

struct Sink {
    file: std::fs::File,
    /// Written into up to its capacity, and that is all there is: short of
    /// room, a report is cut rather than a buffer allocated.
    text: String,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
static REPORTED: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
static LAST_CODE: AtomicU32 = AtomicU32::new(0);
static LAST_ADDRESS: AtomicUsize = AtomicUsize::new(0);
static LAST_THREAD: AtomicU32 = AtomicU32::new(0);
/// When the last exception the three above describe happened, in milliseconds.
static LAST_TICK: AtomicU64 = AtomicU64::new(0);

/// Starts watching. Never undone: taking a handler out while a thread is in it
/// is a crash of its own, and this one costs nothing while nothing is thrown.
///
/// With the log off (see `log`), nothing: the log turned on later writes
/// `crash.log` from the next start of explorer.exe.
pub fn install() {
    if !crate::log::enabled() {
        return;
    }
    let mut guard = crate::lock(&SINK);
    if guard.is_some() {
        return;
    }
    let path = crate::log::dir().join(crate::host::crash_file());
    start_over_if_past(&path, MOST_BYTES);
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&path);
    let Ok(mut file) = file else {
        crate::log_warn!("crash: can't write {}", path.display());
        return;
    };
    let mut text = String::with_capacity(256 * 1024);
    let _ = write!(text, "\n[");
    stamp(&mut text);
    let _ = writeln!(
        text,
        "] taskbaar-mod {} in pid {}: watching for exceptions",
        env!("CARGO_PKG_VERSION"),
        unsafe { GetCurrentProcessId() }
    );
    let _ = file.write_all(text.as_bytes());
    text.clear();
    *guard = Some(Sink { file, text });
    drop(guard);

    let handler: PVECTORED_EXCEPTION_HANDLER = Some(handler);
    unsafe { AddVectoredExceptionHandler(1, handler) };
}

/// How large the crash log may grow before the next host start begins a new
/// one. One host writes at most `REPORTS` reports (some 50 KB); the file
/// grows across starts.
const MOST_BYTES: u64 = 1024 * 1024;

/// Moves `path` to `<name>.prev.log` (replacing the one there) when it holds
/// more than `most` bytes, so that the next write starts a new file.
fn start_over_if_past(path: &std::path::Path, most: u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= most {
        return;
    }
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let previous = path.with_file_name(match name.strip_suffix(".log") {
        Some(stem) => format!("{stem}.prev.log"),
        None => format!("{name}.prev"),
    });
    let _ = std::fs::remove_file(&previous);
    let _ = std::fs::rename(path, previous);
}

/// Whether an exception of `code` goes in `crash.log`: not with the log
/// turned off, even when it was on as the host started and the file is open.
fn watched(code: u32) -> bool {
    crate::log::enabled() && !IGNORED.contains(&code) && code != STACK_OVERFLOW
}

unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() || (*info).ExceptionRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let record = (*info).ExceptionRecord;
    let code = (*record).ExceptionCode.0 as u32;
    if !watched(code) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // A thread already in here is one that crashed in the handler itself:
    // leave that to whoever comes next.
    if IN_HANDLER.swap(true, Ordering::SeqCst) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let context = (*info).ContextRecord;
    let _ = catch_unwind(AssertUnwindSafe(|| report(record, context)));
    IN_HANDLER.store(false, Ordering::SeqCst);
    EXCEPTION_CONTINUE_SEARCH
}

/// Writes one exception and the calls under way on its thread.
///
/// # Safety
/// `record` and `context` are what the system handed the handler.
unsafe fn report(record: *mut EXCEPTION_RECORD, context: *mut CONTEXT) {
    let record = &*record;
    let code = record.ExceptionCode.0 as u32;
    let flags = record.ExceptionFlags;
    let kind = match code {
        CPP_EXCEPTION => 0,
        // A Win32 error "originated": a notification the host makes all the
        // time, on its own, not a crash.
        _ if flags & ORIGINATED != 0 && code < 0xC000_0000 => 3,
        _ if flags & NONCONTINUABLE != 0 => 2,
        _ => 1,
    };
    let thread = GetCurrentThreadId();
    let address = record.ExceptionAddress as usize;
    // The same exception a moment later (its second chance, or one more of a
    // storm) says nothing new: the first one was written.
    let tick = GetTickCount64();
    let mut recent = false;
    if code == LAST_CODE.swap(code, Ordering::Relaxed)
        && address == LAST_ADDRESS.swap(address, Ordering::Relaxed)
        && thread == LAST_THREAD.swap(thread, Ordering::Relaxed)
    {
        recent = LAST_TICK.swap(tick, Ordering::Relaxed).abs_diff(tick) < 100;
    }
    LAST_TICK.store(tick, Ordering::Relaxed);
    if recent {
        return;
    }
    if REPORTED[kind].fetch_add(1, Ordering::Relaxed) >= REPORTS[kind] {
        return;
    }
    let mut guard = match SINK.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    let Some(sink) = guard.as_mut() else {
        return;
    };
    let text = &mut sink.text;
    text.clear();
    let _ = write!(text, "\n[");
    stamp(text);
    let _ = write!(
        text,
        "] thread {thread}: {} 0x{code:08X} (flags 0x{:x}) at ",
        match kind {
            0 => "C++ exception",
            1 => "exception",
            2 => "exception nothing goes on after",
            _ => "Win32 error originated",
        },
        record.ExceptionFlags
    );
    place(text, record.ExceptionAddress as usize);

    let parameters = (record.NumberParameters.min(15)) as usize;
    if code == CPP_EXCEPTION {
        describe_throw(text, record, parameters);
    } else {
        if code == ACCESS_VIOLATION && parameters >= 2 {
            text.push_str(match record.ExceptionInformation[0] {
                0 => "\n     read of ",
                1 => "\n     write to ",
                8 => "\n     execution of ",
                _ => "\n     access to ",
            });
            place(text, record.ExceptionInformation[1]);
        }
        for parameter in &record.ExceptionInformation[..parameters] {
            let _ = write!(text, "\n     parameter 0x{parameter:x}");
        }
    }

    if !context.is_null() {
        let context = &*context;
        let _ = write!(
            text,
            "\n     rax {:x} rcx {:x} rdx {:x} r8 {:x} r9 {:x} rsp {:x}",
            context.Rax, context.Rcx, context.Rdx, context.R8, context.R9, context.Rsp
        );
        text.push_str("\n     callers:");
        callers(text, context.Rsp as usize);
    }
    let _ = sink.file.write_all(text.as_bytes());
    let _ = sink.file.flush();
}

/// What a C++ exception is: the object it carries, and the type's name.
unsafe fn describe_throw(text: &mut String, record: &EXCEPTION_RECORD, parameters: usize) {
    let [magic, object, throw_info, ..] = record.ExceptionInformation;
    if parameters < 3 || magic != CPP_MAGIC {
        text.push_str("\n     (not an MSVC throw)");
        return;
    }
    let _ = write!(text, "\n     object 0x{object:x}:");

    // The first words of the object, for whatever it keeps: an HRESULT is
    // usually the third.
    let mut words = [0u64; 8];
    if read(object, std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), 64)) {
        for word in words {
            let _ = write!(text, " {word:016x}");
        }
        let hr = (words[2] & 0xFFFF_FFFF) as u32;
        if hr & 0x8000_0000 != 0 && hr & 0x4000_0000 == 0 {
            let _ = write!(text, "\n     hr 0x{hr:08X} (third word)");
        }
    } else {
        text.push_str(" (unreadable)");
    }

    // _ThrowInfo.pCatchableTypeArray, and the pointers inside it, are offsets
    // into the module the throw was compiled in.
    let Some(base) = image(throw_info) else {
        return;
    };
    let array = match u32_at(throw_info + 0x0C) {
        Some(offset) => base + offset as usize,
        None => return,
    };
    let first = match u32_at(array + 4) {
        Some(offset) => base + offset as usize,
        None => return,
    };
    let description = match u32_at(first + 4) {
        Some(offset) => base + offset as usize,
        None => return,
    };
    let mut name = [0u8; 96];
    if !read(description + 16, &mut name) {
        return;
    }
    let len = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
    let _ = write!(text, "\n     type {}", String::from_utf8_lossy(&name[..len]));
}

/// The time of day in UTC, as the other logs have theirs.
fn stamp(text: &mut String) {
    let time = unsafe { GetSystemTime() };
    let SYSTEMTIME { wHour, wMinute, wSecond, wMilliseconds, .. } = time;
    let _ = write!(text, "{wHour:02}:{wMinute:02}:{wSecond:02}.{wMilliseconds:03}Z");
}

/// `module+0xoffset` for `address`: the module's own name when it has one.
fn place(text: &mut String, address: usize) {
    let Some(base) = image(address) else {
        let _ = write!(text, "0x{address:x} (not in an image)");
        return;
    };
    let mut name = [0u8; 64];
    if let Some(len) = image_name(base, &mut name) {
        let _ = write!(text, "{}+0x{:x}", String::from_utf8_lossy(&name[..len]), address - base);
    } else {
        let _ = write!(text, "0x{base:x}+0x{:x}", address - base);
    }
}

/// The values on a thread's stack from `rsp` up that are where a call comes
/// back to.
fn callers(text: &mut String, rsp: usize) {
    let (mut low, mut high) = (0usize, 0usize);
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let top = high.min(rsp.saturating_add(STACK_BYTES));
    let word = std::mem::size_of::<usize>();
    let mut words = [0usize; 1024];
    let mut written = 0;
    let mut at = rsp;
    'chunks: while at + word <= top && written < CALLERS {
        let take = ((top - at) / word).min(words.len());
        // SAFETY: `words` is `words.len()` usizes long, and `take` of them are written.
        let bytes = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), take * word) };
        if !read(at, bytes) {
            break;
        }
        for value in &words[..take] {
            at += word;
            if text.capacity() - text.len() < 1024 {
                text.push_str("\n       (out of room)");
                break 'chunks;
            }
            // A module's code that a call just before leads back to.
            let address = *value;
            if address < 8 || code_image(address).is_none() {
                continue;
            }
            let mut before = [0u8; 8];
            if !read(address - 8, &mut before) || !after_call(before) {
                continue;
            }
            text.push_str("\n       ");
            place(text, address);
            written += 1;
            if written == CALLERS {
                break 'chunks;
            }
        }
    }
}

/// Whether the bytes that end just before an address end a call instruction:
/// then the address is where that call comes back to. `before[0]` is 8 bytes
/// back, `before[7]` the byte right before.
fn after_call(before: [u8; 8]) -> bool {
    // The byte `n` bytes before the address.
    let back = |n: usize| before[8 - n];
    // A `call [..]` whose FF is `ff` bytes back, behind a REX prefix of `rex`
    // bytes: the modrm byte says how long the instruction is.
    let indirect = |ff: usize, rex: usize| {
        let modrm = before[8 - ff + 1];
        if modrm & 0x38 != 0x10 {
            return false; // /2 is call; anything else is not
        }
        let needed = match modrm & 0xC0 {
            0x00 if modrm & 0x07 == 5 => 6, // [rip + disp32]
            0x00 if modrm & 0x07 == 4 => 3, // [base + index]
            0x00 => 2,                      // [reg]
            0x40 => 3,                      // [reg + disp8]
            0x80 => 6,                      // [reg + disp32]
            _ => 2,                         // reg
        };
        ff == needed + rex
    };
    let rex = |n: usize| (0x40..=0x4F).contains(&back(n));
    back(5) == 0xE8 // call rel32
        || [2, 3, 6].iter().any(|&ff| back(ff) == 0xFF && indirect(ff, 0))
        || [3, 4, 7].iter().any(|&ff| rex(ff + 1) && back(ff) == 0xFF && indirect(ff, 1))
}

/// Copies `out.len()` bytes of the process from `address` into `out`: whether
/// all of them could be read.
fn read(address: usize, out: &mut [u8]) -> bool {
    let mut copied = 0usize;
    unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const c_void, out.as_mut_ptr() as *mut c_void, out.len(), Some(&mut copied))
            .is_ok()
            && copied == out.len()
    }
}

fn u32_at(address: usize) -> Option<u32> {
    let mut bytes = [0u8; 4];
    read(address, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// The base of the module `address` is mapped from, if any.
fn image(address: usize) -> Option<usize> {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let told = unsafe { VirtualQuery(Some(address as *const c_void), &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    (told != 0 && info.Type == MEM_IMAGE).then_some(info.AllocationBase as usize)
}

/// The same, for `address` being in the module's code, which is where a return
/// address is.
fn code_image(address: usize) -> Option<usize> {
    // PAGE_EXECUTE..PAGE_EXECUTE_WRITECOPY are 0x10..0x80; a guard page is 0x100.
    let code = |protect: u32| protect & 0xF0 != 0 && protect & 0x100 == 0;
    let mut info = MEMORY_BASIC_INFORMATION::default();
    let told = unsafe { VirtualQuery(Some(address as *const c_void), &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    (told != 0 && info.Type == MEM_IMAGE && code(info.Protect.0)).then_some(info.AllocationBase as usize)
}

/// The name a module gives itself in its headers, such as
/// `Windows.UI.Xaml.dll`, written into `name`: its length.
fn image_name(base: usize, name: &mut [u8]) -> Option<usize> {
    // The headers are at the start of the image, within its first page.
    let mut headers = [0u8; 1024];
    if !read(base, &mut headers) {
        return None;
    }
    let exports = export_directory(&headers)?;
    let mut directory = [0u8; 16];
    if !read(base + exports as usize, &mut directory) {
        return None;
    }
    // IMAGE_EXPORT_DIRECTORY.Name
    let name_rva = u32::from_le_bytes(directory[12..16].try_into().ok()?);
    if !read(base + name_rva as usize, name) {
        return None;
    }
    let len = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
    // An image without exports points anywhere: a module's own name is a file name.
    let plain = name[..len].iter().all(|byte| byte.is_ascii_graphic()) && name[..len].contains(&b'.');
    plain.then_some(len)
}

/// Where a PE image's export directory is, from the image's first kilobyte.
fn export_directory(headers: &[u8]) -> Option<u32> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(headers.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(headers.get(at..at + 4)?.try_into().ok()?));
    let nt = u32_at(0x3C)? as usize; // IMAGE_DOS_HEADER.e_lfanew
    if u32_at(nt)? != 0x0000_4550 {
        return None; // "PE\0\0"
    }
    let optional = nt + 24;
    // The data directories follow the optional header's fixed part: 112 bytes
    // into a PE32+ one, 96 into a PE32 one. The first is the export directory.
    let directories = optional + if u16_at(optional)? == 0x20B { 112 } else { 96 };
    u32_at(directories)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PE image reduced to what `export_directory` reads.
    fn image_headers(magic: u16, exports: u32) -> Vec<u8> {
        let mut headers = vec![0u8; 512];
        headers[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        headers[0x80..0x84].copy_from_slice(b"PE\0\0");
        headers[0x98..0x9A].copy_from_slice(&magic.to_le_bytes());
        let directories = 0x98 + if magic == 0x20B { 112 } else { 96 };
        headers[directories..directories + 4].copy_from_slice(&exports.to_le_bytes());
        headers
    }

    #[test]
    fn the_export_directory_is_found_in_both_kinds_of_image() {
        assert_eq!(export_directory(&image_headers(0x20B, 0x1234)), Some(0x1234));
        assert_eq!(export_directory(&image_headers(0x10B, 0x5678)), Some(0x5678));
        assert_eq!(export_directory(&[0u8; 512]), None, "not an image");
    }

    /// `bytes` are the last ones of an instruction; true when what comes after
    /// is where a call returns to.
    fn ends_with_call(bytes: &[u8]) -> bool {
        let mut before = [0xCCu8; 8];
        before[8 - bytes.len()..].copy_from_slice(bytes);
        after_call(before)
    }

    #[test]
    fn a_return_address_follows_a_call_and_nothing_else() {
        assert!(ends_with_call(&[0xE8, 0x10, 0x00, 0x00, 0x00]), "call rel32");
        assert!(ends_with_call(&[0xFF, 0xD0]), "call rax");
        assert!(ends_with_call(&[0xFF, 0x16]), "call [rsi]");
        assert!(ends_with_call(&[0xFF, 0x15, 0x00, 0x20, 0x40, 0x00]), "call [rip + disp32]");
        assert!(ends_with_call(&[0xFF, 0x93, 0x18, 0x01, 0x00, 0x00]), "call [rbx + disp32]");
        assert!(ends_with_call(&[0x41, 0xFF, 0x16]), "call [r14]");
        assert!(ends_with_call(&[0x48, 0xFF, 0x15, 0x00, 0x20, 0x40, 0x00]), "call [rip + disp32] behind a REX");
        assert!(ends_with_call(&[0x41, 0xFF, 0x57, 0x08]), "call [r15 + disp8]");
        assert!(ends_with_call(&[0xFF, 0x14, 0x24]), "call [rsp]");

        assert!(!ends_with_call(&[0xE9, 0x10, 0x00, 0x00, 0x00]), "jmp rel32: nothing comes back");
        assert!(!ends_with_call(&[0xFF, 0x25, 0x00, 0x20, 0x40, 0x00]), "jmp [rip + disp32]: a tail call");
        assert!(!ends_with_call(&[0x48, 0x8B, 0x05, 0x00, 0x20, 0x40, 0x00]), "mov rax, [rip + disp32]");
        assert!(!ends_with_call(&[0xFF, 0x15, 0x00, 0x20]), "call [rip + disp32] is six bytes: four are something else");
        assert!(!ends_with_call(&[0x90; 8]), "nops");
    }
    /// The log turned off while explorer.exe runs: `crash.log`, opened when
    /// it started with the log on, says nothing more. On 20/12/2026 it went on
    /// being written for the rest of the host's life.
    #[test]
    fn nothing_goes_in_the_crash_log_once_the_log_is_turned_off() {
        const ACCESS_VIOLATION: u32 = 0xC000_0005;
        crate::log::set_enabled(true);
        assert!(watched(ACCESS_VIOLATION), "the log on: written");
        crate::log::set_enabled(false);
        assert!(!watched(ACCESS_VIOLATION), "the log off: not a word");
    }

    #[test]
    fn a_crash_log_grown_past_its_limit_starts_over_and_keeps_the_last_one() {
        let dir = std::env::temp_dir().join(format!("taskbaar-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("crash.log");
        let previous = dir.join("crash.prev.log");

        std::fs::write(&log, vec![b'a'; 10]).unwrap();
        start_over_if_past(&log, 10);
        assert_eq!(std::fs::read(&log).unwrap().len(), 10, "at the limit it is kept");
        assert!(!previous.exists());

        std::fs::write(&log, vec![b'b'; 11]).unwrap();
        start_over_if_past(&log, 10);
        assert!(!log.exists(), "past the limit it is moved away");
        assert_eq!(std::fs::read(&previous).unwrap(), vec![b'b'; 11]);

        std::fs::write(&log, vec![b'c'; 12]).unwrap();
        start_over_if_past(&log, 10);
        assert_eq!(std::fs::read(&previous).unwrap(), vec![b'c'; 12], "only the last one is kept");

        start_over_if_past(&dir.join("missing.log"), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
