// These address bindings target the classic Brood War 1.16.1 x86 image.
use crate::{runtime, win};
use alloc::{string::String, vec::Vec};
use core::ffi::{c_char, CStr};
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::System::{
    Console::{AttachConsole, ATTACH_PARENT_PROCESS},
    LibraryLoader::LoadLibraryW,
    Threading::{ExitProcess, GetCurrentProcess, TerminateProcess},
};

macro_rules! print {
    ($($arg:tt)*) => { crate::runtime::log(false, format_args!($($arg)*)) };
}
macro_rules! println {
    () => { print!("\n") };
    ($($arg:tt)+) => { print!("{}\n", format_args!($($arg)+)) };
}
macro_rules! game_fn {
    ($address:expr, $signature:ty) => {
        core::mem::transmute::<usize, $signature>($address as usize)
    };
}

mod engine;
mod hooks;

// The launcher writes this fixed-width header and its strings to the game's
// address space. Offsets are relative to the first byte of the header.
#[repr(C)]
pub struct Config {
    pub headful: u32,
    pub host: u32,
    pub player_count: u32,
    pub single: u32,
    pub latency_frames: u32,
    pub max_frames: u32,
    pub race: i32,
    pub provider: u32,
    pub lan_address: u32,
    pub player: u32,
    pub game: u32,
    pub map: u32,
    pub install_path: u32,
    pub directory: u32,
    pub dlls: u32,
    pub dll_count: u32,
}

impl Config {
    fn pointer<T>(&self, offset: u32) -> *const T {
        (self as *const Self)
            .cast::<u8>()
            .wrapping_add(offset as usize)
            .cast()
    }

    fn player(&self) -> &CStr {
        unsafe { CStr::from_ptr(self.pointer(self.player)) }
    }

    fn game(&self) -> &CStr {
        unsafe { CStr::from_ptr(self.pointer(self.game)) }
    }

    fn map(&self) -> Option<&CStr> {
        (self.map != 0).then(|| unsafe { CStr::from_ptr(self.pointer(self.map)) })
    }

    fn install_path(&self) -> Option<&CStr> {
        (self.install_path != 0).then(|| unsafe { CStr::from_ptr(self.pointer(self.install_path)) })
    }

    fn directory(&self) -> &CStr {
        unsafe { CStr::from_ptr(self.pointer(self.directory)) }
    }

    fn dlls(&self) -> impl Iterator<Item = *const u16> + '_ {
        let offsets = unsafe {
            core::slice::from_raw_parts(self.pointer::<u32>(self.dlls), self.dll_count as usize)
        };
        offsets.iter().map(|&offset| self.pointer(offset))
    }
}

static CONFIG: AtomicPtr<Config> = AtomicPtr::new(ptr::null_mut());

fn config() -> &'static Config {
    unsafe { &*CONFIG.load(Ordering::Acquire) }
}

unsafe fn read<T: Copy>(address: u32) -> T {
    ptr::read_volatile(address as *const T)
}

unsafe fn write<T>(address: u32, value: T) {
    ptr::write_volatile(address as *mut T, value);
}

unsafe fn printable(source: *const c_char) -> String {
    if source.is_null() {
        return String::new();
    }
    CStr::from_ptr(source)
        .to_bytes()
        .iter()
        .copied()
        .filter(|byte| matches!(byte, b'\n' | 0x20..=0x7e))
        .map(char::from)
        .collect()
}

unsafe fn copy_c_string(destination: *mut u8, capacity: usize, source: &CStr) {
    if capacity == 0 || destination.is_null() {
        return;
    }
    let count = source.to_bytes().len().min(capacity - 1);
    ptr::copy_nonoverlapping(source.as_ptr().cast(), destination, count);
    destination.add(count).write(0);
}

fn exit_game(code: u32) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), code);
        ExitProcess(code);
    }
}

fn fatal(message: &str) -> ! {
    runtime::log(true, format_args!("bwheadless: {message}\n"));
    exit_game(1)
}

fn initialize(config: &Config) -> Result<(), String> {
    println!("attached");
    hooks::install_common(config)?;
    for dll in config.dlls() {
        println!("loading {}", unsafe { describe_dll(dll) });
        if unsafe { LoadLibraryW(dll) }.is_null() {
            return Err(win::error("LoadLibraryW for requested DLL"));
        }
    }
    if config.headful == 0 {
        hooks::install_headless()?;
    }
    Ok(())
}

unsafe fn describe_dll(mut path: *const u16) -> String {
    let mut units = Vec::new();
    while path.read() != 0 {
        units.push(path.read());
        path = path.add(1);
    }
    String::from_utf16_lossy(&units)
}

// The launcher calls this on StarCraft's main thread after rebuilding imports.
// It must remain independent of the launcher's CRT and Rust std initialization.
pub unsafe extern "C" fn start(config_ptr: *mut Config) -> u32 {
    AttachConsole(ATTACH_PARENT_PROCESS);
    CONFIG.store(config_ptr, Ordering::Release);
    match initialize(config()) {
        Ok(()) => 1,
        Err(error) => {
            runtime::log(true, format_args!("bwheadless: {error}\n"));
            0
        }
    }
}
