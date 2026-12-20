//! Import address table (IAT) hooks for modules already loaded in the process.
//!
//! Used to answer a single registry read while the XAML diagnostics are being
//! registered (see `compdiag`), without inline-patching any code.

use std::ffi::c_void;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Memory::{
    VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READONLY, PAGE_READWRITE,
};

#[repr(C)]
struct ImageDosHeader {
    e_magic: u16,
    _rest: [u8; 58],
    e_lfanew: i32,
}

#[repr(C)]
struct ImageFileHeader {
    machine: u16,
    number_of_sections: u16,
    time_date_stamp: u32,
    pointer_to_symbol_table: u32,
    number_of_symbols: u32,
    size_of_optional_header: u16,
    characteristics: u16,
}

#[repr(C)]
struct ImageOptionalHeader64 {
    magic: u16,
    major_linker_version: u8,
    minor_linker_version: u8,
    size_of_code: u32,
    size_of_initialized_data: u32,
    size_of_uninitialized_data: u32,
    address_of_entry_point: u32,
    base_of_code: u32,
    image_base: u64,
    section_alignment: u32,
    file_alignment: u32,
    major_operating_system_version: u16,
    minor_operating_system_version: u16,
    major_image_version: u16,
    minor_image_version: u16,
    major_subsystem_version: u16,
    minor_subsystem_version: u16,
    win32_version_value: u32,
    size_of_image: u32,
    size_of_headers: u32,
    check_sum: u32,
    subsystem: u16,
    dll_characteristics: u16,
    size_of_stack_reserve: u64,
    size_of_stack_commit: u64,
    size_of_heap_reserve: u64,
    size_of_heap_commit: u64,
    loader_flags: u32,
    number_of_rva_and_sizes: u32,
    data_directory: [(u32, u32); 16],
}

#[repr(C)]
struct ImageNtHeaders64 {
    signature: u32,
    file_header: ImageFileHeader,
    optional_header: ImageOptionalHeader64,
}

#[repr(C)]
struct ImageImportDescriptor {
    original_first_thunk: u32,
    _time_date_stamp: u32,
    _forwarder_chain: u32,
    _name: u32,
    first_thunk: u32,
}

/// Finds the IAT slot through which `module` imports `proc_name`.
///
/// # Safety
/// `module` must be a valid, loaded module.
pub unsafe fn find_slot(module: HMODULE, proc_name: &str) -> Option<*mut *mut c_void> {
    let base = module.0 as *const u8;
    let dos = &*base.cast::<ImageDosHeader>();
    if dos.e_magic != 0x5A4D {
        return None;
    }
    let nt = &*base.add(dos.e_lfanew as usize).cast::<ImageNtHeaders64>();
    if nt.signature != 0x0000_4550 {
        return None;
    }
    let size_of_image = nt.optional_header.size_of_image as usize;
    let import_dir = nt.optional_header.data_directory[1];
    // The whole import directory must lie inside the image.
    if import_dir.0 == 0 || import_dir.0 as usize + import_dir.1 as usize > size_of_image {
        return None;
    }
    let imports = base.add(import_dir.0 as usize).cast::<ImageImportDescriptor>();
    for i in 0..1024 {
        let desc = &*imports.add(i);
        if desc.first_thunk == 0 {
            break;
        }
        // Without a name table (bound imports) there's nothing to compare.
        if desc.original_first_thunk == 0 {
            continue;
        }
        let names = base.add(desc.original_first_thunk as usize) as *const u64;
        let iat = base.add(desc.first_thunk as usize) as *mut *mut c_void;
        for j in 0..4096 {
            let entry = *names.add(j);
            if entry == 0 {
                break;
            }
            // High bit set: import by ordinal, no name to compare.
            if entry >> 63 != 0 {
                continue;
            }
            // IMAGE_IMPORT_BY_NAME: 2-byte hint, then the ASCIIZ name.
            let name_rva = (entry & 0x7FFF_FFFF) as usize;
            if name_rva == 0 || name_rva + 3 > size_of_image {
                continue;
            }
            let name_ptr = base.add(name_rva).add(2);
            let name = std::ffi::CStr::from_ptr(name_ptr as *const i8).to_bytes();
            if name.eq_ignore_ascii_case(proc_name.as_bytes()) {
                return Some(iat.add(j));
            }
        }
    }
    None
}

/// Replaces the pointer in an IAT slot, returning the previous one.
///
/// # Safety
/// `slot` must come from `find_slot` for a loaded module.
pub unsafe fn swap(slot: *mut *mut c_void, new: *mut c_void) -> *mut c_void {
    let size = std::mem::size_of::<*mut c_void>();
    let mut previous_protection = PAGE_PROTECTION_FLAGS(0);
    let _ = VirtualProtect(slot.cast(), size, PAGE_READWRITE, &mut previous_protection);
    let previous = std::ptr::replace(slot, new);
    // The IAT of a loaded module is normally read-only; restore whatever it was.
    let restore = if previous_protection.0 == 0 { PAGE_READONLY } else { previous_protection };
    let mut ignored = PAGE_PROTECTION_FLAGS(0);
    let _ = VirtualProtect(slot.cast(), size, restore, &mut ignored);
    previous
}

/// Hooks one import of `module`. Returns a handle to undo it.
///
/// # Safety
/// `module` must be a valid, loaded module and `new_fn` must have the exact
/// signature of the imported function.
pub unsafe fn hook(module: HMODULE, proc_name: &str, new_fn: *mut c_void) -> Option<Hook> {
    let slot = find_slot(module, proc_name)?;
    let original = swap(slot, new_fn);
    Some(Hook { slot: slot as usize, original: original as usize })
}

/// An installed IAT hook. Dropping it undoes the hook.
#[derive(Clone, Copy)]
pub struct Hook {
    slot: usize,
    original: usize,
}

impl Hook {
    pub fn original(&self) -> *mut c_void {
        self.original as *mut c_void
    }

    /// # Safety
    /// Must be called while the module is still loaded and no other thread is
    /// inside the hooked function.
    pub unsafe fn remove(&self) {
        swap(self.slot as *mut *mut c_void, self.original as *mut c_void);
    }
}
