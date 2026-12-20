use super::{copy_c_string, printable, read, write, Config};
use alloc::{format, string::String};
use core::arch::asm;
use core::ffi::{c_char, c_void, CStr};
use core::ptr::{self, null, null_mut};
use windows_sys::Win32::System::{SystemInformation::GetTickCount, Threading::Sleep};

const GAME_MODE: u32 = 0x596904;
const TILESET: u32 = 0x57f1dc;
const MAP_WIDTH: u32 = 0x57f1d4;
const MAP_HEIGHT: u32 = 0x57f1d6;
const LOCAL_STORM_ID: u32 = 0x51268c;
const LOCAL_NATION_ID: u32 = 0x512684;
const IS_MULTIPLAYER: u32 = 0x57f0b4;
const WINDOW_ACTIVE: u32 = 0x51bfa8;
const IS_HOST: u32 = 0x596888;
const IS_EXPANSION: u32 = 0x58f440;
const ALLOW_RANDOM: u32 = 0x6d11c8;
const IS_REPLAY: u32 = 0x6d0f14;
const GAME_DATA: u32 = 0x5967f8;
const PLAYERS: u32 = 0x57eee0;
const PLAYER_COLORS: u32 = 0x57f21c;
const GAME_STATE: u32 = 0x6d11ec;
const DIALOG_UPDATE: u32 = 0x6cef88;
const MAP_PLAYERS: u32 = 0x59bdb0;
const MELEE: u32 = 0x10002;
const CREATE_INFO_LEN: usize = 0x8d;
pub(super) const ALLOW_SEND_TURN: u32 = 0x57ee78;

type DialogUpdate = unsafe extern "system" fn(*mut c_void, *mut c_void);

unsafe extern "system" fn ignore_dialog(_: *mut c_void, _: *mut c_void) {}

/// Brood War's private x86 functions pass some arguments in fixed registers.
unsafe fn initialize_network(provider: u32) -> bool {
    let result: u32;
    asm!(
        "push ebx", "mov ebx, eax", "mov edx, 0x4d3cc0", "call edx", "pop ebx",
        inlateout("eax") provider => result, clobber_abi("C"),
    );
    result != 0
}

unsafe fn find_game(name: &CStr) -> *mut u8 {
    struct Search<'a> {
        name: &'a CStr,
        found: *mut u8,
    }
    unsafe extern "system" fn visit(game: *mut u8, search: *mut Search<'_>) {
        let search = &mut *search;
        if search.found.is_null()
            && (search.name.to_bytes().is_empty()
                || CStr::from_ptr(game.add(4).cast()) == search.name)
        {
            search.found = game;
        }
    }

    let mut search = Search {
        name,
        found: null_mut(),
    };
    asm!(
        "push edi", "mov edi, eax", "push ecx", "mov edx, 0x4d37c0", "call edx", "pop edi",
        in("eax") &mut search, in("ecx") visit as *const () as usize,
        clobber_abi("C"),
    );
    search.found
}

unsafe fn join_game(game: *mut u8) -> bool {
    let result: u32;
    asm!(
        "push ebx", "mov ebx, eax", "mov edx, 0x4d3b50", "call edx", "pop ebx",
        inlateout("eax") game as u32 => result, clobber_abi("C"),
    );
    result != 0
}

unsafe fn change_race(race: i32, slot: i32) {
    asm!(
        "push ecx", "mov edx, 0x452370", "call edx",
        in("eax") slot, in("ecx") race, clobber_abi("C"),
    );
}

unsafe fn scenario_string(index: u16) -> *const c_char {
    let result: *const c_char;
    asm!(
        "mov eax, 0x4bd0c0", "call eax",
        in("edx") u32::from(index), lateout("eax") result, clobber_abi("C"),
    );
    result
}

