use crate::{game, image, options::Options, win, x86};
use std::env;
use std::ffi::{c_void, OsString};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DBG_CONTINUE, DBG_EXCEPTION_NOT_HANDLED, DUPLICATE_SAME_ACCESS,
    EXCEPTION_BREAKPOINT, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, SetConsoleCtrlHandler, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    ContinueDebugEvent, DebugActiveProcessStop, WaitForDebugEvent, CREATE_PROCESS_DEBUG_EVENT,
    DEBUG_EVENT, EXCEPTION_DEBUG_EVENT, EXIT_PROCESS_DEBUG_EVENT, LOAD_DLL_DEBUG_EVENT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::System::Memory::{
    PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, ResumeThread, SuspendThread,
    TerminateProcess, WaitForSingleObject, DEBUG_ONLY_THIS_PROCESS, INFINITE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOW,
};

const IMAGE_BASE: u32 = 0x400000;
const ENTRY_POINT: u32 = 0x404c21;
const BOOTSTRAP_SPACE: u32 = 0x100;
const STARTUP_FAILURE: u32 = 1;
const IMPORT_FAILURE: u32 = 3;
static CHILD_PROCESS: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

struct Child {
    process: win::Handle,
    thread: win::Handle,
    pid: u32,
    exited: bool,
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.exited {
            unsafe { TerminateProcess(self.process.0, STARTUP_FAILURE) };
        }
        CHILD_PROCESS.store(null_mut(), Ordering::Release);
    }
}

unsafe extern "system" fn console_event(event: u32) -> i32 {
    if matches!(event, 0..=2) {
        let process = CHILD_PROCESS.load(Ordering::Acquire);
        if !process.is_null() {
            unsafe { TerminateProcess(process, 130) };
            return 1;
        }
    }
    0
}

fn verify_image(path: &Path) -> Result<(), String> {
    let check = || -> std::io::Result<bool> {
        let mut file = fs::File::open(path)?;
        let mut dos_header = [0; 64];
        file.read_exact(&mut dos_header)?;
        if dos_header[..2] != *b"MZ" {
            return Ok(false);
        }
        let offset = u32::from_le_bytes(dos_header[60..64].try_into().unwrap());
        if offset < 64 || u64::from(offset) + 88 > file.metadata()?.len() {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(offset.into()))?;
        let mut header = [0; 88];
        file.read_exact(&mut header)?;
        let field16 = |offset| u16::from_le_bytes(header[offset..offset + 2].try_into().unwrap());
        let field32 = |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
        Ok(header[..4] == *b"PE\0\0"
            && field16(4) == 0x014c
            && field16(20) >= 64
            && field16(24) == 0x010b
            && field32(40) == ENTRY_POINT - IMAGE_BASE
            && field32(52) == IMAGE_BASE
            && field32(80) >= 0x2d1224)
    };
    match check() {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "{} does not match the classic 32-bit Brood War 1.16.1 executable layout",
            path.display()
        )),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
    }
}

fn module_addresses(pid: u32) -> Result<Vec<(OsString, u32)>, String> {
    let snapshot = win::Handle::new(
        unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) },
        "CreateToolhelp32Snapshot",
    )?;
    let mut entry: MODULEENTRY32W = unsafe { zeroed() };
    entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
    if unsafe { Module32FirstW(snapshot.0, &mut entry) } == 0 {
        return Err(win::error("Module32FirstW"));
    }
    let mut modules = Vec::new();
    loop {
        let length = entry
            .szModule
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szModule.len());
        modules.push((
            OsString::from_wide(&entry.szModule[..length]),
            entry.modBaseAddr as u32,
        ));
        if unsafe { Module32NextW(snapshot.0, &mut entry) } == 0 {
            return Ok(modules);
        }
    }
}

fn resolve_remote(local_address: u32, modules: &[(OsString, u32)]) -> Result<u32, String> {
    let mut owner = null_mut();
    let result = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            local_address as *const u16,
            &mut owner,
        )
    };
    if result == 0 {
        return Err(win::error("GetModuleHandleExW"));
    }
    let mut path = [0; 1024];
    let length =
        unsafe { GetModuleFileNameW(owner, path.as_mut_ptr(), path.len() as u32) } as usize;
    if length == 0 || length >= path.len() {
        return Err(win::error("GetModuleFileNameW"));
    }
    let path = OsString::from_wide(&path[..length]);
    let name = Path::new(&path)
        .file_name()
        .ok_or("missing system DLL filename")?;
    let remote_base = modules
        .iter()
        .find_map(|(module, base)| {
            (module
                .to_string_lossy()
                .eq_ignore_ascii_case(&name.to_string_lossy()))
            .then_some(*base)
        })
        .ok_or_else(|| {
            format!(
                "system DLL {} is missing from StarCraft",
                name.to_string_lossy()
            )
        })?;
    Ok(remote_base.wrapping_add(local_address.wrapping_sub(owner as u32)))
}

