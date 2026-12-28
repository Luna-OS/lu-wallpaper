//! Command line of `lu`. Also understands the commands of Lively, so existing scripts continue to
//! work.

use anyhow::{Context, Result, bail};
use lu_core::{
    i18n::tr,
    ipc::{Amount, Request},
    properties::Values,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub enum Action {
    Help,
    Version,
    Start,
    Quit,
    List {
        json: bool,
    },
    Status {
        json: bool,
    },
    Add {
        source: String,
        allow_programs: bool,
    },
    Set {
        source: String,
        monitor: Option<usize>,
        allow_programs: bool,
    },
    Properties {
        id: Option<String>,
        monitor: Option<usize>,
    },
    /// Needs nothing but the answer "ok".
    Send(Request),
}

pub fn help() -> String {
    tr(
        "\
lu – steuert Lu Wallpaper

  lu set <Datei|Adresse|ID|random>    Wallpaper setzen
  lu close                            Wallpaper schließen
  lu add <Datei|Adresse>              nur zur Bibliothek hinzufügen
  lu list [--json]                    Bibliothek anzeigen
  lu status [--json]                  Monitore und laufende Wallpaper
  lu props [ID]                       Eigenschaften anzeigen
  lu prop <Name>=<Wert> ...           Eigenschaften des laufenden Wallpapers ändern
  lu seek <50|+5|-5>                  im Video springen (Prozent)
  lu volume <50|+5|-5>                Lautstärke
  lu pause | play | toggle            Wiedergabe
  lu icons <on|off>                   Desktop-Symbole ein- oder ausblenden
  lu config <Name>=<Wert> ...         Einstellungen ändern
  lu screenshot <Datei.png>           Bild des Wallpapers speichern
  lu screensaver                      Bildschirmschoner starten
  lu ui | start | quit                Fenster öffnen, Hintergrundprozess starten oder beenden

Optionen:
  -m, --monitor <Nummer>              nur dieser Monitor
  --allow-programs                    Wallpaper, die ein Programm starten, zulassen
",
        "\
lu – controls Lu Wallpaper

  lu set <file|address|id|random>     set a wallpaper
  lu close                            close the wallpaper
  lu add <file|address>               only add it to the library
  lu list [--json]                    show the library
  lu status [--json]                  monitors and running wallpapers
  lu props [id]                       show properties
  lu prop <name>=<value> ...          change properties of the running wallpaper
  lu seek <50|+5|-5>                  jump within a video (percent)
  lu volume <50|+5|-5>                volume
  lu pause | play | toggle            playback
  lu icons <on|off>                   show or hide desktop icons
  lu config <name>=<value> ...        change settings
  lu screenshot <file.png>            save a picture of the wallpaper
  lu screensaver                      start the screen saver
  lu ui | start | quit                open the window, start or end the background process

Options:
  -m, --monitor <number>              only this monitor
  --allow-programs                    allow wallpapers that start a program
",
    )
    .into()
}

/// Options that do not take a value.
const SWITCHES: [&str; 2] = ["json", "allow-programs"];

struct Arguments {
    positional: Vec<String>,
    options: BTreeMap<String, String>,
}

impl Arguments {
    fn split(arguments: &[String]) -> Result<Self> {
        let mut result = Self {
            positional: Vec::new(),
            options: BTreeMap::new(),
        };
        let mut rest = arguments.iter();
        while let Some(argument) = rest.next() {
            let name = match argument.as_str() {
                "-m" => "monitor",
                other => match other.strip_prefix("--") {
                    Some(name) if !name.is_empty() => name,
                    _ => {
                        result.positional.push(argument.clone());
                        continue;
                    }
                },
            };
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, value.to_owned()),
                None if SWITCHES.contains(&name) => (name, "true".to_owned()),
                None => (
                    name,
                    rest.next().with_context(|| missing(argument))?.clone(),
                ),
            };
            result.options.insert(name.to_lowercase(), value);
        }
        Ok(result)
    }

    fn take(&mut self, name: &str) -> Option<String> {
        self.options.remove(name)
    }

    fn switch(&mut self, name: &str) -> bool {
        self.take(name).is_some_and(|v| v != "false")
    }

    fn monitor(&mut self) -> Result<Option<usize>> {
        self.take("monitor")
            .map(|m| {
                m.parse()
                    .ok()
                    .filter(|m| *m > 0)
                    .with_context(|| invalid(&m))
            })
            .transpose()
    }

    /// The only positional argument.
    fn one(&mut self, what: &str) -> Result<String> {
        if self.positional.is_empty() {
            bail!(missing(what));
        }
        Ok(self.positional.remove(0))
    }

    /// `a=1 b=2`
    fn pairs(&mut self) -> Result<Values> {
        let pairs = std::mem::take(&mut self.positional);
        if pairs.is_empty() {
            bail!(missing("<name>=<value>"));
        }
        pairs
            .iter()
            .map(|p| {
                let (name, value) = p.split_once('=').with_context(|| invalid(p))?;
                Ok((name.to_owned(), guess(value)))
            })
            .collect()
    }

    fn finish(self, action: Action) -> Result<Action> {
        if let Some(name) = self.options.keys().next() {
            bail!("{}: --{name}", tr("Unbekannte Option", "Unknown option"));
        }
        if let Some(extra) = self.positional.first() {
            bail!(
                "{}: {extra}",
                tr("Überflüssiges Argument", "Unexpected argument")
            );
        }
        Ok(action)
    }
}