unsafe fn make_stat_string(out: *mut u8, game: *const u8, length: usize) {
    asm!(
        "push ebx", "mov ebx, edx", "push ecx", "mov edx, 0x472300", "call edx", "pop ebx",
        in("eax") out, in("edx") game, in("ecx") length, clobber_abi("C"),
    );
}

unsafe fn mode_flags(data: *mut u8) -> u32 {
    let result: u32;
    asm!(
        "mov edx, 0x4aada0", "call edx",
        in("ecx") data, lateout("eax") result, clobber_abi("C"),
    );
    result
}

unsafe fn set_replay_data() {
    asm!(
        "push ebx", "mov ebx, {colors}", "mov ecx, 0x4dea10", "call ecx", "pop ebx",
        in("eax") GAME_DATA, in("edx") PLAYERS, colors = const PLAYER_COLORS, clobber_abi("C"),
    );
}

pub(super) unsafe fn error_string(id: u32) -> String {
    let mut buffer = [0u8; 256];
    asm!(
        "push ebx", "mov ebx, edx", "mov edx, 0x421140", "call edx", "pop ebx",
        in("eax") buffer.len(), in("ecx") buffer.as_mut_ptr(), in("edx") id, clobber_abi("C"),
    );
    buffer[255] = 0;
    CStr::from_ptr(buffer.as_ptr().cast())
        .to_string_lossy()
        .into_owned()
}

unsafe fn game_info(config: &Config) -> Result<([u8; 0x1c + 128], usize), String> {
    type ReadMap = unsafe extern "system" fn(*const c_char, *mut u32, i32) -> i32;
    let map = config.map().ok_or("host mode requires a map")?;
    let mut map_data = [0u32; 8];
    if game_fn!(0x4bf5d0, ReadMap)(map.as_ptr(), map_data.as_mut_ptr(), 0) == 0 {
        return Err(format!("failed to read map {}", map.to_string_lossy()));
    }

    let scenario = scenario_string(map_data[0] as u16);
    if scenario.is_null() {
        return Err("map contains no scenario name".into());
    }
    let width: u16 = read(MAP_WIDTH);
    let height: u16 = read(MAP_HEIGHT);
    let players = (0..12)
        .filter(|slot| matches!(read::<u8>(MAP_PLAYERS + 0x24 * slot), 2 | 6))
        .count();
    println!(
        "scenario name: '{}', size {width}x{height}, {players} players",
        printable(scenario)
    );

    // Includes spare bytes after the packed Storm game record for the stat-string routine.
    let mut info = [0u8; 0x1c + 128];
    copy_c_string(info.as_mut_ptr().add(0x04), 24, config.player());
    copy_c_string(info.as_mut_ptr().add(0x34), 25, config.game());
    copy_c_string(info.as_mut_ptr().add(0x4d), 32, CStr::from_ptr(scenario));
    info[0x20..0x22].copy_from_slice(&width.to_le_bytes());
    info[0x22..0x24].copy_from_slice(&height.to_le_bytes());
    // 0x26 is the latency frame count: frames per network turn.
    info[0x24..0x28].copy_from_slice(&[1, players as u8, config.latency_frames as u8, 1]);
    info[0x28..0x2c].copy_from_slice(&MELEE.to_le_bytes());
    let hash = game_fn!(0x4d9cd0, unsafe extern "C" fn() -> u32)();
    info[0x2c..0x30].copy_from_slice(&hash.to_le_bytes());
    info[0x30..0x32].copy_from_slice(&read::<u16>(TILESET).to_le_bytes());
    info[0x6d..0x71].copy_from_slice(&MELEE.to_le_bytes());
    info[0x75..0x7f].copy_from_slice(&[1, 1, 1, 2, 2, 0, 3, 1, 0, 1]);
    info[0x84..0x88].copy_from_slice(&50u32.to_le_bytes());
    Ok((info, players))
}

