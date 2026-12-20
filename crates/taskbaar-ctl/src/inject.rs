//! Loads the mod DLL into a host process (explorer.exe by default) and calls
//! its exports there.
//!
//! Classic `CreateRemoteThread(LoadLibraryW)`, then one more remote thread per
//! exported function. The exports do their own work on threads they create.
//!
//! On x64, a remote thread's exit code keeps only the low 32 bits of
//! `LoadLibraryW`'s result, so it can't serve as the module base: the base is
//! read from the target's module list instead, and the image mapped there is
//! checked against the file before anything in it is called.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::{s, w, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FreeLibrary, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, GetProcessId, OpenProcess, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_CREATE_THREAD, PROCESS_NAME_FORMAT, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};

type RemoteStart = unsafe extern "system" fn(*mut c_void) -> u32;

/// The CLSID the mod serves its TAP under (same as `taskbaar_mod`'s `CLSID_TASKBAAR_TAP`).
pub const TAP_CLSID: windows::core::GUID =
    windows::core::GUID::from_u128(0x7d3b_6a10_5e4c_4f2a_9b1d_0c8e_2a6f_4b39);

const ERROR_BAD_LENGTH: u32 = 24;

/// The process that owns the taskbar: that's the shell.
pub fn shell_pid() -> Result<u32, String> {
    let tray = unsafe { windows::Win32::UI::WindowsAndMessaging::FindWindowW(w!("Shell_TrayWnd"), None) }
        .map_err(|err| format!("no taskbar window: {err:?}"))?;
    let mut pid = 0u32;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(tray, Some(&mut pid));
    }
    if pid == 0 {
        return Err("the taskbar window has no process".to_string());
    }
    Ok(pid)
}

/// `explorer.exe` etc., for messages and for the probe's log file name.
fn image_name(pid: u32) -> Option<String> {
    let process = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }).ok()?;
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    unsafe {
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_FORMAT(0), PWSTR(buffer.as_mut_ptr()), &mut size).is_ok();
        let _ = CloseHandle(process);
        if !read {
            return None;
        }
    }
    let path = String::from_utf16_lossy(&buffer[..size as usize]);
    let name = path.rsplit('\\').next().unwrap_or("").to_string();
    (!name.is_empty()).then_some(name)
}

/// The file name of the program running as `pid`.
pub fn process_name(pid: u32) -> Result<String, String> {
    image_name(pid).ok_or_else(|| format!("can't read the image name of pid {pid}"))
}

/// An open process handle; closed on drop.
struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(pid: u32) -> Result<Process, String> {
    let access = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION
        | PROCESS_VM_WRITE | PROCESS_VM_READ;
    let name = image_name(pid).unwrap_or_else(|| "the target".to_string());
    unsafe { OpenProcess(access, false, pid) }
        .map(Process)
        .map_err(|err| format!("can't open {name} (pid {pid}): {err:?}"))
}

fn wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// The absolute path to give `LoadLibraryW` in the target: a relative path
/// would be resolved against the target's directory, not this one's.
fn absolute(dll: &Path) -> Result<PathBuf, String> {
    let full = std::fs::canonicalize(dll).map_err(|err| format!("can't find {}: {err}", dll.display()))?;
    let text = full.to_string_lossy().into_owned();
    // `\\?\C:\...` and `\\?\UNC\server\...` are fine for the loader, but plain is safer to pass along.
    let plain = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(text.as_str()).to_string()
    };
    Ok(PathBuf::from(plain))
}

/// Runs `start(param)` on a thread in the target process and returns its exit code.
fn remote_thread(process: &Process, start: *const c_void, param: Option<*const c_void>) -> Result<u32, String> {
    let start: RemoteStart = unsafe { std::mem::transmute(start) };
    let thread = unsafe { CreateRemoteThread(process.0, None, 0, Some(start), param, 0, None) }
        .map_err(|err| format!("CreateRemoteThread failed: {err:?}"))?;
    let waited = unsafe { WaitForSingleObject(thread, 60_000) };
    let mut exit_code = 0u32;
    let read = unsafe { GetExitCodeThread(thread, &mut exit_code) };
    unsafe {
        let _ = CloseHandle(thread);
    }
    if waited != WAIT_OBJECT_0 {
        return Err("remote thread didn't finish in time".to_string());
    }
    read.map_err(|err| format!("GetExitCodeThread failed: {err:?}"))?;
    Ok(exit_code)
}

/// What the PE headers say about an image: two builds of the same source differ.
#[derive(Clone, Copy, PartialEq, Debug)]
struct ImageId {
    time_date_stamp: u32,
    size_of_image: u32,
}

