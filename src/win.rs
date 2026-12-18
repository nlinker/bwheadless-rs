use std::ffi::{c_void, CString, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Globalization::WideCharToMultiByte;
use windows_sys::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, ReadProcessMemory, WriteProcessMemory,
};
use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
use windows_sys::Win32::System::Memory::{
    VirtualAllocEx, VirtualProtectEx, MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ,
    PAGE_EXECUTE_READWRITE, PAGE_READWRITE,
};

pub use crate::runtime::error;

pub fn wide(value: &OsStr) -> Result<Vec<u16>, String> {
    let units: Vec<u16> = value.encode_wide().collect();
    if units.contains(&0) {
        return Err("argument contains a NUL character".into());
    }
    Ok(units.into_iter().chain([0]).collect())
}

#[allow(dead_code)]
pub fn ansi(value: &OsStr) -> Result<CString, String> {
    let input = wide(value)?;
    let count =
        unsafe { WideCharToMultiByte(0, 0, input.as_ptr(), -1, null_mut(), 0, null(), null_mut()) };
    if count <= 0 {
        return Err(error("WideCharToMultiByte"));
    }
    let mut output = vec![0; count as usize];
    let result = unsafe {
        WideCharToMultiByte(
            0,
            0,
            input.as_ptr(),
            -1,
            output.as_mut_ptr(),
            count,
            null(),
            null_mut(),
        )
    };
    if result != count {
        return Err(error("WideCharToMultiByte"));
    }
    CString::from_vec_with_nul(output).map_err(|error| error.to_string())
}

#[allow(dead_code)]
pub struct Handle(pub HANDLE);

impl Handle {
    #[allow(dead_code)]
    pub fn new(raw: HANDLE, operation: &str) -> Result<Self, String> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            Err(error(operation))
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn symbol(module: HMODULE, name: *const u8) -> Result<u32, String> {
    unsafe { GetProcAddress(module, name) }
        .map(|address| address as usize as u32)
        .ok_or_else(|| error("GetProcAddress"))
}

pub fn read<const N: usize>(process: HANDLE, address: u32) -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    let mut read = 0;
    let result = unsafe {
        ReadProcessMemory(
            process,
            address as *const c_void,
            bytes.as_mut_ptr().cast(),
            N,
            &mut read,
        )
    };
    if result == 0 || read != N {
        return Err(error(&format!("ReadProcessMemory at {address:#010x}")));
    }
    Ok(bytes)
}

pub fn allocate(process: HANDLE, size: usize) -> Result<u32, String> {
    let memory = unsafe {
        VirtualAllocEx(
            process,
            null(),
            size,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    if memory.is_null() {
        return Err(error("VirtualAllocEx"));
    }
    Ok(memory as usize as u32)
}

pub fn write(process: HANDLE, address: u32, bytes: &[u8]) -> Result<(), String> {
    let mut written = 0;
    let result = unsafe {
        WriteProcessMemory(
            process,
            address as *const c_void,
            bytes.as_ptr().cast(),
            bytes.len(),
            &mut written,
        )
    };
    if result == 0 || written != bytes.len() {
        return Err(error(&format!("WriteProcessMemory at {address:#010x}")));
    }
    Ok(())
}

pub fn protect(process: HANDLE, address: u32, size: usize, mode: u32) -> Result<u32, String> {
    let mut previous = 0;
    if unsafe { VirtualProtectEx(process, address as *const c_void, size, mode, &mut previous) }
        == 0
    {
        return Err(error(&format!("VirtualProtectEx at {address:#010x}")));
    }
    Ok(previous)
}

pub fn flush(process: HANDLE, address: u32, size: usize) -> Result<(), String> {
    if unsafe { FlushInstructionCache(process, address as *const c_void, size) } == 0 {
        return Err(error("FlushInstructionCache"));
    }
    Ok(())
}

pub fn seal_code(process: HANDLE, address: u32, size: usize) -> Result<(), String> {
    protect(process, address, size, PAGE_EXECUTE_READ)?;
    flush(process, address, size)
}

pub fn patch(process: HANDLE, address: u32, bytes: &[u8]) -> Result<(), String> {
    let previous = protect(process, address, bytes.len(), PAGE_EXECUTE_READWRITE)?;
    let written = write(process, address, bytes);
    let restored = protect(process, address, bytes.len(), previous);
    written?;
    restored?;
    flush(process, address, bytes.len())
}
