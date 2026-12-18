use std::net::Ipv4Addr;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub exe: PathBuf,
    pub headful: bool,
    pub host: bool,
    pub single: bool,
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
            single: false,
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
            "-h" | "--host" => options.host = true,
            "-j" | "--join" => {
                options.host = false;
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
            "--installpath" => options.install_path = Some(value()?.into()),
            "--headful" => options.headful = true,
            "--single" => options.single = true,
            _ => return Err(format!("unknown option: {flag}")),
        }
    }

    if options.host || options.single {
        if options.map.is_none() {
            return Err("--host and --single require --map FILE".into());
        }
        if options.game.is_empty() {
            options.game.clone_from(&options.name);
        }
    }
    if options.single && options.host {
        return Err("--single replaces --host: pass only one of them".into());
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
        let host = parse_flags(&["-h", "-m", "maps/(2)Map.scx", "-n", "bot", "-r", "Z"])
            .unwrap()
            .unwrap();
        assert!(host.host);
        assert_eq!(host.game, "bot");
        assert_eq!(host.race, 0);
        assert!(parse_flags(&["-h"]).is_err());
    }

    #[test]
    fn flags_are_processed_in_order() {
        let options = parse_flags(&[
            "-h",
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
    fn single_requires_a_map_and_alone() {
        let single = parse_flags(&["--single", "-m", "maps/(2)Map.scx", "-g", "solo"])
            .unwrap()
            .unwrap();
        assert!(single.single);
        assert!(!single.host);
        assert!(!parse_flags(&["--single"]).is_ok_and(|options| options.is_some()));
        assert!(parse_flags(&["--single", "-h", "-m", "maps/(2)Map.scx"]).is_err());
        let join = parse_flags(&["--single", "-m", "maps/(2)Map.scx", "-j"])
            .unwrap()
            .unwrap();
        assert!(!join.single && !join.host);
    }
}