fn pack_config(options: &Options, directory: &Path) -> Result<Vec<u8>, String> {
    fn append(data: &mut Vec<u8>, string: &[u8]) -> u32 {
        let offset = data.len() as u32;
        data.extend_from_slice(string);
        offset
    }

    let header_size = size_of::<game::Config>();
    let mut data = vec![0; header_size + options.dlls.len() * 4];
    let player = win::ansi(options.name.as_ref())?;
    let game = win::ansi(options.game.as_ref())?;
    let player = append(&mut data, player.as_bytes_with_nul());
    let game = append(&mut data, game.as_bytes_with_nul());
    let map = if let Some(path) = options.map.as_ref().filter(|_| options.host && !options.headful)
    {
        // Absolute with backslashes: the game copies this path verbatim
        // into its map-distribution record, where the file name is cut at
        // the last backslash. Forward slashes would leak into the name the
        // joiner looks for under maps\ and maps\download\.
        let full = directory
            .join(path)
            .to_string_lossy()
            .replace('/', "\\");
        append(&mut data, win::ansi(full.as_ref())?.as_bytes_with_nul())
    } else {
        0
    };
    let install_path = if let Some(path) = &options.install_path {
        append(&mut data, win::ansi(path.as_os_str())?.as_bytes_with_nul())
    } else {
        0
    };
    let directory = append(
        &mut data,
        win::ansi(directory.as_os_str())?.as_bytes_with_nul(),
    );

    for (slot, path) in options.dlls.iter().enumerate() {
        if data.len() % 2 != 0 {
            data.push(0);
        }
        let encoded: Vec<_> = win::wide(path.as_os_str())?
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let offset = append(&mut data, &encoded);
        data[header_size + 4 * slot..header_size + 4 * (slot + 1)]
            .copy_from_slice(&offset.to_le_bytes());
    }

    let fields = [
        u32::from(options.headful),
        u32::from(options.host),
        options.player_count,
        u32::from(options.single),
        u32::from(options.latency_frames),
        options.max_frames,
        options.race as u32,
        options.provider,
        options
            .lan_sendto
            .map_or(0, |address| u32::from_le_bytes(address.octets())),
        player,
        game,
        map,
        install_path,
        directory,
        header_size as u32,
        options.dlls.len() as u32,
    ];
    for (slot, value) in data[..header_size].chunks_exact_mut(4).zip(fields) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    Ok(data)
}

struct LauncherImage {
    image: image::Image,
    restore_imports: u32,
    start_game: u32,
}

impl LauncherImage {
    fn read() -> Result<Self, String> {
        let launcher = env::current_exe().map_err(|error| error.to_string())?;
        let bytes =
            fs::read(&launcher).map_err(|error| format!("{}: {error}", launcher.display()))?;
        let image = image::Image::parse(&bytes)?;
        let base = unsafe { GetModuleHandleW(null()) };
        if base.is_null() {
            return Err(win::error("GetModuleHandleW for launcher"));
        }
        let code_rva = |address: usize| {
            let rva = (address as u32)
                .checked_sub(base as u32)
                .ok_or("invalid hook address in the launcher image")?;
            if !image.is_code(rva) {
                return Err("hook is outside the launcher's executable sections");
            }
            Ok(rva)
        };
        Ok(Self {
            restore_imports: code_rva(image::restore_imports as *const () as usize)?,
            start_game: code_rva(game::start as *const () as usize)?,
            image,
        })
    }

    fn write_to(&mut self, child: &Child) -> Result<u32, String> {
        let process = child.process.0;
        let address = win::allocate(process, self.image.bytes.len())?;
        self.image.relocate(address)?;
        win::write(process, address, &self.image.bytes)?;
        win::protect(process, address, self.image.headers.len(), PAGE_READONLY)?;
        for section in &self.image.sections {
            let pages = section.bytes.start..section.bytes.end.next_multiple_of(4096);
            let iat = &self.image.iat;
            let imports_here = pages.start < iat.end && iat.start < pages.end;
            let mode = match (
                section.flags & image::EXECUTE != 0,
                section.flags & image::READ != 0,
                section.flags & image::WRITE != 0 || imports_here,
            ) {
                (true, true, false) => PAGE_EXECUTE_READ,
                (true, false, false) => PAGE_EXECUTE,
                (true, _, true) => {
                    return Err("the launcher's import table overlaps executable code".into())
                }
                (false, _, true) => PAGE_READWRITE,
                (false, true, false) => PAGE_READONLY,
                (false, false, false) => PAGE_NOACCESS,
            };
            win::protect(
                process,
                address + section.bytes.start as u32,
                section.bytes.len(),
                mode,
            )?;
        }
        win::flush(process, address, self.image.bytes.len())?;
        Ok(address)
    }
}

