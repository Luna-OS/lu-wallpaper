//! Protocol between the background process and UI / CLI: one JSON object per line over a named
//! pipe.

use crate::{
    APP_NAME,
    i18n::tr,
    model::{Monitor, Wallpaper},
    playback::Playback,
    properties::{Property, Values},
    settings::{Arrangement, Settings},
};
use anyhow::{Context, Result, bail};
use interprocess::local_socket::{GenericNamespaced, Stream, ToNsName, traits::Stream as _};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Longest accepted message.
const MAX_LINE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    GetState,
    /// Keeps the connection open and sends a new state after every change.
    Subscribe,
    /// `monitor`: number from the state, `None` = all.
    SetWallpaper {
        target: Target,
        monitor: Option<usize>,
    },
    CloseWallpaper {
        monitor: Option<usize>,
    },
    /// Adds a file, folder or package. Known files return their existing entry.
    Import {
        path: PathBuf,
        allow_programs: bool,
    },
    AddUrl {
        url: String,
    },
    Delete {
        id: String,
    },
    Export {
        id: String,
        path: PathBuf,
    },
    GetProperties {
        id: String,
        monitor: Option<usize>,
    },
    /// Properties that are missing keep their value.
    SetProperties {
        id: String,
        monitor: Option<usize>,
        values: Values,
    },
    ResetProperties {
        id: String,
        monitor: Option<usize>,
    },
    /// Changes properties of whatever is running right now.
    SetActiveProperties {
        monitor: Option<usize>,
        values: Values,
    },
    Seek {
        monitor: Option<usize>,
        position: Seek,
    },
    /// Partial update of the settings.
    PatchSettings {
        patch: Value,
    },
    SetVolume {
        volume: Amount,
    },
    SetPaused {
        paused: Option<bool>,
    },
    SetDesktopIcons {
        visible: bool,
    },
    Screenshot {
        monitor: Option<usize>,
        path: PathBuf,
    },
    ShowUi,
    Screensaver,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Id(String),
    Random,
}

/// Percent, absolute or relative to the current value.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    To(f64),
    By(f64),
}

pub type Seek = Amount;