const DOS_MAGIC: u16 = 0x5A4D;
const NT_MAGIC: u32 = 0x0000_4550;
const SIZE_OF_DOS_HEADER: usize = 0x40;
const SIZE_OF_NT_HEADERS: usize = 0x108;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Reads the two header blocks of a mapped image and identifies them.
fn identify(dos: &[u8], nt: &[u8]) -> Option<ImageId> {
    // IMAGE_DOS_HEADER: e_magic, ..., e_lfanew at 0x3C.
    if u16_at(dos, 0)? != DOS_MAGIC || u32_at(nt, 0)? != NT_MAGIC {
        return None;
    }
    // IMAGE_NT_HEADERS64: signature, then IMAGE_FILE_HEADER (TimeDateStamp at
    // 8), then the optional header at 24 (SizeOfImage at 56 in it).
    Some(ImageId {
        time_date_stamp: u32_at(nt, 8)?,
        size_of_image: u32_at(nt, 24 + 56)?,
    })
}

fn local_image_id(module: HMODULE) -> Option<ImageId> {
    let base = module.0 as *const u8;
    unsafe {
        let dos = std::slice::from_raw_parts(base, SIZE_OF_DOS_HEADER);
        // e_lfanew
        let headers = u32_at(dos, 0x3C)? as usize;
        if !(SIZE_OF_DOS_HEADER..0x1_0000).contains(&headers) {
            return None;
        }
        let nt = std::slice::from_raw_parts(base.add(headers), SIZE_OF_NT_HEADERS);
        identify(dos, nt)
    }
}

fn read_memory(process: &Process, address: usize, buffer: &mut [u8]) -> Option<()> {
    unsafe {
        ReadProcessMemory(
            process.0,
            address as *const c_void,
            buffer.as_mut_ptr() as *mut c_void,
            buffer.len(),
            None,
        )
        .ok()
    }
}

fn remote_image_id(process: &Process, base: usize) -> Option<ImageId> {
    let mut dos = [0u8; SIZE_OF_DOS_HEADER];
    read_memory(process, base, &mut dos)?;
    let headers = u32_at(&dos, 0x3C)? as usize;
    if !(SIZE_OF_DOS_HEADER..0x1_0000).contains(&headers) {
        return None;
    }
    let mut nt = [0u8; SIZE_OF_NT_HEADERS];
    read_memory(process, base + headers, &mut nt)?;
    identify(&dos, &nt)
}

/// The mod as it is mapped in the target.
struct RemoteModule {
    base: usize,
    id: ImageId,
}

/// Looks the DLL up in the target's module list and reads its headers there.
fn find_module(process: &Process, dll: &Path) -> Result<Option<RemoteModule>, String> {
    let file_name = dll
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("{} has no file name", dll.display()))?;
    let pid = unsafe { GetProcessId(process.0) };
    let Some(base) = module_base(pid, |name| name.eq_ignore_ascii_case(&file_name))? else {
        return Ok(None);
    };
    let id = remote_image_id(process, base)
        .ok_or_else(|| format!("can't read the PE headers of {file_name} in the target"))?;
    Ok(Some(RemoteModule { base, id }))
}

/// The file names a copy of the mod has, whatever it was staged as.
fn is_mod(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("taskbaar_mod")
}

/// Whether a copy of the mod is loaded in `pid`, whatever its file is named: a
/// build of it under another name counts, and keeps any other from being
/// loaded next to it.
pub fn mod_loaded(pid: u32) -> Result<bool, String> {
    Ok(module_base(pid, is_mod)?.is_some())
}

/// The base address of the first module of `pid` whose file name `matches`.
fn module_base(pid: u32, matches: impl Fn(&str) -> bool) -> Result<Option<usize>, String> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
        TH32CS_SNAPMODULE32,
    };
    let mut snapshot = None;
    for _ in 0..10 {
        // The module list changing under the snapshot is reported as ERROR_BAD_LENGTH: just retry.
        match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) } {
            Ok(handle) => {
                snapshot = Some(handle);
                break;
            }
            Err(err) if err.code() == windows::core::HRESULT::from_win32(ERROR_BAD_LENGTH) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("can't list the modules of pid {pid}: {err:?}")),
        }
    }
    let Some(snapshot) = snapshot else {
        return Err("can't list the modules: the list keeps changing".to_string());
    };

    let mut base = None;
    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe {
        let mut more = Module32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szModule.iter().position(|&c| c == 0).unwrap_or(entry.szModule.len());
            if matches(&String::from_utf16_lossy(&entry.szModule[..len])) {
                base = Some(entry.modBaseAddr as usize);
                break;
            }
            // Fails with ERROR_NO_MORE_FILES at the end of the list.
            more = Module32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(base)
}

/// A copy of the DLL loaded in this process, to read the exports' relative
/// addresses from. Unloaded on drop.
struct LocalModule(HMODULE);

