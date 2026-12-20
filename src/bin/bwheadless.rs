extern crate alloc;

#[cfg(all(windows, target_arch = "x86"))]
#[path = "../game/mod.rs"]
mod game;
#[cfg(any(test, all(windows, target_arch = "x86")))]
#[path = "../image.rs"]
mod image;
#[cfg(all(windows, target_arch = "x86"))]
#[path = "../launch.rs"]
mod launch;
#[path = "../options.rs"]
mod options;
#[cfg(all(windows, target_arch = "x86"))]
#[path = "../runtime.rs"]
mod runtime;
#[cfg(all(windows, target_arch = "x86"))]
#[path = "../win.rs"]
mod win;
#[cfg(any(test, all(windows, target_arch = "x86")))]
#[path = "../x86.rs"]
mod x86;

const USAGE: &str = "Usage: bwheadless [options]

  -e, --exe FILE              Game executable (default: StarCraft.exe)
      --headful               Run the game with its native UI
  -h, --host N                Host a headless melee game, starting once N
                              players (1..=8) have taken slots (requires --map)
      --single                A single player game against the built-in AI.
                              Headless (experimental): no lobby, no countdown;
                              the map comes from -m or, failing that, the
                              auto_menu map in bwapi-data/bwapi.ini beside
                              the game executable. With --headful: BWAPI
                              auto_menu reads the map from its own ini
  -j, --join                  Join a headless game (default)
  -n, --name NAME             Player name (default: playername)
  -g, --game NAME             Host game name or exact join filter
  -m, --map FILE              Map for the hosted game
  -r, --race RACE             Zerg/Terran/Protoss/Random, Z/T/P/R, or ID
  -l, --dll FILE              Load a DLL into the game (repeatable)
      --networkprovider NAME  Storm network provider (default: SMEM)
      --lan                   Use UDP LAN (UDPN)
      --localpc               Use BWAPI Local PC (SMEM)
      --lan-sendto IP         Override the LAN destination IPv4 address
      --installpath PATH      Override BWAPI's StarCraft InstallPath
  -gs, --latency-frames N    Host only: frames per network turn (default: 0).
                              Higher values run faster: 6 is roughly twice
                              the throughput of 0 or 3, 12 hangs a pair
      --max-frames N         Exit cleanly once the frame counter reaches N
                              (default: 0 = unlimited). A frame budget for
                              batch runs
      --debug-suspend        Start StarCraft initialized but suspended and
                              wait for ENTER: attach a debugger meanwhile
      --help                  Show this help
";

fn main() {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("bwheadless: arguments must be valid Unicode");
        std::process::exit(2);
    };
    let options = match options::parse(&args) {
        Ok(Some(options)) => options,
        Ok(None) => {
            print!("{}", USAGE);
            return;
        }
        Err(error) => {
            eprintln!("bwheadless: {error}\nUse --help for usage.");
            std::process::exit(2);
        }
    };
    #[cfg(all(windows, target_arch = "x86"))]
    let result = launch::run(&options);
    #[cfg(not(all(windows, target_arch = "x86")))]
    let result: Result<u32, String> = {
        let _ = options;
        Err("the game launcher requires a 32-bit Windows build".into())
    };
    match result {
        Ok(0) => {}
        Ok(code) => std::process::exit(code as i32),
        Err(error) => {
            eprintln!("bwheadless: {error}");
            std::process::exit(1);
        }
    }
}