impl Amount {
    /// `50`, `+10` or `-10`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let value: f64 = text.parse().ok().filter(|v: &f64| v.is_finite())?;
        Some(if text.starts_with(['+', '-']) {
            Self::By(value)
        } else {
            Self::To(value)
        })
    }

    pub fn apply(self, current: f64) -> f64 {
        match self {
            Self::To(v) => v,
            Self::By(v) => current + v,
        }
        .clamp(0.0, 100.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Ok,
    State {
        state: Box<State>,
    },
    Properties {
        properties: Vec<Property>,
    },
    /// Id of the new library entry.
    Added {
        id: String,
    },
    /// The package starts a program. Repeat with `allow_programs` once the user agreed.
    ConfirmProgram {
        title: String,
    },
    Error {
        message: String,
    },
}

impl From<Result<()>> for Response {
    fn from(result: Result<()>) -> Self {
        match result {
            Ok(()) => Self::Ok,
            Err(e) => Self::error(&e),
        }
    }
}

impl Response {
    pub fn error(e: &anyhow::Error) -> Self {
        Self::Error {
            message: format!("{e:#}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub version: String,
    pub monitors: Vec<Monitor>,
    pub active: Vec<Active>,
    pub library: Vec<Wallpaper>,
    pub settings: Settings,
    pub paused: bool,
}

/// A running wallpaper.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Active {
    pub id: String,
    /// Ids of the monitors it is shown on.
    pub monitors: Vec<String>,
    pub playback: Playback,
    /// The first frame is on the screen.
    pub ready: bool,
    pub error: Option<String>,
}

impl State {
    pub fn active_on(&self, monitor: &str) -> Option<&Active> {
        self.active
            .iter()
            .find(|a| a.monitors.iter().any(|m| m == monitor))
    }

    pub fn wallpaper(&self, id: &str) -> Option<&Wallpaper> {
        self.library.iter().find(|w| w.id == id)
    }

    /// With span and duplicate there is only one wallpaper for everything.
    pub fn is_per_monitor(&self) -> bool {
        self.settings.arrangement == Arrangement::Per
    }
}

/// Pipe name. Contains the user, otherwise two logged in users would share it.
pub fn socket_name() -> String {
    if let Ok(name) = std::env::var("LU_WALLPAPER_PIPE") {
        return name;
    }
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    let user: String = user
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!("lu-wallpaper-{user}")
}

pub fn write_line<T: Serialize>(out: &mut impl Write, message: &T) -> Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()?;
    Ok(())
}

/// `None` if the other side hung up.
pub fn read_line<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = Vec::new();
    input.take(MAX_LINE).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

/// Without this switch the background process opens the window, too.
pub const BACKGROUND: &str = "--background";

pub struct Client {
    stream: BufReader<Stream>,
}

impl Client {
    pub fn connect() -> Result<Self> {
        let name = socket_name().to_ns_name::<GenericNamespaced>()?;
        let stream = Stream::connect(name)
            .with_context(|| format!("{APP_NAME} {}", tr("läuft nicht", "is not running")))?;
        Ok(Self {
            stream: BufReader::new(stream),
        })
    }

    /// Starts the background process next to this program if none is running yet.
    pub fn connect_or_start() -> Result<Self> {
        if let Ok(client) = Self::connect() {
            return Ok(client);
        }
        let own = std::env::current_exe()?;
        Self::start(own.parent().unwrap_or(Path::new(".")))
    }

    /// Starts the background process of this folder.
    pub fn start(folder: &Path) -> Result<Self> {
        let program = folder.join(format!("lu-wallpaper{}", std::env::consts::EXE_SUFFIX));
        keep_output_private();
        Command::new(&program)
            .arg(BACKGROUND)
            // Windows does not let anybody delete the current folder of a running program.
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| program.display().to_string())?;
        // Virus scanners take their time with programs that they have never seen before.
        for _ in 0..400 {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(client) = Self::connect() {
                return Ok(client);
            }
        }
        Self::connect()
    }

    /// Ends the background process if there is one and waits until it no longer answers.
    pub fn quit_running() -> Result<()> {
        let Ok(mut client) = Self::connect() else {
            return Ok(());
        };
        client.call(&Request::Quit)?;
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            Self::connect().is_err()
        });
        if !gone {
            bail!(tr(
                "Der Hintergrundprozess reagiert nicht",
                "The background process does not respond"
            ));
        }
        Ok(())
    }

    pub fn request(&mut self, request: &Request) -> Result<Response> {
        write_line(self.stream.get_mut(), request)?;
        self.receive()
    }

    /// Next message of a subscription.
    pub fn receive(&mut self) -> Result<Response> {
        read_line(&mut self.stream)?
            .with_context(|| tr("Verbindung wurde beendet", "Connection was closed"))
    }

    /// Like `request`, but turns `Response::Error` into an error.
    pub fn call(&mut self, request: &Request) -> Result<Response> {
        match self.request(request)? {
            Response::Error { message } => bail!(message),
            other => Ok(other),
        }
    }
}

/// Windows hands the output of this process to every child, even if the child gets its own. The
/// background process would keep the pipe of `lu start | more` open until it is closed.
#[cfg(windows)]
fn keep_output_private() {
    const HANDLE_FLAG_INHERIT: u32 = 1;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn SetHandleInformation(handle: isize, mask: u32, flags: u32) -> i32;
    }
    // STD_INPUT_HANDLE, STD_OUTPUT_HANDLE and STD_ERROR_HANDLE. Fails harmlessly without a console.
    for which in [-10i32, -11, -12] {
        unsafe {
            SetHandleInformation(GetStdHandle(which.cast_unsigned()), HANDLE_FLAG_INHERIT, 0)
        };
    }
}

#[cfg(not(windows))]
fn keep_output_private() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_round_trip() {
        let requests = [
            Request::GetState,
            Request::SetWallpaper {
                target: Target::Id("ä".into()),
                monitor: Some(2),
            },
            Request::Import {
                path: "C:\\ä b.mp4".into(),
                allow_programs: false,
            },
            Request::Seek {
                monitor: None,
                position: Amount::By(-5.0),
            },
            Request::PatchSettings {
                patch: serde_json::json!({"volume": 3}),
            },
        ];
        let mut wire = Vec::new();
        for r in &requests {
            write_line(&mut wire, r).unwrap();
        }
        let mut input = wire.as_slice();
        for r in &requests {
            assert_eq!(read_line::<Request>(&mut input).unwrap().as_ref(), Some(r));
        }
        assert_eq!(read_line::<Request>(&mut input).unwrap(), None);
    }

    #[test]
    fn amounts() {
        assert_eq!(Amount::parse("50"), Some(Amount::To(50.0)));
        assert_eq!(Amount::parse("-10"), Some(Amount::By(-10.0)));
        assert_eq!(Amount::parse("NaN"), None);
        assert_eq!(Amount::By(30.0).apply(80.0), 100.0);
    }
}