fn install_bootstrap(
    child: &Child,
    launcher: &mut LauncherImage,
    config: &[u8],
) -> Result<(), String> {
    let process = child.process.0;
    let modules = module_addresses(child.pid)?;
    let kernel_name: Vec<_> = "kernel32.dll ".encode_utf16().collect();
    let kernel = unsafe { GetModuleHandleW(kernel_name.as_ptr()) };
    if kernel.is_null() {
        return Err(win::error("GetModuleHandleW(kernel32.dll)"));
    }
    let resolve = |name| resolve_remote(win::symbol(kernel, name)?, &modules);
    let load_library = resolve(c"LoadLibraryA".as_ptr().cast())?;
    let get_proc = resolve(c"GetProcAddress".as_ptr().cast())?;
    let exit_process = resolve(c"ExitProcess".as_ptr().cast())?;

    let config_address = win::allocate(process, config.len())?;
    win::write(process, config_address, config)?;
    win::protect(process, config_address, config.len(), PAGE_READONLY)?;
    let image = launcher.write_to(child)?;

    let base = win::allocate(process, 0x1000)?;
    let continuation = base + BOOTSTRAP_SPACE;
    let original = win::read::<19>(process, ENTRY_POINT)?;
    let trampoline = x86::trampoline(&original, ENTRY_POINT, continuation)?;

    let mut code = vec![0x9c, 0x60]; // pushfd; pushad
    push_immediate(&mut code, get_proc);
    push_immediate(&mut code, load_library);
    push_immediate(&mut code, launcher.image.imports);
    push_immediate(&mut code, image);
    x86::append_branch(&mut code, base, 0xe8, image + launcher.restore_imports);
    code.extend([0x83, 0xc4, 0x10]); // add esp, 16 (cdecl)
    let import_failure = jump_if_zero(&mut code);

    push_immediate(&mut code, config_address);
    x86::append_branch(&mut code, base, 0xe8, image + launcher.start_game);
    code.extend([0x83, 0xc4, 0x04]); // add esp, 4 (cdecl)
    let init_failure = jump_if_zero(&mut code);

    code.extend([0x61, 0x9d]); // popad; popfd
    x86::append_branch(&mut code, base, 0xe9, continuation);
    for (displacement, reason) in [
        (import_failure, IMPORT_FAILURE),
        (init_failure, STARTUP_FAILURE),
    ] {
        code[displacement] = (code.len() - displacement - 1) as u8;
        push_immediate(&mut code, reason);
        x86::append_branch(&mut code, base, 0xe8, exit_process);
        code.push(0xcc); // ExitProcess never returns
    }

    code.resize(BOOTSTRAP_SPACE as usize, 0xcc);
    code.extend(trampoline);
    win::write(process, base, &code)?;
    win::seal_code(process, base, code.len())?;
    win::patch(process, ENTRY_POINT, &x86::branch(0xe9, ENTRY_POINT, base))
}

fn push_immediate(code: &mut Vec<u8>, value: u32) {
    code.push(0x68);
    code.extend(value.to_le_bytes());
}

fn jump_if_zero(code: &mut Vec<u8>) -> usize {
    code.extend([0x85, 0xc0, 0x74, 0]); // test eax, eax; jz rel8
    code.len() - 1
}

fn setup_and_detach(
    child: &Child,
    launcher: &mut LauncherImage,
    config: &[u8],
    debug_suspend: bool,
) -> Result<(), String> {
    loop {
        let mut event: DEBUG_EVENT = unsafe { zeroed() };
        if unsafe { WaitForDebugEvent(&mut event, 30_000) } == 0 {
            return Err(win::error(
                "waiting for StarCraft's initial debugger breakpoint",
            ));
        }
        let mut status = DBG_CONTINUE;
        let mut detached = false;
        match event.dwDebugEventCode {
            CREATE_PROCESS_DEBUG_EVENT => {
                let info = unsafe { event.u.CreateProcessInfo };
                if !info.hFile.is_null() {
                    unsafe { CloseHandle(info.hFile) };
                }
                if info.lpBaseOfImage as u32 != IMAGE_BASE {
                    return Err("StarCraft was loaded at an unexpected image base".into());
                }
            }
            LOAD_DLL_DEBUG_EVENT => {
                let file = unsafe { event.u.LoadDll.hFile };
                if !file.is_null() {
                    unsafe { CloseHandle(file) };
                }
            }
            EXCEPTION_DEBUG_EVENT => {
                let code = unsafe { event.u.Exception.ExceptionRecord.ExceptionCode };
                if code == EXCEPTION_BREAKPOINT || code as u32 == 0x4000001f {
                    install_bootstrap(child, launcher, config)?;
                    if unsafe { SuspendThread(child.thread.0) } == u32::MAX {
                        return Err(win::error("SuspendThread"));
                    }
                    detached = true;
                } else {
                    status = DBG_EXCEPTION_NOT_HANDLED;
                }
            }
            EXIT_PROCESS_DEBUG_EVENT => {
                let code = unsafe { event.u.ExitProcess.dwExitCode };
                unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, DBG_CONTINUE) };
                return Err(format!(
                    "StarCraft exited before initialization ({code:#010x})"
                ));
            }
            _ => {}
        }
        if unsafe { ContinueDebugEvent(event.dwProcessId, event.dwThreadId, status) } == 0 {
            return Err(win::error("ContinueDebugEvent"));
        }
        if detached {
            if unsafe { DebugActiveProcessStop(child.pid) } == 0 {
                return Err(win::error("DebugActiveProcessStop"));
            }
            if debug_suspend {
                println!(
                    "StarCraft pid {} initialized and suspended: attach a debugger, then press ENTER to resume",
                    child.pid
                );
                let mut line = String::new();
                std::io::stdin()
                    .read_line(&mut line)
                    .map_err(|error| format!("reading stdin while waiting for the debugger: {error}"))?;
            }
            if unsafe { ResumeThread(child.thread.0) } == u32::MAX {
                return Err(win::error("ResumeThread"));
            }
            return Ok(());
        }
    }
}

