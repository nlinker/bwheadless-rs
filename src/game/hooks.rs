use super::{config, copy_c_string, engine, exit_game, fatal, game_fn, printable, read, Config};
use crate::{runtime::Lock, win, x86};
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::arch::global_asm;
use core::ffi::{c_char, c_void, CStr};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_PIPE_LISTENING, HANDLE, HMODULE,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{CreateThread, GetCurrentProcess, Sleep};
use windows_sys::Win32::System::IO::OVERLAPPED;

static SREG: AtomicU32 = AtomicU32::new(0);
static SENDTO: AtomicU32 = AtomicU32::new(0);
static PIPE_CONNECT: AtomicU32 = AtomicU32::new(0);

enum PipeState {
    Pending,
    Done { result: i32, error: u32 },
}
static PIPE_STATES: Lock<BTreeMap<usize, PipeState>> = Lock::new(BTreeMap::new());

fn module(name: &CStr, load: bool) -> Result<HMODULE, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, LoadLibraryA};
    let handle = unsafe {
        if load {
            LoadLibraryA(name.as_ptr().cast())
        } else {
            GetModuleHandleA(name.as_ptr().cast())
        }
    };
    if handle.is_null() {
        Err(win::error(&format!(
            "loading or finding {}",
            name.to_string_lossy()
        )))
    } else {
        Ok(handle)
    }
}

fn jump(address: u32, replacement: u32) -> Result<(), String> {
    let process = unsafe { GetCurrentProcess() };
    win::patch(process, address, &x86::branch(0xe9, address, replacement))
}

fn wrap(address: u32, replacement: u32, original: &AtomicU32) -> Result<(), String> {
    let process = unsafe { GetCurrentProcess() };
    let code_address = win::allocate(process, 0x1000)?;
    let bytes = win::read::<19>(process, address)?;
    let code = x86::trampoline(&bytes, address, code_address)?;
    win::write(process, code_address, &code)?;
    win::seal_code(process, code_address, code.len())?;
    original.store(code_address, Ordering::Release);
    jump(address, replacement)
}

fn shim(address: u32, generate: impl FnOnce(u32) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let process = unsafe { GetCurrentProcess() };
    let location = win::allocate(process, 0x1000)?;
    let code = generate(location)?;
    win::write(process, location, &code)?;
    win::seal_code(process, location, code.len())?;
    jump(address, location)
}

pub(super) fn install_common(config: &Config) -> Result<(), String> {
    let storm = module(c"storm.dll", false)?;
    let registry = win::symbol(storm, 422usize as *const u8)?;
    wrap(registry, install_path as usize as u32, &SREG)?;

    // Native Windows respects PIPE_NOWAIT. Wine releases that block in
    // ConnectNamedPipe need the asynchronous workaround used by the C++ port.
    let ntdll = module(c"ntdll.dll", false)?;
    if win::symbol(ntdll, c"wine_get_version".as_ptr().cast()).is_ok() {
        let kernel = module(c"kernel32.dll", false)?;
        let pipe = win::symbol(kernel, c"ConnectNamedPipe".as_ptr().cast())?;
        wrap(pipe, connect_named_pipe as usize as u32, &PIPE_CONNECT)?;
    }
    if config.lan_address != 0 {
        let ws = module(c"ws2_32.dll", true)?;
        let address = win::symbol(ws, c"sendto".as_ptr().cast())?;
        wrap(address, sendto as usize as u32, &SENDTO)?;
    }
    Ok(())
}

