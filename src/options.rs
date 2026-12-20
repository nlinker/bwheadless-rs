use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub exe: PathBuf,
    pub headful: bool,
    pub host: bool,
    /// Player count for -h: the match starts once this many slots are taken.
    pub player_count: u32,
    /// Reserved: a true single player game against the built-in AI.
    /// Only --single --headful (BWAPI auto_menu) works today.
    pub single: bool,
    /// Host only: frames per network turn (create info byte 0x26).
    /// Higher values trade input latency for throughput: 0/3 ~61 fps,
    /// 6 ~116 fps, 12 hangs the pair on this build.
    pub latency_frames: u8,
    /// Exit cleanly once the frame counter reaches this value
    /// (0 = unlimited). A frame budget for batch runs.
    pub max_frames: u32,
    /// Start StarCraft fully initialized but suspended and wait for
    /// ENTER before letting it run: attach a debugger meanwhile.
    pub debug_suspend: bool,
    pub name: String,
    pub game: String,
    pub map: Option<PathBuf>,
    pub race: i32,
    pub dlls: Vec<PathBuf>,
    pub provider: u32,
    pub lan_sendto: Option<Ipv4Addr>,
    pub install_path: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exe: "StarCraft.exe".into(),
            headful: false,
            host: false,
            player_count: 0,
            single: false,
            latency_frames: 0,
            max_frames: 0,
            debug_suspend: false,
            name: "playername".into(),
            game: String::new(),
            map: None,
            race: 6,
            dlls: Vec::new(),
            provider: u32::from_be_bytes(*b"SMEM"),
            lan_sendto: None,
            install_path: None,
        }
    }
}

/// The auto_menu map from the bwapi.ini beside the game executable, which
/// is where BWAPI looks when BWAPI_CONFIG_INI is not set.
fn auto_menu_map(exe: &Path) -> Result<Option<PathBuf>, String> {
    let base = exe
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let ini = base.join("bwapi-data").join("bwapi.ini");
    let Ok(text) = std::fs::read_to_string(&ini) else {
        return Ok(None);
    };
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let Some(value) = line.strip_prefix("map=") else {
            continue;
        };
        let value = value.trim();
        if !value.is_empty() {
            let path = Path::new(value);
            return Ok(Some(if path.is_absolute() {
                path.to_path_buf()
            } else {
                base.join(path)
            }));
        }
    }
    Ok(None)
}

