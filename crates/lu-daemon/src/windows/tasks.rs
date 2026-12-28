//! Runs small jobs on the main thread, which owns all windows and browsers.

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicIsize, Ordering},
    },
    time::Duration,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer},
};

type Job = Box<dyn FnOnce() + Send>;

/// Jobs that wait for a timer.
#[derive(Default)]
struct Timers {
    next: usize,
    jobs: HashMap<usize, Box<dyn FnOnce()>>,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Timers with this id or a higher one belong to [`after`].
const FIRST_TIMER: usize = 0x1000;

thread_local! {
    static TIMERS: RefCell<Timers> = RefCell::default();
}

pub fn init(window: HWND) {
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
}

/// Makes the main loop look for new work.
pub fn wake() {
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    let _ = unsafe { PostMessageW(Some(window), super::WM_WAKE, WPARAM(0), LPARAM(0)) };
}

/// Can be called from any thread.
pub fn on_main(job: impl FnOnce() + Send + 'static) {
    JOBS.lock().unwrap().push(Box::new(job));
    wake();
}

/// Only for the main thread.
pub fn after(delay: Duration, job: impl FnOnce() + 'static) {
    let id = TIMERS.with_borrow_mut(|timers| {
        timers.next += 1;
        let id = FIRST_TIMER + timers.next;
        timers.jobs.insert(id, Box::new(job));
        id
    });
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    unsafe { SetTimer(Some(window), id, delay.as_millis() as u32, None) };
}

pub fn run_jobs() {
    let jobs = std::mem::take(&mut *JOBS.lock().unwrap());
    for job in jobs {
        job();
    }
}

/// Returns false if the timer belongs to somebody else.
pub fn run_timer(id: usize) -> bool {
    if id < FIRST_TIMER {
        return false;
    }
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    let _ = unsafe { KillTimer(Some(window), id) };
    let job = TIMERS.with_borrow_mut(|timers| timers.jobs.remove(&id));
    if let Some(job) = job {
        job();
    }
    true
}
