//! Command-line options every `orr_app` program understands.

use std::iter::Peekable;
use std::net::SocketAddr;
use std::path::PathBuf;

use crate::frame_limit::FrameLimit;
use crate::quality::Quality;

/// Frames drawn before a screenshot when `--frames` is not given.
pub const DEFAULT_FRAMES: u32 = 30;
/// Window and screenshot size when `--size` is not given.
pub const DEFAULT_SIZE: (u32, u32) = (900, 900);

pub const USAGE: &str = "options:
  --screenshot <png>  draw --frames frames, save one picture, then quit
  --frames <n>        frames drawn before the picture (default 30)
  --ticks <n>         run the sim to tick n, then hold it there
  --size <WxH>        window size, and the size of the picture (default 900x900)
  --no-vsync          do not wait for the display in this run
  --fps-limit <n>     draw at most n pictures a second in this run (30 to 1000; 0: no limit)
  --record <file>     write the game to a file when it ends, also when it crashes; a file that exists
                      stays, the new one gets a number (bug.orrp, bug-2.orrp)
  --replay <file>     watch a recorded game again; with --ticks, from the start to tick n at once.
                      K pauses and goes on, J and L jump a second back and on, comma and period go
                      one tick back and on
  --times             show where the time of a picture and of a tick goes, and print it when the game ends
  --quality <level>   low, medium or high: how much work the 3D pictures of this run take
  --host [port|addr]  run a relay server in this process and play on it (default 127.0.0.1:7777;
                      use 0.0.0.0:7777 for other PCs); the game starts when every player joined
  --connect <addr>    play on a relay server (host:port), for example one started with --host
  --slot <n>          with --connect: ask for this slot (to take a slot back with --token)
  --token <n>         with --connect: the token a window printed, to take its slot back
  --erp [port|addr]   let tools such as `orr` look at and change this game while it runs
                      (default 127.0.0.1:7777; needs a build with `--features orr_app/erp`
                      and one of the two options below; not for --host or --connect)
  --erp-dev           with --erp: no token, every local program may do everything
                      (loopback addresses only)
  --erp-token <n:t:c> with --erp: a token as name:token:capabilities (repeatable)
  --help              print this text";

/// Where `--host` listens when no address is given.
pub const DEFAULT_HOST: &str = "127.0.0.1:7777";

/// The default of `--erp` is the address that `orr` connects to without `--erp`.
#[cfg(feature = "erp")]
pub const DEFAULT_ERP: &str = DEFAULT_HOST;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub screenshot: Option<PathBuf>,
    pub frames: u32,
    pub ticks: Option<u64>,
    pub size: (u32, u32),
    /// `size` came from `--size`; a remembered window size is not used then.
    pub size_given: bool,
    /// `--no-vsync` clears it; the remembered choice is neither used nor changed then.
    pub vsync: bool,
    /// `--fps-limit`; a remembered one is neither used nor changed then.
    pub(crate) fps_limit: Option<FrameLimit>,
    /// `--quality`; a remembered one is neither used nor changed then.
    pub quality: Option<Quality>,
    /// `--times` (see [`crate::times`]).
    pub times: bool,
    pub help: bool,
    /// `--host`: the address text after it (empty for the default).
    pub host: Option<String>,
    /// `--connect`: the server address.
    pub connect: Option<String>,
    pub slot: Option<u8>,
    pub token: u64,
    /// `--erp`: the address text after it (empty for the default).
    pub erp: Option<String>,
    pub erp_dev: bool,
    /// `--record` and `--replay` (see [`crate::recording`]).
    pub record: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    /// `--erp-token` values, as `name:token:capabilities`.
    pub erp_tokens: Vec<String>,
}

/// How a run gets its simulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// No server: the app runs the game itself (the default).
    Offline,
    /// A relay server in this process on `bind`, and this window plays on it.
    Host { bind: SocketAddr },
    /// This window plays on the relay server at `addr`.
    Connect { addr: String },
}

impl Default for Args {
    fn default() -> Self {
        Self {
            screenshot: None,
            frames: DEFAULT_FRAMES,
            ticks: None,
            size: DEFAULT_SIZE,
            size_given: false,
            vsync: true,
            fps_limit: None,
            quality: None,
            times: false,
            help: false,
            host: None,
            connect: None,
            slot: None,
            token: 0,
            erp: None,
            erp_dev: false,
            record: None,
            replay: None,
            erp_tokens: Vec::new(),
        }
    }
}