fn missing(what: &str) -> String {
    format!("{}: {what}", tr("Es fehlt", "Missing"))
}

fn invalid(what: &str) -> String {
    format!("{}: {what}", tr("Ungültig", "Invalid"))
}

/// Numbers and booleans as such, everything else as text.
fn guess(value: &str) -> Value {
    match serde_json::from_str::<Value>(value) {
        Ok(v @ (Value::Number(_) | Value::Bool(_) | Value::Null | Value::Array(_))) => v,
        _ => value.into(),
    }
}

fn amount(text: &str) -> Result<Amount> {
    Amount::parse(text.trim_end_matches('%')).with_context(|| invalid(text))
}

fn on_off(text: &str) -> Result<bool> {
    match text.to_lowercase().as_str() {
        "on" | "true" | "1" | "show" => Ok(true),
        "off" | "false" | "0" | "hide" => Ok(false),
        _ => bail!(invalid(text)),
    }
}

pub fn parse(arguments: &[String]) -> Result<Action> {
    let Some((command, rest)) = arguments.split_first() else {
        return Ok(Action::Help);
    };
    let mut args = Arguments::split(rest)?;
    let action = match command.to_lowercase().as_str() {
        "help" | "--help" | "-h" | "/?" => Action::Help,
        "version" | "--version" | "-v" => Action::Version,
        "start" => Action::Start,
        "quit" => Action::Quit,
        "list" => Action::List {
            json: args.switch("json"),
        },
        "status" => Action::Status {
            json: args.switch("json"),
        },
        "add" => Action::Add {
            source: args.one("<file>")?,
            allow_programs: args.switch("allow-programs"),
        },
        "set" => Action::Set {
            source: args.one("<file>")?,
            monitor: args.monitor()?,
            allow_programs: args.switch("allow-programs"),
        },
        "props" => {
            let id = if args.positional.is_empty() {
                None
            } else {
                Some(args.one("")?)
            };
            Action::Properties {
                id,
                monitor: args.monitor()?,
            }
        }
        "close" => Action::Send(Request::CloseWallpaper {
            monitor: args.monitor()?,
        }),
        "prop" => Action::Send(Request::SetActiveProperties {
            monitor: args.monitor()?,
            values: args.pairs()?,
        }),
        "seek" => Action::Send(Request::Seek {
            position: amount(&args.one("<percent>")?)?,
            monitor: args.monitor()?,
        }),
        "volume" => Action::Send(Request::SetVolume {
            volume: amount(&args.one("<percent>")?)?,
        }),
        "pause" => Action::Send(Request::SetPaused { paused: Some(true) }),
        "play" => Action::Send(Request::SetPaused {
            paused: Some(false),
        }),
        "toggle" => Action::Send(Request::SetPaused { paused: None }),
        "icons" => Action::Send(Request::SetDesktopIcons {
            visible: on_off(&args.one("on|off")?)?,
        }),
        "config" => Action::Send(Request::PatchSettings {
            patch: Value::Object(args.pairs()?),
        }),
        "screenshot" => {
            let file = match args.take("file") {
                Some(file) => file,
                None => args.one("<file>")?,
            };
            Action::Send(Request::Screenshot {
                monitor: args.monitor()?,
                path: std::path::absolute(file)?,
            })
        }
        "ui" => Action::Send(Request::ShowUi),
        // `screensaver --show true` is Lively's way to say it.
        "screensaver" => match args.take("show") {
            Some(show) if !on_off(&show)? => bail!(invalid("--show")),
            _ => Action::Send(Request::Screensaver),
        },
        "setwp" => Action::Set {
            source: args.take("file").with_context(|| missing("--file"))?,
            monitor: args.monitor()?,
            allow_programs: args.switch("allow-programs"),
        },
        "closewp" => {
            // Lively uses -1 for all monitors.
            args.options
                .retain(|name, value| name != "monitor" || value != "-1");
            Action::Send(Request::CloseWallpaper {
                monitor: args.monitor()?,
            })
        }
        "seekwp" => Action::Send(Request::Seek {
            position: amount(&args.take("value").with_context(|| missing("--value"))?)?,
            monitor: args.monitor()?,
        }),
        "setprop" => {
            args.positional = vec![
                args.take("property")
                    .with_context(|| missing("--property"))?,
            ];
            Action::Send(Request::SetActiveProperties {
                monitor: args.monitor()?,
                values: args.pairs()?,
            })
        }
        "app" => Action::Send(app(&mut args)?),
        _ => bail!(
            "{}: {command}\n\n{}",
            tr("Unbekannter Befehl", "Unknown command"),
            help()
        ),
    };
    args.finish(action)
}