pub(super) fn install_headless() -> Result<(), String> {
    jump(0x4e0ae0, win_main as usize as u32)?;
    jump(0x4bb300, network_error as usize as u32)?;
    jump(0x44fd30, lobby_start as usize as u32)?;
    jump(0x4a3380, wait_for_players as usize as u32)?;
    jump(0x4208e0, error_box as usize as u32)?;
    jump(0x40c8d5, ignore_signal as usize as u32)?;
    // The native CHK_VCOD map check both accepts identical maps and clears
    // the host's pending map-transfer recipient; forcing it left the pair
    // lobby stuck. Our host and joiner share the map file, so the real
    // check passes on its own.
    // jump(0x4cbc40, accept_map as usize as u32)?;

    jump(0x4b8f10, bwh_lobby_chat as usize as u32)?;
    jump(0x484cc0, bwh_input_procs as usize as u32)?;
    jump(0x48cd30, bwh_display_text as usize as u32)?;
    jump(0x4212c0, bwh_missing_file as usize as u32)?;
    const HASH: u32 = 0x47cdd0;
    let original = win::read::<19>(unsafe { GetCurrentProcess() }, HASH)?;
    shim(HASH, |base| {
        let entry = base + 32;
        let mut code = Vec::new();
        // This game function takes EDI as input and returns the hash check in EAX.
        x86::append_branch(&mut code, base, 0xe8, entry);
        code.push(0x50); // push eax
        x86::append_branch(&mut code, base, 0xe8, validate_hash as usize as u32);
        code.push(0xc3);
        code.resize(32, 0xcc);
        code.extend(x86::trampoline(&original, HASH, entry)?);
        Ok(code)
    })
}

unsafe extern "system" fn install_path(
    key: *const c_char,
    name: *const c_char,
    flags: u32,
    buffer: *mut u8,
    length: u32,
) -> i32 {
    type Original =
        unsafe extern "system" fn(*const c_char, *const c_char, u32, *mut u8, u32) -> i32;
    let original = game_fn!(SREG.load(Ordering::Acquire), Original);
    let result = original(key, name, flags, buffer, length);
    if !name.is_null() && CStr::from_ptr(name).to_bytes() == b"InstallPath" {
        let config = config();
        if let Some(path) = config.install_path() {
            copy_c_string(buffer, length as usize, path);
        } else if result == 0 {
            copy_c_string(buffer, length as usize, config.directory());
        }
    }
    result
}

unsafe extern "system" fn sendto(
    socket: usize,
    buffer: *const u8,
    length: i32,
    flags: i32,
    destination: *const u8,
    destination_length: i32,
) -> i32 {
    type Original = unsafe extern "system" fn(usize, *const u8, i32, i32, *const u8, i32) -> i32;
    let original = game_fn!(SENDTO.load(Ordering::Acquire), Original);
    if destination_length == 16
        && !destination.is_null()
        && destination.cast::<u16>().read_unaligned() == 2
    // AF_INET
    {
        let mut address = destination.cast::<[u8; 16]>().read_unaligned();
        address[4..8].copy_from_slice(&config().lan_address.to_le_bytes());
        return original(
            socket,
            buffer,
            length,
            flags,
            address.as_ptr(),
            destination_length,
        );
    }
    original(
        socket,
        buffer,
        length,
        flags,
        destination,
        destination_length,
    )
}

type Connect = unsafe extern "system" fn(HANDLE, *mut OVERLAPPED) -> i32;

unsafe extern "system" fn connect_worker(pipe: *mut c_void) -> u32 {
    let original = game_fn!(PIPE_CONNECT.load(Ordering::Acquire), Connect);
    let result = original(pipe, null_mut());
    let error = GetLastError();
    PIPE_STATES.with(|states| states.insert(pipe as usize, PipeState::Done { result, error }));
    0
}

unsafe extern "system" fn connect_named_pipe(pipe: HANDLE, overlapped: *mut OVERLAPPED) -> i32 {
    if !overlapped.is_null() {
        let original = game_fn!(PIPE_CONNECT.load(Ordering::Acquire), Connect);
        return original(pipe, overlapped);
    }
    let (result, error) = PIPE_STATES.with(|states| {
        let key = pipe as usize;
        match states.get(&key) {
            Some(PipeState::Done { result, error }) => {
                let completed = (*result, *error);
                states.remove(&key);
                completed
            }
            Some(PipeState::Pending) => (0, ERROR_PIPE_LISTENING),
            None => {
                states.insert(key, PipeState::Pending);
                let worker = CreateThread(null(), 0, Some(connect_worker), pipe, 0, null_mut());
                if worker.is_null() {
                    let error = GetLastError();
                    states.remove(&key);
                    return (0, error);
                }
                CloseHandle(worker);
                (0, ERROR_PIPE_LISTENING)
            }
        }
    });
    SetLastError(error);
    result
}