impl Args {
    pub fn from_env() -> Result<Self, String> {
        Self::parse(std::env::args().skip(1))
    }

    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut out = Self::default();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--screenshot" => out.screenshot = Some(PathBuf::from(value(&mut args, "--screenshot")?)),
                "--frames" => out.frames = whole("--frames", &value(&mut args, "--frames")?)?,
                "--ticks" => out.ticks = Some(whole("--ticks", &value(&mut args, "--ticks")?)?),
                "--size" => {
                    out.size = size(&value(&mut args, "--size")?)?;
                    out.size_given = true;
                }
                "--no-vsync" => out.vsync = false,
                "--fps-limit" => out.fps_limit = Some(FrameLimit::from_option(&value(&mut args, "--fps-limit")?)?),
                "--quality" => {
                    let name = value(&mut args, "--quality")?;
                    out.quality = Some(Quality::from_name(&name).ok_or_else(|| format!("--quality needs low, medium or high, got '{name}'"))?);
                }
                // The address is optional: the next word is one unless it is another option.
                "--host" => out.host = Some(args.next_if(|next| !next.starts_with("--")).unwrap_or_default()),
                "--connect" => out.connect = Some(value(&mut args, "--connect")?),
                "--slot" => out.slot = Some(whole("--slot", &value(&mut args, "--slot")?)?),
                "--token" => out.token = whole("--token", &value(&mut args, "--token")?)?,
                "--erp" => out.erp = Some(args.next_if(|next| !next.starts_with("--")).unwrap_or_default()),
                "--record" => out.record = Some(PathBuf::from(value(&mut args, "--record")?)),
                "--replay" => out.replay = Some(PathBuf::from(value(&mut args, "--replay")?)),
                "--erp-dev" => out.erp_dev = true,
                "--erp-token" => out.erp_tokens.push(value(&mut args, "--erp-token")?),
                "--times" => out.times = true,
                "--help" | "-h" => out.help = true,
                other => return Err(format!("unknown option '{other}'
{USAGE}")),
            }
        }
        if out.host.is_some() && out.connect.is_some() {
            return Err("--host and --connect cannot be used together".to_string());
        }
        if (out.slot.is_some() || out.token != 0) && out.connect.is_none() {
            return Err("--slot and --token need --connect".to_string());
        }
        if out.record.is_some() && out.replay.is_some() {
            return Err("--record and --replay cannot be used together".to_string());
        }
        if out.replay.is_some() && (out.host.is_some() || out.connect.is_some() || out.erp.is_some()) {
            return Err("--replay plays a recording on this computer: not with --host, --connect or --erp".to_string());
        }
        if out.record.is_some() && out.erp.is_some() {
            return Err("--record does not work with --erp (`orr sim stop --replay-out <file>` writes that recording)".to_string());
        }
        out.erp_options()?;
        Ok(out)
    }

    fn erp_options(&self) -> Result<(), String> {
        if self.erp.is_none() {
            let extra = self.erp_dev || !self.erp_tokens.is_empty();
            return if extra { Err("--erp-dev and --erp-token need --erp".to_string()) } else { Ok(()) };
        }
        if self.host.is_some() || self.connect.is_some() {
            return Err("--erp cannot be used with --host or --connect: an edit would change the game on this computer only, \
                        and the players would no longer agree"
                .to_string());
        }
        if self.ticks.is_some() {
            return Err("--erp cannot be used with --ticks: the tools decide which ticks run (`orr sim step`)".to_string());
        }
        match (self.erp_dev, self.erp_tokens.is_empty()) {
            (true, false) => Err("--erp-dev and --erp-token cannot be combined".to_string()),
            (false, true) => Err("--erp needs --erp-token name:token:capabilities, or --erp-dev for local development".to_string()),
            _ => Ok(()),
        }
    }

    /// Where `--erp` listens; `None` without it.
    #[cfg(feature = "erp")]
    pub fn erp_address(&self) -> Result<Option<SocketAddr>, String> {
        self.erp.as_deref().map(|text| address("--erp", DEFAULT_ERP, text)).transpose()
    }

    /// Offline, hosting or connecting, as the command line says.
    pub fn mode(&self) -> Result<RunMode, String> {
        match (&self.host, &self.connect) {
            (Some(text), _) => Ok(RunMode::Host { bind: address("--host", DEFAULT_HOST, text)? }),
            (None, Some(addr)) => Ok(RunMode::Connect { addr: addr.clone() }),
            (None, None) => Ok(RunMode::Offline),
        }
    }
}

fn value(args: &mut Peekable<impl Iterator<Item = String>>, name: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("{name} needs a value"))
}