fn inherit_standard_handles() -> Option<[win::Handle; 3]> {
    fn duplicate(kind: u32) -> Option<win::Handle> {
        let source = unsafe { GetStdHandle(kind) };
        if source.is_null() || source == INVALID_HANDLE_VALUE {
            return None;
        }
        let process = unsafe { GetCurrentProcess() };
        let mut inheritable: HANDLE = null_mut();
        let result = unsafe {
            DuplicateHandle(
                process,
                source,
                process,
                &mut inheritable,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        };
        (result != 0).then(|| win::Handle(inheritable))
    }

    Some([
        duplicate(STD_INPUT_HANDLE)?,
        duplicate(STD_OUTPUT_HANDLE)?,
        duplicate(STD_ERROR_HANDLE)?,
    ])
}

pub fn run(options: &Options) -> Result<u32, String> {
    let exe = std::path::absolute(&options.exe).map_err(|error| error.to_string())?;
    verify_image(&exe)?;
    let directory = exe
        .parent()
        .ok_or("StarCraft must have a working directory")?;
    let mut launcher = LauncherImage::read()?;
    let config = pack_config(options, directory)?;
    let exe_path = win::wide(exe.as_os_str())?;
    // Headless runs keep the launcher's working directory so bots, logs, and
    // dumps stay in the caller's folder. The native UI path loads MPQs
    // relative to the working directory and needs the game's own folder.
    let workdir = if options.headful {
        directory
    } else {
        &env::current_dir().unwrap_or_else(|_| directory.to_owned())
    };
    let workdir = win::wide(workdir.as_os_str())?;
    let mut command_line: Vec<_> = [0x22]
        .into_iter()
        .chain(exe_path.iter().copied().take(exe_path.len() - 1))
        .chain([0x22, 0])
        .collect();

    let mut startup: STARTUPINFOW = unsafe { zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    let standard_handles = inherit_standard_handles();
    if let Some(handles) = &standard_handles {
        startup.dwFlags |= STARTF_USESTDHANDLES;
        startup.hStdInput = handles[0].0;
        startup.hStdOutput = handles[1].0;
        startup.hStdError = handles[2].0;
    }

    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    if unsafe {
        CreateProcessW(
            exe_path.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            i32::from(standard_handles.is_some()),
            DEBUG_ONLY_THIS_PROCESS,
            null(),
            workdir.as_ptr(),
            &startup,
            &mut info,
        )
    } == 0
    {
        return Err(win::error("CreateProcessW"));
    }
    drop(standard_handles);
    let mut child = Child {
        process: win::Handle(info.hProcess),
        thread: win::Handle(info.hThread),
        pid: info.dwProcessId,
        exited: false,
    };
    CHILD_PROCESS.store(child.process.0, Ordering::Release);
    if unsafe { SetConsoleCtrlHandler(Some(console_event), 1) } == 0 {
        return Err(win::error("SetConsoleCtrlHandler"));
    }
    setup_and_detach(&child, &mut launcher, &config, options.debug_suspend)?;
    if unsafe { WaitForSingleObject(child.process.0, INFINITE) } != 0 {
        return Err(win::error("WaitForSingleObject"));
    }
    child.exited = true;
    let mut code = 0;
    if unsafe { GetExitCodeProcess(child.process.0, &mut code) } == 0 {
        return Err(win::error("GetExitCodeProcess"));
    }
    if code == IMPORT_FAILURE {
        eprintln!("bwheadless: failed to resolve an import of the copied launcher in StarCraft");
    }
    Ok(code)
}
