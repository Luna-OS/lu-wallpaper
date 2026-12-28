//! `lu`: controls Lu Wallpaper from scripts, shortcuts and macro keyboards.

mod arguments;

use anyhow::{Context, Result, bail};
use arguments::{Action, parse};
use lu_core::{
    Settings,
    i18n::{self, tr},
    ipc::{Client, Request, Response, State, Target},
    paths::Paths,
    properties::{Control, Property},
    url,
};
use std::{io::Write, path::Path, process::ExitCode, time::Duration};

/// Exit code if a program needs the permission of the user first.
const NEEDS_CONFIRMATION: u8 = 2;

fn main() -> ExitCode {
    let settings = Settings::load(&Paths::new());
    i18n::set_language(settings.language);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match parse(&arguments).and_then(run) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(action: Action) -> Result<ExitCode> {
    match action {
        Action::Help => print(&arguments::help())?,
        Action::Version => print(&format!("lu {}\n", lu_core::VERSION))?,
        Action::Quit => match Client::connect() {
            Ok(mut client) => {
                client.call(&Request::Quit)?;
                // Otherwise the next command could still reach it.
                let gone = (0..100).any(|_| {
                    std::thread::sleep(Duration::from_millis(50));
                    Client::connect().is_err()
                });
                if !gone {
                    bail!(tr(
                        "Der Hintergrundprozess reagiert nicht",
                        "The background process does not respond"
                    ));
                }
            }
            // Not running, just as wanted.
            Err(_) => return Ok(ExitCode::SUCCESS),
        },
        Action::Start => {
            Client::connect_or_start()?;
        }
        Action::List { json } => {
            let state = state(&mut Client::connect_or_start()?)?;
            if json {
                print(&format!(
                    "{}\n",
                    serde_json::to_string_pretty(&state.library)?
                ))?;
            } else {
                let mut text = String::new();
                for w in &state.library {
                    text += &format!("{}\t{:?}\t{}\n", w.id, w.kind, w.title);
                }
                print(&text)?;
            }
        }
        Action::Status { json } => {
            let state = state(&mut Client::connect_or_start()?)?;
            print(&if json {
                let mut value = serde_json::to_value(&state)?;
                // `list` is the place for this.
                value.as_object_mut().context("state")?.remove("library");
                format!("{}\n", serde_json::to_string_pretty(&value)?)
            } else {
                describe(&state)
            })?;
        }
        Action::Add {
            source,
            allow_programs,
        } => {
            let mut client = Client::connect_or_start()?;
            return Ok(match add(&mut client, &source, allow_programs)? {
                Some(id) => {
                    print(&format!("{id}\n"))?;
                    ExitCode::SUCCESS
                }
                None => ExitCode::from(NEEDS_CONFIRMATION),
            });
        }
        Action::Set {
            source,
            monitor,
            allow_programs,
        } => {
            let mut client = Client::connect_or_start()?;
            let target = if source == "random" {
                Target::Random
            } else if state(&mut client)?.wallpaper(&source).is_some() {
                Target::Id(source)
            } else {
                match add(&mut client, &source, allow_programs)? {
                    Some(id) => Target::Id(id),
                    None => return Ok(ExitCode::from(NEEDS_CONFIRMATION)),
                }
            };
            client.call(&Request::SetWallpaper { target, monitor })?;
        }
        Action::Properties { id, monitor } => {
            let mut client = Client::connect_or_start()?;
            let id = match id {
                Some(id) => id,
                None => running_id(&state(&mut client)?, monitor)?,
            };
            let response = client.call(&Request::GetProperties { id, monitor })?;
            if let Response::Properties { properties } = response {
                print(&properties.iter().map(describe_property).collect::<String>())?;
            }
        }
        Action::Send(request) => {
            Client::connect_or_start()?.call(&request)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `println!` would panic if the reader of a pipe hangs up.
fn print(text: &str) -> Result<()> {
    match std::io::stdout().lock().write_all(text.as_bytes()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

fn state(client: &mut Client) -> Result<State> {
    match client.call(&Request::GetState)? {
        Response::State { state } => Ok(*state),
        other => bail!("{other:?}"),
    }
}

/// `None` if a program is waiting for confirmation.
fn add(client: &mut Client, source: &str, allow_programs: bool) -> Result<Option<String>> {
    let path = Path::new(source);
    let request = if path.exists() {
        Request::Import {
            path: std::path::absolute(path)?,
            allow_programs,
        }
    } else if let Some(url) = url::normalize(source) {
        Request::AddUrl { url }
    } else {
        bail!(
            "{}: {source}",
            tr("Weder Datei noch Adresse", "Neither a file nor an address")
        );
    };
    match client.call(&request)? {
        Response::Added { id } => Ok(Some(id)),
        Response::ConfirmProgram { title } => {
            eprintln!(
                "{}",
                tr(
                    "„{}“ startet ein Programm. Nur mit --allow-programs, wenn du der Quelle vertraust.",
                    "\"{}\" starts a program. Add --allow-programs if you trust the source.",
                )
                .replace("{}", &title)
            );
            Ok(None)
        }
        other => bail!("{other:?}"),
    }
}

fn running_id(state: &State, monitor: Option<usize>) -> Result<String> {
    let monitor = match monitor {
        Some(n) => state.monitors.iter().find(|m| m.index == n),
        None => state.monitors.iter().find(|m| m.primary),
    };
    monitor
        .and_then(|m| state.active_on(&m.id))
        .map(|a| a.id.clone())
        .with_context(|| {
            tr("Dort läuft kein Wallpaper", "No wallpaper is running there").to_owned()
        })
}

fn describe(state: &State) -> String {
    let mut text = String::new();
    for m in &state.monitors {
        text += &format!(
            "{} {}: {} ({}x{}{})\n",
            tr("Monitor", "Monitor"),
            m.index,
            m.name,
            m.bounds.w,
            m.bounds.h,
            if m.primary {
                tr(", Hauptmonitor", ", primary")
            } else {
                ""
            },
        );
        let Some(active) = state.active_on(&m.id) else {
            continue;
        };
        let title = state
            .wallpaper(&active.id)
            .map_or(active.id.as_str(), |w| &w.title);
        let status = match (&active.error, active.ready) {
            (Some(error), _) => error.clone(),
            (None, false) => tr("lädt", "loading").to_owned(),
            (None, true) => match active.playback {
                lu_core::playback::Playback::Playing => tr("läuft", "playing"),
                lu_core::playback::Playback::Paused => tr("pausiert", "paused"),
                lu_core::playback::Playback::Hidden => tr("verdeckt, schläft", "covered, asleep"),
            }
            .to_owned(),
        };
        text += &format!("    {title} - {status}\n");
    }
    text += &format!(
        "{}: {} %\n",
        tr("Lautstärke", "Volume"),
        state.settings.volume
    );
    text
}

fn describe_property(p: &Property) -> String {
    let Some(value) = p.control.value() else {
        return String::new();
    };
    let hint = match &p.control {
        Control::Slider { min, max, .. } => format!("{min} - {max}"),
        Control::Dropdown { items, .. } => items
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{i} = {t}"))
            .collect::<Vec<_>>()
            .join(", "),
        Control::FolderDropdown { items, .. } => items.join(", "),
        Control::Checkbox { .. } => "true, false".into(),
        _ => String::new(),
    };
    format!("{}={value}\t{}\t{hint}\n", p.name, p.text)
}