/// `app --volume 50`, `app --play false` ...
fn app(args: &mut Arguments) -> Result<Request> {
    let Some((name, value)) = args.options.pop_first() else {
        bail!(missing("--option"))
    };
    Ok(match name.as_str() {
        "showapp" if on_off(&value)? => Request::ShowUi,
        "showicons" => Request::SetDesktopIcons {
            visible: on_off(&value)?,
        },
        "volume" => Request::SetVolume {
            volume: amount(&value)?,
        },
        "play" => Request::SetPaused {
            paused: Some(!on_off(&value)?),
        },
        "startup" => Request::PatchSettings {
            patch: json!({ "autostart": on_off(&value)? }),
        },
        "shutdown" if on_off(&value)? => Request::Quit,
        "layout" => Request::PatchSettings {
            patch: json!({ "arrangement": value }),
        },
        _ => bail!("{}: --{name}", tr("Unbekannte Option", "Unknown option")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Result<Action> {
        parse(&line.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    fn sends(line: &str, request: Request) {
        assert_eq!(p(line).unwrap(), Action::Send(request), "{line}");
    }

    #[test]
    fn everyday_commands() {
        assert_eq!(parse(&[]).unwrap(), Action::Help);
        assert_eq!(
            p("set a.mp4 -m 2 --allow-programs").unwrap(),
            Action::Set {
                source: "a.mp4".into(),
                monitor: Some(2),
                allow_programs: true
            }
        );
        sends("close", Request::CloseWallpaper { monitor: None });
        sends(
            "volume -10",
            Request::SetVolume {
                volume: Amount::By(-10.0),
            },
        );
        sends(
            "seek 50% --monitor=1",
            Request::Seek {
                monitor: Some(1),
                position: Amount::To(50.0),
            },
        );
        let values = json!({ "speed": 1.5, "color": "#fff", "on": true });
        let Value::Object(values) = values else {
            unreachable!()
        };
        sends(
            "prop speed=1.5 color=#fff on=true",
            Request::SetActiveProperties {
                monitor: None,
                values,
            },
        );
    }

    #[test]
    fn lively_commands() {
        assert_eq!(
            p("setwp --file a.mp4 --monitor 1").unwrap(),
            Action::Set {
                source: "a.mp4".into(),
                monitor: Some(1),
                allow_programs: false
            }
        );
        sends(
            "closewp --monitor -1",
            Request::CloseWallpaper { monitor: None },
        );
        sends(
            "app --play false",
            Request::SetPaused { paused: Some(true) },
        );
        sends(
            "seekwp --value +5",
            Request::Seek {
                monitor: None,
                position: Amount::By(5.0),
            },
        );
        sends("screensaver --show true", Request::Screensaver);
    }

    #[test]
    fn mistakes_are_reported() {
        for line in [
            "nope",
            "set",
            "set a b",
            "volume loud",
            "set a -m 0",
            "close --what 1",
            "prop x",
        ] {
            assert!(p(line).is_err(), "{line}");
        }
    }
}