impl Drop for LocalModule {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

fn load_local(dll: &Path) -> Result<LocalModule, String> {
    let wide = wide_null(dll);
    unsafe {
        LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map(LocalModule)
    .map_err(|err| format!("can't load {} here to read its exports: {err:?}", dll.display()))
}

/// Checks that the file on disk is still the image the target has loaded,
/// then gives the address of `name`'s export in the target.
fn export_address(remote: &RemoteModule, dll: &Path, name: &str) -> Result<usize, String> {
    let local = load_local(dll)?;
    let local_id = local_image_id(local.0).ok_or("can't read the PE headers of the DLL")?;
    if local_id != remote.id {
        return Err(format!(
            "{} on disk isn't the image the target has loaded (rebuilt since?); restart the host to load the new build",
            dll.display()
        ));
    }
    let export_name = format!("{name}\x00");
    let export = unsafe { GetProcAddress(local.0, PCSTR(export_name.as_ptr())) }
        .ok_or_else(|| format!("the DLL has no {name}"))?;
    let address = remote.base + (export as usize - local.0 .0 as usize);
    if address - remote.base >= remote.id.size_of_image as usize {
        return Err(format!("{name} resolves outside the image in the target"));
    }
    Ok(address)
}

/// Loads `dll` with `LoadLibraryW` on a thread in the target process.
fn load_remotely(process: &Process, dll: &Path) -> Result<(), String> {
    let path = wide_null(dll);
    let bytes = path.len() * 2;
    let remote_path = unsafe { VirtualAllocEx(process.0, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
    if remote_path.is_null() {
        return Err("VirtualAllocEx failed".to_string());
    }
    let result = (|| -> Result<(), String> {
        unsafe {
            WriteProcessMemory(process.0, remote_path, path.as_ptr() as *const c_void, bytes, None)
                .map_err(|err| format!("WriteProcessMemory failed: {err:?}"))?;
        }

        // kernel32 is mapped at the same address in every process.
        let kernel32 = unsafe { GetModuleHandleW(w!("kernel32.dll")) }.map_err(|err| format!("{err:?}"))?;
        let load_library = unsafe { GetProcAddress(kernel32, s!("LoadLibraryW")) }
            .ok_or("kernel32.dll has no LoadLibraryW")?;
        let exit_code = remote_thread(process, load_library as *const c_void, Some(remote_path))?;
        if exit_code == 0 {
            return Err(
                "LoadLibraryW failed inside the target (blocked by security software, or wrong architecture?)"
                    .to_string(),
            );
        }
        Ok(())
    })();
    unsafe {
        let _ = VirtualFreeEx(process.0, remote_path, 0, MEM_RELEASE);
    }
    result
}

/// Makes sure the mod is loaded in `pid`, and calls `TaskbaarStart` there.
/// With `probe`, the mod observes and logs but hooks nothing.
pub fn inject(dll: &Path, pid: u32, probe: bool) -> Result<i32, String> {
    let dll = absolute(dll)?;
    let process = open(pid)?;

    if find_module(&process, &dll)?.is_none() {
        load_remotely(&process, &dll)?;
    }
    let Some(remote) = find_module(&process, &dll)? else {
        return Err("LoadLibraryW didn't fail, but the DLL isn't in the target's module list".to_string());
    };
    let start = export_address(&remote, &dll, "TaskbaarStart")?;
    // Anywhere but the explorer.exe that owns the taskbar is a dry run: there
    // the mod only observes and logs.
    let dry_run = u32::from(shell_pid().map(|shell| shell != pid).unwrap_or(true));
    let mode = dry_run | (u32::from(probe) << 1);
    let exit_code = remote_thread(&process, start as *const c_void, Some(mode as usize as *const c_void))?;
    Ok(exit_code as i32)
}

/// Calls a `Taskbaar*` export in the loaded mod. `None` when it isn't loaded.
pub fn call_export(pid: u32, name: &str, param: Option<*const c_void>, dll: &Path) -> Result<Option<u32>, String> {
    let process = open(pid)?;
    let dll = absolute(dll)?;
    let Some(remote) = find_module(&process, &dll)? else {
        return Ok(None);
    };
    let export = export_address(&remote, &dll, name)?;
    let exit_code = remote_thread(&process, export as *const c_void, param)?;
    Ok(Some(exit_code))
}

/// Calls a `Taskbaar*` export that takes no argument in the loaded mod.
pub fn call_in(pid: u32, name: &str, dll: &Path) -> Result<u32, String> {
    call_export(pid, name, None, dll)?.ok_or_else(|| {
        match process_name(pid) {
            Ok(name) => format!("the mod isn't loaded in {name} (pid {pid})"),
            Err(_) => format!("the mod isn't loaded in pid {pid}"),
        }
    })
}
