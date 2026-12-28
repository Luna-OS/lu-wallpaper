//! Decides per monitor whether a wallpaper plays, pauses or is put to sleep.

use crate::{
    Rect,
    geometry::{is_covered, uncovered_area},
    model::Monitor,
    settings::{PauseScope, Settings},
};
use serde::{Deserialize, Serialize};

/// Ordered by how much is going on.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Playback {
    /// Not a single pixel is visible: release everything that can be released.
    Hidden,
    /// Frozen, but the last frame has to stay. Also used behind maximised windows, because the
    /// wallpaper still shines through the taskbar.
    Paused,
    Playing,
}

/// A visible top-level window of another program.
#[derive(Clone, Debug, PartialEq)]
pub struct AppWindow {
    pub rect: Rect,
    /// Lower case file name of the program, only filled in if app rules exist.
    pub exe: String,
    pub foreground: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemState {
    pub locked: bool,
    pub display_off: bool,
    /// Exclusive fullscreen Direct3D application.
    pub exclusive_fullscreen: bool,
    pub remote_session: bool,
    pub on_battery: bool,
    pub battery_saver: bool,
    pub windows: Vec<AppWindow>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    pub playback: Playback,
    pub audible: bool,
}

/// A sliver of up to 5 % may stay visible, otherwise the gap next to a snapped window would keep
/// the wallpaper running.
const TOLERANCE: f64 = 0.05;

pub fn decide(
    settings: &Settings,
    user_paused: bool,
    system: &SystemState,
    monitors: &[Monitor],
) -> Vec<Decision> {
    let invisible = system.locked || system.display_off || system.exclusive_fullscreen;
    let paused = user_paused
        || (settings.pause_on_remote && system.remote_session)
        || (settings.pause_on_battery && system.on_battery)
        || (settings.pause_on_battery_saver && system.battery_saver)
        || system
            .windows
            .iter()
            .any(|w| settings.pause_apps.contains(&w.exe));
    let app_in_front = system.windows.iter().any(|w| w.foreground);

    let mut decisions: Vec<Decision> = monitors
        .iter()
        .map(|m| {
            let rects: Vec<Rect> = system
                .windows
                .iter()
                .filter_map(|w| w.rect.intersect(&m.bounds))
                .collect();
            let covered = settings.pause_covered && is_covered(m.work_area, &rects, TOLERANCE);
            let fullscreen = covered && uncovered_area(m.bounds, &rects) == 0;
            let focused = settings.pause_focused
                && system
                    .windows
                    .iter()
                    .any(|w| w.foreground && is_mostly_on(&w.rect, m, monitors));
            let playback = if invisible || fullscreen {
                Playback::Hidden
            } else if covered || paused || focused {
                Playback::Paused
            } else {
                Playback::Playing
            };
            Decision {
                playback,
                audible: false,
            }
        })
        .collect();

    if settings.pause_scope == PauseScope::All
        && decisions.iter().any(|d| d.playback != Playback::Playing)
    {
        for d in &mut decisions {
            d.playback = d.playback.min(Playback::Paused);
        }
    }

    for (d, m) in decisions.iter_mut().zip(monitors) {
        // An unplugged audio monitor must not silence everything.
        let chosen = settings
            .audio_monitor
            .as_ref()
            .filter(|id| monitors.iter().any(|m| m.id == **id))
            .is_none_or(|id| *id == m.id);
        d.audible = chosen
            && settings.volume > 0
            && d.playback == Playback::Playing
            && !(settings.audio_only_on_desktop && app_in_front);
    }
    decisions
}

fn is_mostly_on(rect: &Rect, monitor: &Monitor, monitors: &[Monitor]) -> bool {
    let share = |m: &Monitor| rect.intersect(&m.bounds).map_or(0, |r| r.area());
    let own = share(monitor);
    own > 0 && monitors.iter().all(|m| share(m) <= own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Playback::*;

    fn monitors() -> Vec<Monitor> {
        [0, 1920]
            .map(|x| Monitor {
                id: format!("m{x}"),
                name: String::new(),
                index: 0,
                bounds: Rect::new(x, 0, 1920, 1080),
                work_area: Rect::new(x, 0, 1920, 1040),
                primary: x == 0,
                scale: 1.0,
            })
            .to_vec()
    }

    fn window(rect: Rect, foreground: bool) -> AppWindow {
        AppWindow {
            rect,
            exe: "editor.exe".into(),
            foreground,
        }
    }

    fn maximised() -> AppWindow {
        window(Rect::new(-8, -8, 1936, 1056), true)
    }

    fn fullscreen() -> AppWindow {
        window(Rect::new(0, 0, 1920, 1080), true)
    }

    fn playback(settings: &Settings, paused: bool, system: &SystemState) -> Vec<Playback> {
        decide(settings, paused, system, &monitors())
            .iter()
            .map(|d| d.playback)
            .collect()
    }

    #[test]
    fn free_desktop_plays_with_sound() {
        let d = decide(
            &Settings::default(),
            false,
            &SystemState::default(),
            &monitors(),
        );
        assert!(d.iter().all(|d| d.playback == Playing && d.audible));
    }

    #[test]
    fn maximised_window_freezes_and_fullscreen_hides() {
        let system = SystemState {
            windows: vec![maximised()],
            ..Default::default()
        };
        assert_eq!(
            playback(&Settings::default(), false, &system),
            [Paused, Playing]
        );
        let system = SystemState {
            windows: vec![fullscreen()],
            ..Default::default()
        };
        assert_eq!(
            playback(&Settings::default(), false, &system),
            [Hidden, Playing]
        );
        let all = Settings {
            pause_scope: PauseScope::All,
            ..Default::default()
        };
        assert_eq!(playback(&all, false, &system), [Hidden, Paused]);
        let never = Settings {
            pause_covered: false,
            ..Default::default()
        };
        assert_eq!(playback(&never, false, &system), [Playing, Playing]);
    }

    #[test]
    fn small_window_only_mutes() {
        let small = window(Rect::new(100, 100, 600, 400), true);
        let system = SystemState {
            windows: vec![small],
            ..Default::default()
        };
        let d = decide(&Settings::default(), false, &system, &monitors());
        assert!(d.iter().all(|d| d.playback == Playing && !d.audible));
        let focus = Settings {
            pause_focused: true,
            ..Default::default()
        };
        assert_eq!(playback(&focus, false, &system), [Paused, Playing]);
    }

    #[test]
    fn system_states() {
        let s = Settings::default();
        let locked = SystemState {
            locked: true,
            ..Default::default()
        };
        assert_eq!(playback(&s, false, &locked), [Hidden, Hidden]);
        let battery = SystemState {
            on_battery: true,
            ..Default::default()
        };
        assert_eq!(playback(&s, false, &battery), [Playing, Playing]);
        let s = Settings {
            pause_on_battery: true,
            ..s
        };
        assert_eq!(playback(&s, false, &battery), [Paused, Paused]);
        // Pausing by hand still lets covered monitors sleep.
        let covered = SystemState {
            windows: vec![fullscreen()],
            ..Default::default()
        };
        assert_eq!(playback(&s, true, &covered), [Hidden, Paused]);
    }

    #[test]
    fn app_rule_pauses_everything() {
        let s = Settings {
            pause_apps: vec!["editor.exe".into()],
            ..Default::default()
        };
        let small = window(Rect::new(0, 0, 200, 200), false);
        let system = SystemState {
            windows: vec![small],
            ..Default::default()
        };
        assert_eq!(playback(&s, false, &system), [Paused, Paused]);
    }

    #[test]
    fn audio_monitor() {
        let audible = |id: &str| {
            let s = Settings {
                audio_monitor: Some(id.into()),
                ..Default::default()
            };
            decide(&s, false, &SystemState::default(), &monitors())
                .iter()
                .map(|d| d.audible)
                .collect::<Vec<_>>()
        };
        assert_eq!(audible("m1920"), [false, true]);
        assert_eq!(audible("unplugged"), [true, true]);
    }
}