unsafe fn host(config: &Config) -> Result<(), String> {
    type SNetCreate = unsafe extern "system" fn(
        *const c_char,
        *const c_char,
        *const u8,
        u32,
        u32,
        u32,
        *mut u8,
        u32,
        i32,
        *const c_char,
        *const c_char,
        *mut i32,
    ) -> i32;
    let (info, players) = game_info(config)?;

    let mut stat = [0u8; 128];
    make_stat_string(stat.as_mut_ptr(), info.as_ptr().add(0x1c), stat.len());
    let net_info = info.as_ptr().add(0x6d);
    let result = game_fn!(0x410118, SNetCreate)(
        config.game().as_ptr(),
        null(),
        stat.as_ptr(),
        MELEE,
        0,
        mode_flags(net_info as *mut u8),
        net_info as *mut u8,
        0x20,
        players as i32,
        config.player().as_ptr(),
        c"".as_ptr(),
        LOCAL_STORM_ID as *mut i32,
    );
    if result == 0 {
        let error = game_fn!(0x4100fa, unsafe extern "C" fn() -> i32)();
        return Err(format!("failed to create game (Storm error {error})"));
    }

    ptr::copy_nonoverlapping(info.as_ptr(), GAME_DATA as *mut u8, CREATE_INFO_LEN);
    write(IS_HOST, 1i32);
    println!("game hosted");
    Ok(())
}


unsafe fn join(config: &Config) -> Result<(), String> {
    print!("searching for games to join");
    let game = loop {
        let game = find_game(config.game());
        if !game.is_null() {
            break game;
        }
        print!(".");
        Sleep(100);
    };
    println!();
    println!(
        "joining game '{}' on map '{}'",
        printable(game.add(4).cast()),
        printable(game.add(0x4d).cast())
    );
    if join_game(game) {
        Ok(())
    } else {
        Err("JoinNetworkGame failed".into())
    }
}

unsafe fn wait_in_lobby(config: &Config) {
    // Starting alone means no remote player ever pumps the map transfer,
    // so the host's self-recipient slot must be dropped before 0x452460.
    let alone = config.host != 0 && config.player_count <= 1;
    let mut race_changed = false;
    let mut started = false;
    let mut last_progress = GetTickCount();
    loop {
        read::<DialogUpdate>(DIALOG_UPDATE)(null_mut(), null_mut());
        let result = game_fn!(0x4d4340, unsafe extern "system" fn(i32) -> i32)(0);
        match result {
            79 => {
                let now = GetTickCount();
                if now.wrapping_sub(last_progress) >= 5_000 {
                    last_progress = now;
                    print!("map download progress:");
                    for slot in 0..8 {
                        let percent: i32 = read(0x68f4fc + 4 * slot);
                        if percent != 0 {
                            print!(" {percent}%");
                        }
                    }
                    println!();
                }
            }
            81 | 83 => {}
            _ => println!("lobby state {result}"),
        }
        let slot: i32 = read(LOCAL_NATION_ID);
        if slot != -1 && !race_changed {
            race_changed = true;
            // The 'A' command also drives the lobby state machine (marks
            // the slot ready), which 0x452460 checks before starting.
            change_race(config.race, slot);
            println!("race set to {}", config.race);
        }
        if result == 83 {
            break;
        }
        if result == 81 {
            Sleep(1);
        }
        if alone && race_changed && !started {
            // The lobby registers the host itself as a map recipient;
            // nothing ever pumps that transfer, and 0x452460 waits on
            // it forever. With no remote players there is nothing to
            // transfer - drop the slot and the start gate passes.
            write(0x596890, 0i32);
            started = game_fn!(0x452460, unsafe extern "C" fn() -> u8)() != 0;
            if started {
                println!("starting game");
            }
        }
        if !alone && read::<i32>(IS_HOST) != 0 && !started {
            let humans = (0..12)
                .filter(|slot| read::<u8>(PLAYERS + 0x24 * slot + 8) == 2)
                .count();
            if humans >= config.player_count as usize {
                started = game_fn!(0x452460, unsafe extern "C" fn() -> u8)() != 0;
                if started {
                    println!("starting game");
                }
            }
        }
    }
}