pub fn parse(args: &[String]) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = args.iter();

    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .map(String::as_str)
                .ok_or_else(|| format!("{flag} requires an argument"))
        };
        match flag.as_str() {
            "--help" => return Ok(None),
            "-e" | "--exe" => options.exe = value()?.into(),
            "-h" | "--host" => {
                let value = value()?;
                let count: u32 = value
                    .parse()
                    .map_err(|_| format!("invalid player count: {value}"))?;
                if !(1..=8).contains(&count) {
                    return Err(format!("player count must be 1..=8: {count}"));
                }
                options.host = true;
                options.player_count = count;
            }
            "-j" | "--join" => {
                options.host = false;
                options.player_count = 0;
                options.single = false;
            }
            "-n" | "--name" => options.name = value()?.into(),
            "-g" | "--game" => options.game = value()?.into(),
            "-m" | "--map" => options.map = Some(value()?.into()),
            "-r" | "--race" => {
                let value = value()?;
                options.race = match value.to_ascii_lowercase().as_str() {
                    "zerg" | "z" => 0,
                    "terran" | "t" => 1,
                    "protoss" | "p" => 2,
                    "random" | "r" => 6,
                    _ => value
                        .parse()
                        .map_err(|_| format!("invalid race: {value}"))?,
                };
            }
            "-l" | "--dll" => options.dlls.push(value()?.into()),
            "--lan" => options.provider = u32::from_be_bytes(*b"UDPN"),
            "--localpc" => options.provider = u32::from_be_bytes(*b"SMEM"),
            "--networkprovider" => {
                let name = value()?;
                if name.len() > 4 || !name.bytes().all(|c| c.is_ascii_graphic()) {
                    return Err(format!("invalid Storm provider: {name}"));
                }
                options.provider = name.bytes().fold(0, |id, c| (id << 8) | u32::from(c));
            }
            "--lan-sendto" => {
                let ip = value()?;
                options.lan_sendto = Some(
                    ip.parse()
                        .map_err(|_| format!("invalid IPv4 address: {ip}"))?,
                );
            }
            "-gs" | "--latency-frames" => {
                let value = value()?;
                options.latency_frames = value
                    .parse()
                    .map_err(|_| format!("invalid latency frame count: {value}"))?;
            }
            "--max-frames" => {
                let value = value()?;
                options.max_frames = value
                    .parse()
                    .map_err(|_| format!("invalid frame limit: {value}"))?;
            }
            "--installpath" => options.install_path = Some(value()?.into()),
            "--headful" => options.headful = true,
            "--debug-suspend" => options.debug_suspend = true,
            "--single" => options.single = true,
            _ => return Err(format!("unknown option: {flag}")),
        }
    }

    if options.single {
        if options.host {
            return Err("--single replaces --host: pass only one of them".into());
        }
        if !options.headful {
            if options.map.is_none() {
                // The engine builds the create record itself, before BWAPI
                // loads, so the map must be known here. Without -m take the
                // auto_menu map from the ini BWAPI itself would find.
                options.map = auto_menu_map(&options.exe)?;
                if options.map.is_none() {
                    return Err("--single requires --map FILE".into());
                }
            }
            // Experimental: a headless single player game rides the proven
            // SMEM host flow alone, then the engine switches the match to
            // single player routing before the first frame.
            options.host = true;
            options.player_count = 1;
        }
        // Headful leaves the map to BWAPI auto_menu, which reads the ini.
    }
    if options.host {
        if options.map.is_none() {
            return Err("--host requires --map FILE".into());
        }
        if options.game.is_empty() {
            options.game.clone_from(&options.name);
        }
    }
    Ok(Some(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_flags(flags: &[&str]) -> Result<Option<Options>, String> {
        parse(
            &flags
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn original_defaults_and_host_defaults() {
        assert_eq!(parse_flags(&[]).unwrap(), Some(Options::default()));
        let host = parse_flags(&["-h", "2", "-m", "maps/(2)Map.scx", "-n", "bot", "-r", "Z"])
            .unwrap()
            .unwrap();
        assert!(host.host);
        assert_eq!(host.player_count, 2);
        assert_eq!(host.game, "bot");
        assert_eq!(host.race, 0);
        assert!(parse_flags(&["-h"]).is_err());
        assert!(parse_flags(&["-h", "0", "-m", "maps/(2)Map.scx"]).is_err());
        assert!(parse_flags(&["-h", "9", "-m", "maps/(2)Map.scx"]).is_err());
    }

    #[test]
    fn flags_are_processed_in_order() {
        let options = parse_flags(&[
            "-h",
            "2",
            "-j",
            "-g",
            "match",
            "--lan",
            "--localpc",
            "--networkprovider",
            "UDPN",
            "-l",
            "one.dll",
            "-l",
            "two.dll",
            "--lan-sendto",
            "192.0.2.13",
        ])
        .unwrap()
        .unwrap();
        assert!(!options.host);
        assert_eq!(options.game, "match");
        assert_eq!(options.provider, u32::from_be_bytes(*b"UDPN"));
        assert_eq!(
            options.dlls,
            [PathBuf::from("one.dll"), PathBuf::from("two.dll")]
        );
        assert_eq!(options.lan_sendto, Some(Ipv4Addr::new(192, 0, 2, 13)));
    }

    #[test]
    fn help_and_invalid_values() {
        assert_eq!(parse_flags(&["--help"]).unwrap(), None);
        for flags in [
            &["-m"][..],
            &["-r", "not-a-race"],
            &["--lan-sendto", "1.2.3.256"],
            &["--foo"],
        ] {
            assert!(parse_flags(flags).is_err());
        }
    }

    #[test]
    fn latency_frames_defaults_and_parses() {
        assert_eq!(Options::default().latency_frames, 0);
        let host = parse_flags(&["-h", "2", "-m", "maps/(2)Map.scx", "--latency-frames", "6"])
            .unwrap()
            .unwrap();
        assert_eq!(host.latency_frames, 6);
        let short = parse_flags(&["-h", "1", "-m", "maps/(2)Map.scx", "-gs", "3"])
            .unwrap()
            .unwrap();
        assert_eq!(short.latency_frames, 3);
        assert!(parse_flags(&["-h", "1", "-m", "maps/(2)Map.scx", "-gs", "256"]).is_err());
        assert!(parse_flags(&["-h", "1", "-m", "maps/(2)Map.scx", "-gs"]).is_err());
        let limited =
            parse_flags(&["--single", "-m", "maps/(2)Map.scx", "--max-frames", "500"]).unwrap();
        assert_eq!(limited.unwrap().max_frames, 500);
        assert!(parse_flags(&["--max-frames", "x"]).is_err());
        assert!(parse_flags(&["--max-frames"]).is_err());
    }

    #[test]
    fn single_modes() {
        let headful = parse_flags(&["--single", "--headful", "-m", "maps/(2)Map.scx"])
            .unwrap()
            .unwrap();
        assert!(headful.single && headful.headful && !headful.host);
        // Headless single rides the SMEM host flow alone.
        let headless = parse_flags(&["--single", "-m", "maps/(2)Map.scx"])
            .unwrap()
            .unwrap();
        assert!(headless.single && headless.host && headless.player_count == 1);
        assert!(parse_flags(&["--single", "-h", "1", "-m", "maps/(2)Map.scx"]).is_err());
        // Headful single needs no map: BWAPI auto_menu reads the ini.
        assert!(parse_flags(&["--single", "--headful"]).is_ok_and(|o| o.is_some()));
        assert!(parse_flags(&["--single"]).is_err());
        let join = parse_flags(&["--single", "--headful", "-m", "maps/(2)Map.scx", "-j"])
            .unwrap()
            .unwrap();
        assert!(!join.single && !join.host);
    }
}