/// `""` is the default address, `7777` a port on the loopback address, anything else `addr:port`.
fn address(option: &str, default: &str, text: &str) -> Result<SocketAddr, String> {
    if text.is_empty() {
        return Ok(default.parse().expect("the default address is valid"));
    }
    if let Ok(port) = text.parse::<u16>() {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    text.parse().map_err(|_| format!("{option} needs a port or addr:port, got '{text}'"))
}

fn whole<T: std::str::FromStr>(name: &str, text: &str) -> Result<T, String> {
    text.parse().map_err(|_| format!("{name} needs a whole number, got '{text}'"))
}

fn size(text: &str) -> Result<(u32, u32), String> {
    let bad = || format!("--size needs WIDTHxHEIGHT, got '{text}'");
    let (w, h) = text.split_once('x').ok_or_else(bad)?;
    let (w, h): (u32, u32) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
    if w == 0 || h == 0 {
        return Err(bad());
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Args, String> {
        Args::parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn a_run_records_or_replays() {
        assert_eq!(parse("--record a.orrp --ticks 5").unwrap().record, Some("a.orrp".into()));
        assert_eq!(parse("--replay a.orrp").unwrap().replay, Some("a.orrp".into()));
        assert!(parse("--record").unwrap_err().contains("needs a value"));
        assert!(parse("--record a --replay b").unwrap_err().contains("together"));
        for other in ["--host", "--connect 127.0.0.1:1", "--erp --erp-dev"] {
            assert!(parse(&format!("--replay a {other}")).unwrap_err().contains("on this computer"), "{other}");
            assert_eq!(parse(&format!("--record a {other}")).is_ok(), !other.starts_with("--erp"), "{other}");
        }
    }

    #[test]
    fn no_arguments_give_the_defaults() {
        assert_eq!(parse("").unwrap(), Args::default());
    }

    #[test]
    fn every_option_is_read() {
        let a = parse("--screenshot out.png --frames 12 --ticks 90 --size 640x480 --no-vsync --fps-limit 75 --quality low --times").unwrap();
        assert_eq!(a.screenshot, Some(PathBuf::from("out.png")));
        assert_eq!((a.frames, a.ticks, a.size, a.size_given, a.vsync), (12, Some(90), (640, 480), true, false));
        assert_eq!((a.quality, a.fps_limit, a.times), (Some(Quality::Low), Some(FrameLimit::new(Some(75))), true));
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(parse("--frames").unwrap_err().contains("needs a value"));
        assert!(parse("--frames x").unwrap_err().contains("whole number"));
        assert!(parse("--ticks -1").is_err());
        assert!(parse("--size 640").is_err());
        assert!(parse("--size 0x10").is_err());
        assert!(parse("--quality best").unwrap_err().contains("low, medium or high"));
        assert!(parse("--fps-limit 5").unwrap_err().contains("30 to 1000"));
        assert!(parse("--bogus").unwrap_err().contains("unknown option"));
    }

    #[test]
    fn the_run_mode_follows_host_and_connect() {
        assert_eq!(parse("").unwrap().mode().unwrap(), RunMode::Offline);
        assert_eq!(parse("--host").unwrap().mode().unwrap(), RunMode::Host { bind: DEFAULT_HOST.parse().unwrap() });
        assert_eq!(parse("--host 9000").unwrap().mode().unwrap(), RunMode::Host { bind: "127.0.0.1:9000".parse().unwrap() });
        assert_eq!(parse("--host 0.0.0.0:7777").unwrap().mode().unwrap(), RunMode::Host { bind: "0.0.0.0:7777".parse().unwrap() });
        // The address is optional: another option after --host is not read as its value.
        let a = parse("--host --screenshot a.png").unwrap();
        assert_eq!((a.host.as_deref(), a.screenshot), (Some(""), Some(PathBuf::from("a.png"))));
        let a = parse("--connect 127.0.0.1:7777 --slot 1 --token 5").unwrap();
        assert_eq!(a.mode().unwrap(), RunMode::Connect { addr: "127.0.0.1:7777".to_string() });
        assert_eq!((a.slot, a.token), (Some(1), 5));
    }

    #[test]
    fn network_options_must_fit_together() {
        assert!(parse("--host --connect 127.0.0.1:1").unwrap_err().contains("cannot be used together"));
        assert!(parse("--slot 1").unwrap_err().contains("need --connect"));
        assert!(parse("--host --token 3").unwrap_err().contains("need --connect"));
        assert!(parse("--connect").unwrap_err().contains("needs a value"));
        assert!(parse("--host abc").unwrap().mode().unwrap_err().contains("port or addr:port"));
    }

    #[test]
    fn the_tool_host_is_asked_for_and_never_shared_with_a_network_game() {
        assert_eq!(parse("").unwrap().erp, None);
        let a = parse("--erp --erp-dev").unwrap();
        assert_eq!((a.erp.as_deref(), a.erp_dev), (Some(""), true));
        assert_eq!(parse("--erp 9000 --erp-token me:s3cret:read").unwrap().erp_tokens, ["me:s3cret:read"]);
        assert!(parse("--erp").unwrap_err().contains("--erp-dev"));
        assert!(parse("--erp-dev").unwrap_err().contains("need --erp"));
        assert!(parse("--erp --erp-dev --erp-token a:b:all").unwrap_err().contains("cannot be combined"));
        assert!(parse("--erp --erp-dev --host").unwrap_err().contains("would no longer agree"));
        assert!(parse("--erp --erp-dev --connect 127.0.0.1:1").unwrap_err().contains("would no longer agree"));
        assert!(parse("--erp --erp-dev --ticks 5").unwrap_err().contains("orr sim step"));
    }

    #[test]
    fn help_is_a_flag_not_an_error() {
        assert!(parse("--help").unwrap().help);
    }
}
