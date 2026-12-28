use super::*;
use crate::null::{Journal, NullPlatform, monitor};
use lu_core::{WallpaperInfo, WallpaperType, ipc::Amount, playback::AppWindow};
use serde_json::json;

struct Bench {
    engine: Engine<NullPlatform>,
    inbox: mpsc::Receiver<Message>,
    journal: Journal,
    dir: tempfile::TempDir,
}

fn add(dir: &std::path::Path, id: &str, kind: WallpaperType) {
    let folder = dir.join("Library").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    let file_name = if kind.is_online() {
        "https://a.de"
    } else {
        "file.bin"
    };
    WallpaperInfo {
        title: id.into(),
        kind,
        file_name: file_name.into(),
        ..Default::default()
    }
    .save(&folder)
    .unwrap();
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        add(dir.path(), "video", WallpaperType::Video);
        add(dir.path(), "image", WallpaperType::Picture);
        add(dir.path(), "page", WallpaperType::Url);
        add(dir.path(), "game", WallpaperType::App);
        add(dir.path(), "broken", WallpaperType::Video);
        Self::reopen(dir)
    }

    fn reopen(dir: tempfile::TempDir) -> Self {
        let paths = Paths::at(dir.path());
        let platform = NullPlatform {
            monitors: vec![
                monitor(1, Rect::new(0, 0, 1920, 1080)),
                monitor(2, Rect::new(1920, 0, 2560, 1440)),
            ],
            ..Default::default()
        };
        let journal = platform.journal.clone();
        let (mailbox, inbox) = Mailbox::new(|| ());
        let settings = Settings::load(&paths);
        let mut bench = Self {
            engine: Engine::new(platform, paths, settings, mailbox),
            inbox,
            journal,
            dir,
        };
        bench.pump();
        bench
    }

    fn restart(self) -> Self {
        let Self { engine, dir, .. } = self;
        // Writes pending files.
        drop(engine);
        Self::reopen(dir)
    }

    fn pump(&mut self) {
        while let Ok(message) = self.inbox.try_recv() {
            self.engine.handle(message);
        }
    }

    fn send(&mut self, request: Request) -> Response {
        let (tx, rx) = mpsc::channel();
        self.engine.handle(Message::Request(
            request,
            Box::new(move |r| tx.send(r).unwrap()),
        ));
        loop {
            self.pump();
            match rx.recv_timeout(std::time::Duration::from_millis(5)) {
                Ok(response) => return response,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("no answer: {e}"),
            }
        }
    }

    fn ok(&mut self, request: Request) {
        assert_eq!(self.send(request), Response::Ok);
    }

    fn set(&mut self, id: &str, monitor: Option<usize>) {
        self.ok(Request::SetWallpaper {
            target: Target::Id(id.into()),
            monitor,
        });
    }

    fn patch(&mut self, patch: Value) {
        self.ok(Request::PatchSettings { patch });
    }

    fn state(&mut self) -> State {
        match self.send(Request::GetState) {
            Response::State { state } => *state,
            other => panic!("{other:?}"),
        }
    }

    fn log(&mut self) -> Vec<String> {
        self.pump();
        std::mem::take(&mut self.journal.lock().unwrap())
    }
}

fn fails(response: Response) {
    assert!(matches!(response, Response::Error { .. }), "{response:?}");
}

#[test]
fn separate_wallpapers_survive_a_restart() {
    let mut b = Bench::new();
    b.set("video", Some(1));
    b.set("image", Some(2));
    assert_eq!(
        b.log(),
        [
            "open video x1",
            "video volume 75",
            "open image x1",
            "image volume 75"
        ]
    );
    let active: Vec<_> = b.state().active.into_iter().map(|a| a.id).collect();
    assert_eq!(active, ["video", "image"]);

    let mut b = b.restart();
    assert_eq!(b.state().active.len(), 2);
    assert_eq!(b.log().iter().filter(|l| l.starts_with("open")).count(), 2);
}

#[test]
fn old_wallpaper_stays_until_the_new_one_is_ready() {
    let mut b = Bench::new();
    b.set("video", Some(1));
    b.log();
    b.set("image", Some(1));
    let log = b.log();
    let position = |what: &str| log.iter().position(|l| l == what).unwrap();
    assert!(
        position("open image x1") < position("video closed"),
        "{log:?}"
    );
}