pub(super) unsafe fn destroy_game() {
    game_fn!(0x4ee8c0, unsafe extern "C" fn())();
}

pub(super) unsafe fn receive_messages() {
    game_fn!(0x485f70, unsafe extern "C" fn() -> i32)();
}

unsafe fn play(config: &Config) -> Result<(), String> {
    let game_mode: i32 = read(GAME_MODE);
    if game_mode != 1 {
        return Err(format!("unexpected game mode {game_mode}"));
    }
    if config.single != 0 {
        // True single player routing: the single frame branch skips the
        // BWAPI tick unless the window is marked active (0x51bfa8, set by
        // WndProc's WM_ACTIVATE, which never fires headless) and multi-
        // player turn routing is off.
        write(IS_MULTIPLAYER, 0i32);
        write(WINDOW_ACTIVE, 1i32);
        println!("single player routing");
    }    write(GAME_MODE, 3i32);
    write(ALLOW_RANDOM, 1i32);
    let loaded = game_fn!(0x4ef100, unsafe extern "C" fn() -> i32)();
    write(ALLOW_RANDOM, 0i32);
    if loaded == 0 {
        return Err("LoadGameInit failed".into());
    }
    if read::<u8>(IS_REPLAY) == 0 {
        set_replay_data();
    }
    game_fn!(0x4ce440, unsafe extern "C" fn())(); // CloseLoadGameFile
    write(0x51ce98, 1i32); // updateTilesCountdown
    write(GAME_STATE, 1i32);
    game_fn!(0x488790, unsafe extern "system" fn(i32))(0);
    game_fn!(0x4d9530, unsafe extern "C" fn())(); // DoGameLoop
    write(0x6d121c, 0i32); // mapStarted
    write(0x6cdfd4, i32::from(read::<u8>(GAME_DATA + 0x26))); // gameSpeed

    asm!("mov edx, 0x485bb0", "call edx", in("eax") 1i32, clobber_abi("C")); // NewGame
    game_fn!(0x4d0820, unsafe extern "C" fn())(); // LoseSightSelection
    write(0x57eebc, 0i32); // turnCounter
    game_fn!(0x485aa0, unsafe extern "C" fn())(); // GameKeepAlive
    let height: i16 = read(MAP_HEIGHT);

    while game_fn!(0x487070, unsafe extern "C" fn() -> i32)() == 0 && read::<i32>(GAME_STATE) != 0 {
    }
    write(0x51cea0, 1i32); // currentSpeedLatFrameCount
    write(0x51ce9d, 0u8); // wantMoreTurns
    if read::<i32>(GAME_STATE) != 0 {
        println!("game started");
    }
    let t_loop = GetTickCount();

    while read::<i32>(GAME_STATE) != 0 {
        if config.max_frames != 0 && read::<i32>(0x57f23c) >= config.max_frames as i32 {
            println!("frame limit reached");
            break;
        }
        receive_messages();
        write(0x51ce94, 0i32); // nextTickCount
        asm!("mov edx, 0x4d9670", "call edx", in("ecx") 0i32, clobber_abi("C")); // GameLoop_State
        let reason: i32 = read(0x6d11f0);
        game_fn!(0x4982d0, unsafe extern "system" fn(i32, i32))(0, i32::from(height) - 1);
        if reason >= 5 {
            Sleep(1);
        }
    }

    destroy_game();
    println!(
        "timing matchloop {} ms, frames {}",
        GetTickCount().wrapping_sub(t_loop),
        read::<i32>(0x57f23c)
    );
    println!("game over");
    Ok(())
}