unsafe extern "system" fn win_main(_: u32, _: u32, _: u32, _: u32) -> i32 {
    match engine::run(config()) {
        Ok(()) => {
            println!("done!");
            exit_game(0);
        }
        Err(error) => fatal(&error),
    }
}

unsafe extern "system" fn network_error(id: u32) {
    let table = read::<*const u16>(0x6d1220);
    if !table.is_null() && id <= u32::from(table.read()) {
        let message = table
            .cast::<u8>()
            .add(usize::from(table.add(id as usize).read()))
            .cast();
        fatal(&format!("network error {id}: {}", printable(message)));
    }
    fatal(&format!("network error {id}"));
}

unsafe extern "system" fn lobby_chat(player: u32, text: *const c_char) {
    println!("chat ({player}): {}", printable(text));
}

extern "system" fn lobby_start(_: u32) {
    println!("game start!");
}

unsafe extern "C" fn wait_for_players() {
    let started = GetTickCount();
    let mut last_log = None;
    while read::<u8>(engine::ALLOW_SEND_TURN) == 0 {
        Sleep(250);
        let now = GetTickCount();
        if now.wrapping_sub(started) >= 45_000 {
            game_fn!(0x4a3010, unsafe extern "C" fn())(); // DropLaggingPlayers
        }
        if last_log.is_none_or(|last| now.wrapping_sub(last) >= 5_000) {
            last_log = Some(now);
            println!("waiting for players...");
        }
        engine::receive_messages();
        game_fn!(0x486580, unsafe extern "C" fn() -> i32)(); // RecvSaveTurns
    }
}

unsafe extern "system" fn input_procs(return_address: u32) {
    if matches!(return_address, 0x46161a | 0x4616aa) {
        engine::destroy_game();
        println!("game has ended");
        exit_game(0);
    }
}

unsafe extern "system" fn display_text(text: *const c_char) {
    println!(":: {}", printable(text));
}

unsafe extern "C" fn error_box(text: *const c_char, _: u32) {
    fatal(&printable(text));
}

unsafe extern "system" fn missing_file(filename: *const c_char, error: u32) {
    fatal(&format!(
        "{}\n{}",
        engine::error_string(error),
        printable(filename)
    ));
}

// Calling-convention adapters for game functions whose arguments do not
// match a Rust signature directly. Labels carry the leading underscore
// that i686 Windows linkers expect on cdecl symbols.
global_asm!(
    // The game passes the chat text in EAX and the player id as the one
    // callee-popped stack argument.
    ".global _bwh_lobby_chat",
    "_bwh_lobby_chat:",
    "push eax",
    "push dword ptr [esp + 8]",
    "call {f}",
    "ret 4",
    f = sym lobby_chat,
);
global_asm!(
    // The hook only needs the return address to recognize game shutdown.
    ".global _bwh_input_procs",
    "_bwh_input_procs:",
    "push dword ptr [esp]",
    "call {f}",
    "ret",
    f = sym input_procs,
);
global_asm!(
    // The game passes the text in EAX and pops its 12 bytes of arguments.
    ".global _bwh_display_text",
    "_bwh_display_text:",
    "push eax",
    "call {f}",
    "ret 12",
    f = sym display_text,
);
global_asm!(
    // The game passes the filename in EBX plus one stack argument.
    ".global _bwh_missing_file",
    "_bwh_missing_file:",
    "push ebx",
    "push dword ptr [esp + 8]",
    "call {f}",
    "ret 8",
    f = sym missing_file,
);

extern "C" {
    fn bwh_lobby_chat();
    fn bwh_input_procs();
    fn bwh_display_text();
    fn bwh_missing_file();
}

extern "C" fn ignore_signal(_: u32, _: u32) -> u32 {
    0
}

extern "system" fn accept_map(_: u32, _: u32, _: u32) -> u32 {
    1
}

extern "system" fn validate_hash(result: u32) -> u32 {
    if result == 0 {
        fatal("hash check failed: game is out of sync");
    }
    result
}