#[test]
fn unchanged_wallpapers_keep_running() {
    let mut b = Bench::new();
    b.set("video", Some(1));
    b.log();
    b.set("video", Some(1));
    b.set("image", Some(2));
    assert!(!b.log().iter().any(|l| l.contains("video")));
}

#[test]
fn duplicate_decodes_once_and_span_is_one_surface() {
    let mut b = Bench::new();
    b.set("video", None);
    b.log();
    b.patch(json!({"arrangement": "duplicate"}));
    assert!(b.log().contains(&"open video x2".into()));
    b.patch(json!({"arrangement": "span"}));
    assert!(b.log().contains(&"open video x1".into()));
    assert_eq!(b.state().active[0].monitors.len(), 2);
    // Web pages cannot share a surface.
    b.patch(json!({"arrangement": "duplicate"}));
    b.set("page", None);
    assert_eq!(b.log().iter().filter(|l| *l == "open page x1").count(), 2);
    b.patch(json!({"arrangement": "per"}));
    assert_eq!(b.state().active.len(), 2);
}

#[test]
fn closing() {
    let mut b = Bench::new();
    b.set("video", None);
    b.log();
    b.ok(Request::CloseWallpaper { monitor: Some(1) });
    assert_eq!(b.log(), ["video closed"]);
    b.ok(Request::CloseWallpaper { monitor: None });
    assert_eq!(b.log(), ["video closed", "refresh"]);
    fails(b.send(Request::Seek {
        monitor: None,
        position: Amount::To(0.0),
    }));
    fails(b.send(Request::CloseWallpaper { monitor: Some(7) }));
}

#[test]
fn covered_monitor_sleeps() {
    let mut b = Bench::new();
    b.set("video", None);
    b.log();
    let window = AppWindow {
        rect: Rect::new(0, 0, 1920, 1080),
        exe: String::new(),
        foreground: true,
    };
    let system = SystemState {
        windows: vec![window],
        ..Default::default()
    };
    b.engine.handle(Message::System(system.clone()));
    assert_eq!(
        b.log(),
        ["video [Hidden]", "video volume 0", "video volume 0"]
    );
    // The same state again does nothing at all.
    b.engine.handle(Message::System(system));
    assert!(b.log().is_empty());
    b.engine.handle(Message::System(SystemState::default()));
    assert_eq!(
        b.log(),
        ["video [Playing]", "video volume 75", "video volume 75"]
    );
    b.ok(Request::SetPaused { paused: None });
    assert_eq!(b.state().active[0].playback, Playback::Paused);
}

#[test]
fn span_runs_until_everything_is_covered() {
    let mut b = Bench::new();
    b.patch(json!({"arrangement": "span"}));
    b.set("video", None);
    b.log();
    let window = |rect| AppWindow {
        rect,
        exe: String::new(),
        foreground: false,
    };
    let first = window(Rect::new(0, 0, 1920, 1080));
    let second = window(Rect::new(1920, 0, 2560, 1440));
    let system = SystemState {
        windows: vec![first.clone()],
        ..Default::default()
    };
    b.engine.handle(Message::System(system));
    assert!(b.log().is_empty());
    let system = SystemState {
        windows: vec![first, second],
        ..Default::default()
    };
    b.engine.handle(Message::System(system));
    assert!(b.log().contains(&"video [Hidden]".into()));
}

#[test]
fn monitor_changes_and_explorer_crash() {
    let mut b = Bench::new();
    b.set("video", None);
    b.log();
    let second = b.engine.platform.monitors.pop().unwrap();
    b.engine.handle(Message::MonitorsChanged);
    assert_eq!(b.log(), ["video closed"]);
    // Plugged in again with another resolution on the first one.
    b.engine.platform.monitors[0].bounds.w = 1280;
    b.engine.platform.monitors.push(second);
    b.engine.handle(Message::MonitorsChanged);
    assert_eq!(
        b.log(),
        ["video move 1280", "open video x1", "video volume 75"]
    );
    b.engine.handle(Message::DesktopLost);
    assert_eq!(b.log().iter().filter(|l| *l == "open video x1").count(), 2);
    // No monitors at all is a glitch while switching.
    b.engine.platform.monitors.clear();
    b.engine.handle(Message::MonitorsChanged);
    assert_eq!(b.state().active.len(), 2);
}