unsafe fn start_single(config: &Config) -> Result<(), String> {
    let (info, _) = game_info(config)?;
    // 0x4DBE50 takes the first free slot for the local player, copying
    // the name from the global buffer run() filled.
    if game_fn!(0x4dbe50, unsafe extern "C" fn() -> i32)() == 0 {
        return Err("could not take a player slot".into());
    }
    // The game's own create wrapper (EBX provider, EAX create record):
    // provider init, SNetCreateGame, the record into GAME_DATA, host id
    // and slot initialization. No lobby glue runs, so no start countdown.
    let created: i32;
    asm!(
        "push ebx", "mov ebx, eax", "xchg eax, edx", "mov edx, 0x4d3fc0", "call edx", "pop ebx",
        in("eax") config.provider, in("edx") info.as_ptr(),
        lateout("eax") created, lateout("edx") _,
        clobber_abi("C"),
    );
    if created == 0 {
        return Err("single player game creation failed".into());
    }
    // The state the single player setup dialog leaves behind at OK:
    // single routing, the setup glue flags, no replay, no lobby.
    write(GAME_MODE, 1i32);
    write(IS_MULTIPLAYER, 0i32);
    write(WINDOW_ACTIVE, 1i32);
    write::<u8>(0x59686d, 1);
    write::<u8>(0x596871, 2);
    write::<u8>(0x596877, 0);
    write(IS_REPLAY, 0i32);
    write(0x6d1218, 0i32);
    // Own race and a computer opponent, written directly the way the
    // setup dialog writes slots.
    let own = PLAYERS + 0x24 * read::<u32>(LOCAL_NATION_ID);
    write::<u8>(own + 9, config.race as u8);
    write::<u8>(own + 10, 1);
    let cpu = PLAYERS + 0x24;
    write(cpu, 1i32); // id
    write(cpu + 4, -1i32); // storm id: no network peer
    write::<u8>(cpu + 8, 5); // slot type: computer
    write::<u8>(cpu + 9, 2); // race: Protoss
    write::<u8>(cpu + 10, 1); // team
    println!("single player game created");
    Ok(())
}

pub(super) unsafe fn run(config: &Config) -> Result<(), String> {
    let t0 = GetTickCount();
    game_fn!(0x4daf30, unsafe extern "C" fn())(); // PreInitData
    game_fn!(0x4d7390, unsafe extern "C" fn())(); // LoadInitIscriptBIN
    println!("timing preinit {} ms", GetTickCount().wrapping_sub(t0));
    let t1 = GetTickCount();
    write(IS_MULTIPLAYER, 1u8);
    write(IS_EXPANSION, 1u8);
    write(GAME_MODE, 4i16);
    copy_c_string(0x57ee9c as *mut u8, 25, config.player());
    if !initialize_network(config.provider) {
        return Err(
            "InitializeNetworkProvider failed. Check the network provider and BWAPI DLL.".into(),
        );
    }
    write(DIALOG_UPDATE, ignore_dialog as DialogUpdate);
    write(0x6d11bc, -1i32); // glGluesMode, which BWAPI inspects during lobby updates

    // True single player skips the lobby entirely: the create wrapper
    // leaves the game one state write away from loading.
    if config.single != 0 {
        start_single(config)?;
    } else if config.host != 0 {
        host(config)?;
    } else {
        join(config)?;
    }
    println!("timing host {} ms", GetTickCount().wrapping_sub(t1));
    let t2 = GetTickCount();
    if config.single != 0 {
        let result = play(config);
        println!("timing play {} ms", GetTickCount().wrapping_sub(t2));
        return result;
    }
    if game_fn!(0x4d4130, unsafe extern "C" fn() -> i32)() == 0 {
        return Err("could not initialize the multiplayer lobby".into());
    }
    println!("timing lobbyinit {} ms", GetTickCount().wrapping_sub(t2));
    let t3 = GetTickCount();
    wait_in_lobby(config);
    println!("timing lobbywait {} ms", GetTickCount().wrapping_sub(t3));
    let t4 = GetTickCount();
    let result = play(config);
    println!("timing play {} ms", GetTickCount().wrapping_sub(t4));
    result
}
