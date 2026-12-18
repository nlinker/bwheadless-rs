# bwh — bwheadless in Rust, a single EXE

<p>
  <a href="README.md">English</a> |
  <a href="README_ru.md">Русский</a>
</p>

A launcher port for classic **StarCraft: Brood War 1.16.1 (Windows x86)**. The launcher copies its own image into the memory of the StarCraft process it starts. The hook code lives inside the launcher EXE. It loads BWAPI and other DLLs passed via `-l`, and in headless mode runs a network match with no UI, sound, or user input.

| Mode                      | Behavior                                                                                                                                                        |
|---------------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `--headful`               | The regular StarCraft UI. Menus, the map, the built-in opponent, and replay saving can be configured through BWAPI.                                             |
| No mode flag, or `--join` | Looks for a network match. With `--game NAME` it waits for a lobby with that name.                                                                              |
| `--host --map FILE`       | Creates a network melee lobby. The match starts once a second participant connects.                                                                             |
| `--single --map FILE`     | Headless single-player melee against the built-in AI: free map slots are filled with computers of the same race, the match starts without a second participant. |

The port targets the original address layout of the 1.16.1 executable. Remastered, other patches, and modified `StarCraft.exe` builds are out of scope.

## Building on Windows

Building on Windows 10/11 requires Rust 1.85 or newer, Visual Studio Build Tools with the **Desktop development with C++** workload, and the Windows SDK. From the project root, run in PowerShell:

```powershell
rustup target add i686-pc-windows-msvc
cargo build --locked --release --target i686-pc-windows-msvc
```

The build produces **`target/i686-pc-windows-msvc/release/bwh.exe`**. To run, this EXE plus an installed game with whatever DLLs you pass via `-l` is enough. You can keep the launcher next to `StarCraft.exe` or pass the game path via `--exe`. The `--exe` path is resolved relative to the current PowerShell folder. The game's working directory becomes the folder of the selected `StarCraft.exe`.

Cross-building from Linux with a 32-bit MinGW-w64 toolchain:

```bash
rustup target add i686-pc-windows-gnu
CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc \
  cargo build --locked --release --target i686-pc-windows-gnu
```

The cross-build produces `target/i686-pc-windows-gnu/release/bwh.exe`.

## BWAPI against the built-in AI

From the game folder, with `bwh.exe` placed next to it:

```powershell
.\bwh.exe --headful -e StarCraft.exe -l bwapi-data/BWAPI.dll
```

For an automatic start, set the options in the existing `[auto_menu]` section of `bwapi-data/bwapi.ini`. Use a map path from your installation and change the opponent race as needed:

```ini
[auto_menu]
auto_menu = SINGLE_PLAYER
map = maps/(2)Example.scx
race = Zerg
enemy_count = 1
enemy_race = Terran
save_replay = maps/replays/%MAP%_$Y$m$d_$H$M$S.rep
```

BWAPI saves the replay after the match ends. For a bot loaded into the game as a DLL, list it in the `[ai]` section. If the bot runs as a separate BWAPI client, start the client separately. You can check option names against the template of your BWAPI version. [bwapi.ini template](https://github.com/bwapi/bwapi/blob/main/Release_Binary/Starcraft/bwapi-data/bwapi.ini)

The line `searching for games to join...` at startup without `--headful` means the launcher is waiting for a network lobby. For a UI-less match against the built-in AI, use `--single`:

```powershell
.\bwh.exe --single -e StarCraft.exe -m "maps/(2)Example.scx" -r Z --dll bwapi-data/BWAPI.dll
```

## Headless match between two participants

Open two PowerShell windows in the game folder. For two copies on one PC, make sure your BWAPI version provides the Local PC network mode (`SMEM`).

Host:

```powershell
.\bwh.exe --host --localpc --name Host --game TestMatch --map "maps/(2)Example.scx" --race Z --dll bwapi-data/BWAPI.dll
```

Second participant:

```powershell
.\bwh.exe --join --localpc --name Guest --game TestMatch --race T --dll bwapi-data/BWAPI.dll
```

For LAN, put `--lan` in both commands. For a direct UDP exchange, pass the other PC's address via `--lan-sendto IP`. `.\bwh.exe --help` prints every flag and its short form. The `-l` flag can be repeated. `--installpath PATH` sets the `InstallPath` value that BWAPI uses when looking for its configuration.

## Project layout

| File                 | Purpose                                                                                          |
|----------------------|--------------------------------------------------------------------------------------------------|
| `src/options.rs`     | Launcher argument parsing                                                                        |
| `src/launch.rs`      | Starting StarCraft, placing the launcher image, and handing off on the entry thread              |
| `src/image.rs`       | PE32 section placement, absolute address relocation, and import restoration                      |
| `src/runtime.rs`     | Memory allocation and output from the copied code through Win32                                  |
| `src/game/engine.rs` | Network lobby, match loading, and the game loop                                                  |
| `src/game/hooks.rs`  | Brood War, Storm, and Winsock function hooks, plus a Wine `ConnectNamedPipe` blocking workaround |
| `src/x86.rs`         | Instruction relocation into x86 trampolines via `iced-x86`                                       |

The launcher reads its own PE32, lays out the sections the way they must sit in memory, and relocates absolute addresses to the new base. On StarCraft's entry thread, the copy's imports are restored, then its hook-installation function runs. Control then returns to the game's original startup. All changes are made in the memory of the running process. The `StarCraft.exe` file on disk stays untouched.

The copied code uses Win32 for the heap, synchronization, and output. This lets the hooks run without re-entering the launcher's entry point and CRT initialization. The image copy stays in the process until the match ends. `BWAPI.dll` is still passed via `-l`.

`cargo test --locked` covers argument parsing, PE32 layout, address relocation, import restoration, and the x86 trampolines. To type-check for the MSVC x86 target, run `cargo check --locked --all-targets --target i686-pc-windows-msvc`. Running against real `StarCraft.exe` and `BWAPI.dll` has not been verified in every environment.