#[test]
fn properties_per_monitor() {
    let mut b = Bench::new();
    b.set("video", None);
    b.log();
    let values = |v: Value| v.as_object().unwrap().clone();
    let set = |monitor, v| Request::SetProperties {
        id: "video".into(),
        monitor,
        values: values(v),
    };
    b.ok(set(Some(2), json!({"brightness": 20})));
    assert_eq!(b.log(), ["video brightness=20"]);
    fails(b.send(set(Some(2), json!({"nope": 1}))));
    fails(b.send(set(Some(2), json!({"brightness": "x"}))));

    let mut b = b.restart();
    let mut value = |monitor| match b.send(Request::GetProperties {
        id: "video".into(),
        monitor: Some(monitor),
    }) {
        Response::Properties { properties } => properties
            .iter()
            .find(|p| p.name == "brightness")
            .unwrap()
            .control
            .value(),
        other => panic!("{other:?}"),
    };
    assert_eq!((value(1), value(2)), (Some(json!(0)), Some(json!(20))));

    b.log();
    b.ok(Request::SetActiveProperties {
        monitor: None,
        values: values(json!({"speed": 2})),
    });
    assert_eq!(b.log(), ["video speed=2", "video speed=2"]);
    b.ok(Request::ResetProperties {
        id: "video".into(),
        monitor: Some(2),
    });
    assert!(b.log().contains(&"video brightness=0".into()));
}

#[test]
fn settings() {
    let mut b = Bench::new();
    b.set("video", Some(1));
    b.log();
    b.patch(json!({"autostart": true, "scaler": "contain", "volume": 20}));
    assert_eq!(
        b.log(),
        ["autostart true", "video volume 20", "video scaler=2"]
    );
    fails(b.send(Request::PatchSettings {
        patch: json!({"nope": 1}),
    }));
    fails(b.send(Request::PatchSettings {
        patch: json!({"volume": "loud"}),
    }));
    b.ok(Request::SetVolume {
        volume: Amount::By(-50.0),
    });
    assert_eq!(b.state().settings.volume, 0);
    let mut b = b.restart();
    let s = b.state().settings;
    assert!(s.autostart && s.volume == 0);
}

#[test]
fn failures_are_shown_and_can_be_retried() {
    let mut b = Bench::new();
    b.set("broken", Some(1));
    assert_eq!(
        b.state().active[0].error.as_deref(),
        Some("broken wallpaper")
    );
    b.set("video", Some(1));
    let key = b.engine.running[0].key;
    b.engine
        .handle(Message::Player(key, PlayerEvent::Failed("codec".into())));
    assert_eq!(b.state().active[0].error.as_deref(), Some("codec"));
    b.log();
    b.set("video", Some(1));
    assert!(b.log().contains(&"open video x1".into()));
    assert_eq!(b.state().active[0].error, None);
}

#[test]
fn library_requests() {
    let mut b = Bench::new();
    let picture = b.dir.path().join("neu.png");
    image::RgbImage::new(32, 32).save(&picture).unwrap();
    let import = |path: &std::path::Path| Request::Import {
        path: path.into(),
        allow_programs: false,
    };
    let Response::Added { id } = b.send(import(&picture)) else {
        panic!()
    };
    // The same file is not added twice.
    assert_eq!(b.send(import(&picture)), Response::Added { id: id.clone() });
    b.set(&id, Some(1));
    b.log();
    b.ok(Request::Delete { id: id.clone() });
    assert_eq!(b.log(), ["neu closed", "refresh"]);
    assert!(b.state().wallpaper(&id).is_none());

    let program = b.dir.path().join("x.exe");
    std::fs::write(&program, "").unwrap();
    assert!(matches!(
        b.send(import(&program)),
        Response::ConfirmProgram { .. }
    ));
    fails(b.send(Request::AddUrl {
        url: "file:///x".into(),
    }));
    fails(b.send(Request::Delete { id: "nope".into() }));
}

#[test]
fn random_never_starts_a_program() {
    let mut b = Bench::new();
    for _ in 0..40 {
        b.ok(Request::SetWallpaper {
            target: Target::Random,
            monitor: Some(1),
        });
        assert_ne!(b.state().active[0].id, "game");
    }
}

#[test]
fn subscribers_hear_about_changes_only() {
    let mut b = Bench::new();
    let (tx, rx) = mpsc::channel();
    b.engine.handle(Message::Subscribe(tx));
    assert!(rx.try_recv().is_ok());
    b.state();
    assert!(rx.try_recv().is_err());
    b.set("video", None);
    assert!(matches!(rx.try_recv(), Ok(Response::State { state }) if state.active.len() == 2));
}
