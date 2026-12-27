#![windows_subsystem = "windows"]

mod audio;
mod cut;
mod engine;
mod games;
mod kit;
mod menu;
mod moments;
mod overlay;
mod player;
mod reel;
mod ring;
mod save;
mod server;
mod settings;
mod share;
mod shelf;
mod sound;
mod tray;
mod video;
mod window;

use engine::Shared;
use settings::Settings;
use std::io::Write;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::Ordering::Relaxed;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::CreateMutexW;
use windows_core::HSTRING;

pub fn now() -> i64 {
    static HZ: OnceLock<i64> = OnceLock::new();
    let hz = *HZ.get_or_init(|| {
        let mut f = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f
    });
    let mut c = 0;
    let _ = unsafe { QueryPerformanceCounter(&mut c) };
    (c as i128 * ring::SECOND as i128 / hz as i128) as i64
}

pub fn log(text: &str) {
    let dir = settings::data_dir();
    let file = dir.join("kecks-replay.log");
    let _ = std::fs::create_dir_all(&dir);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 500_000) {
        let _ = std::fs::rename(&file, dir.join("kecks-replay.alt.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let _ = writeln!(f, "{:02}.{:02}. {:02}:{:02}:{:02}  {text}", t.wDay, t.wMonth, t.wHour, t.wMinute, t.wSecond);
    }
}

pub fn command(shared: &Arc<Shared>, name: &str) {
    match name {
        "clip" => shared.clip(),
        "menue" => menu::flip(shared),
        "mitschnitt" => shared.flip_reel(),
        "foto" => shared.take_photo(),
        "hoch" => menu::press(shared, menu::Press::Up),
        "runter" => menu::press(shared, menu::Press::Down),
        "links" => menu::press(shared, menu::Press::Left),
        "rechts" => menu::press(shared, menu::Press::Right),
        "enter" => menu::press(shared, menu::Press::Enter),
        "umschalten" => {
            let mut s = shared.settings.write().unwrap();
            s.active = !s.active;
            let _ = s.save();
            shared.restart.store(true, Relaxed);
        }
        "neu" => {
            shared.reload();
            server::install_cs2(shared.settings.read().unwrap().auto_kills);
            tray::reload();
        }
        "ordner" => {
            let folder = shared.settings.read().unwrap().folder.clone();
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::process::Command::new("explorer.exe").arg(folder).spawn();
        }
        "fenster" => open_window(),
        "overlay" => {
            let name = shared.game.lock().unwrap().as_ref().map_or("Kecks Replay".into(), |g| g.name.clone());
            overlay::show(shared, overlay::Note::Ready(name));
        }
        "ende" => {
            shared.quit.store(true, Relaxed);
            tray::end();
        }
        _ => {}
    }
}

fn open_window() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--fenster").spawn();
    }
}

fn show_window() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if let Ok(hwnd) = FindWindowW(None, windows_core::w!("Kecks Replay")) {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn first(name: &str) -> bool {
    let name = HSTRING::from(format!("Local\\KecksReplay{name}{}", server::port()));
    unsafe {
        let made = CreateMutexW(None, false, &name);
        let fresh = GetLastError() != ERROR_ALREADY_EXISTS;
        std::mem::forget(made);
        fresh
    }
}

fn main() {
    kit::sprache::start(include_str!("../assets/sprachen.txt"));
    let arg = std::env::args().nth(1).unwrap_or_default();
    match arg.as_str() {
        "" | "--still" => {}
        "--abbau" => return server::install_cs2(false),
        "--fenster" => {
            std::panic::set_hook(Box::new(|i| log(&format!("Fenster abgestürzt: {i}"))));
            if std::env::var_os("KECKSREPLAY_SHOT").is_none() && !first("Fenster") {
                return show_window();
            }
            if let Err(e) = window::run() {
                log(&format!("Fenster: {e}"));
            }
            return;
        }
        command => {
            let _ = server::ask("POST", command);
            return;
        }
    }
    if !first("Motor") {
        if arg.is_empty() {
            open_window();
        }
        return;
    }
    std::panic::set_hook(Box::new(|i| log(&format!("Absturz: {i}"))));
    kit::calm(!window::wants_motion());
    let shared = Arc::new(Shared::default());
    *shared.settings.write().unwrap() = Settings::load();
    server::install_cs2(shared.settings.read().unwrap().auto_kills);
    let folder = shared.settings.read().unwrap().folder.clone();
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        shelf::rescue(&folder, |file| player::thumbnail(file, shelf::THUMB).is_ok());
        shelf::sweep(&folder, std::time::Duration::from_secs(600));
    });
    let s = shared.clone();
    std::thread::spawn(move || server::run(s));
    let s = shared.clone();
    let watcher = std::thread::spawn(move || engine::watch(s));
    if arg.is_empty() {
        open_window();
    }
    if let Err(e) = tray::run(shared.clone()) {
        log(&format!("Fenster: {e}"));
    }
    shared.quit.store(true, Relaxed);
    let _ = watcher.join();
}
