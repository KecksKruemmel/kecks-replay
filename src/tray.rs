use crate::engine::Shared;
use crate::kit::sprache::{tf, tr};
use crate::log;
use crate::menu::{self, Press};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{HSTRING, PCWSTR, w};

const TRAY: u32 = WM_APP + 1;
const RELOAD: u32 = WM_APP + 2;
const END: u32 = WM_APP + 3;
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static BOUND: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static TASKBAR: OnceLock<u32> = OnceLock::new();

fn window() -> HWND {
    HWND(WINDOW.load(Relaxed) as *mut _)
}

pub fn reload() {
    let _ = unsafe { PostMessageW(Some(window()), RELOAD, WPARAM(0), LPARAM(0)) };
}

pub fn end() {
    let _ = unsafe { PostMessageW(Some(window()), END, WPARAM(0), LPARAM(0)) };
}

fn icon(hwnd: HWND, add: bool) {
    unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: TRAY, ..Default::default() };
        data.hIcon = LoadIconW(Some(module.into()), PCWSTR(1 as *const u16)).or_else(|_| LoadIconW(None, IDI_APPLICATION)).unwrap_or_default();
        for (to, from) in data.szTip.iter_mut().zip("Kecks Replay".encode_utf16()) {
            *to = from;
        }
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
    }
}

const WALK: [(VIRTUAL_KEY, Press); 6] = [(VK_UP, Press::Up), (VK_DOWN, Press::Down), (VK_LEFT, Press::Left), (VK_RIGHT, Press::Right), (VK_RETURN, Press::Enter), (VK_ESCAPE, Press::Close)];
const HELD: [u32; 4] = [0, 0x4000, 0x2000, 0x6000];

fn bindings(keys: [u32; 4], playing: bool) -> Vec<(usize, u32)> {
    let mut list: Vec<(usize, u32)> = Vec::new();
    let own: Vec<(usize, u32)> = keys.into_iter().enumerate().filter(|(i, k)| k & 0xff != 0 && (*i == 0 || playing)).collect();
    for (i, key) in &own {
        if !list.iter().any(|b| b.1 == *key) {
            list.push((*i, *key));
        }
    }
    for (i, key) in own.iter().filter(|b| (0x70..=0x87).contains(&b.1)) {
        for held in HELD {
            if !list.iter().any(|b| b.1 == key | held) {
                list.push((*i, key | held));
            }
        }
    }
    list
}

fn hotkeys(hwnd: HWND) {
    if std::env::var_os("KECKSREPLAY_DATA").is_some() {
        return;
    }
    static COUNT: AtomicIsize = AtomicIsize::new(0);
    let shared = SHARED.get().unwrap();
    let keys = shared.settings.read().unwrap().keys();
    unsafe {
        for id in 0..COUNT.swap(0, Relaxed) as i32 {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
        let mut taken = String::new();
        let mut ids = BOUND.lock().unwrap();
        ids.clear();
        for (what, key) in bindings(keys, shared.recording.load(Relaxed)) {
            let mods = [(0x1000, MOD_ALT), (0x2000, MOD_CONTROL), (0x4000, MOD_SHIFT)].iter().filter(|m| key & m.0 != 0).fold(MOD_NOREPEAT, |a, m| a | m.1);
            if let Err(e) = RegisterHotKey(Some(hwnd), ids.len() as i32, mods, key & 0xff)
                && key == keys[what]
            {
                log(&format!("Taste {key:#x}: {e}"));
                if taken.is_empty() {
                    taken = tf!("{} gehört schon einem anderen Programm", crate::window::key_name(key));
                }
            }
            ids.push(what);
        }
        if menu::OPEN.load(Relaxed) {
            for (i, (key, _)) in WALK.iter().enumerate() {
                for held in [HOT_KEY_MODIFIERS(0), MOD_SHIFT, MOD_CONTROL] {
                    let held = if *key == VK_RETURN { held | MOD_NOREPEAT } else { held };
                    let _ = RegisterHotKey(Some(hwnd), ids.len() as i32, held, key.0 as u32);
                    ids.push(keys.len() + i);
                }
            }
        }
        COUNT.store(ids.len() as isize, Relaxed);
        *shared.key_taken.lock().unwrap() = taken;
    }
}

fn pressed(id: usize) {
    let shared = SHARED.get().unwrap();
    let what = BOUND.lock().unwrap().get(id).copied();
    match what {
        Some(0) => shared.clip(),
        Some(1) => menu::flip(shared),
        Some(2) => shared.flip_reel(),
        Some(3) => shared.take_photo(),
        Some(n) => menu::press(shared, WALK[n - 4].1),
        None => {}
    }
}

fn menu(hwnd: HWND) {
    let shared = SHARED.get().unwrap();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let active = shared.settings.read().unwrap().active;
        let add = |id: usize, text: &str, flags: MENU_ITEM_FLAGS| {
            let _ = AppendMenuW(menu, MF_STRING | flags, id, &HSTRING::from(text));
        };
        add(1, tr("Kecks Replay öffnen"), MF_STRING);
        add(2, tr("Clip speichern"), MF_STRING);
        add(3, tr("Aufnahme an"), if active { MF_CHECKED } else { MF_UNCHECKED });
        add(4, tr("Clips im Ordner zeigen"), MF_STRING);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(5, tr("Beenden"), MF_STRING);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(hwnd);
        let pick = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        let command = ["", "fenster", "clip", "umschalten", "ordner", "ende"][(pick.0 as usize).min(5)];
        if !command.is_empty() {
            crate::command(shared, command);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => pressed(wp.0),
        TRAY if lp.0 as u32 == WM_LBUTTONUP => crate::command(SHARED.get().unwrap(), "fenster"),
        TRAY if lp.0 as u32 == WM_RBUTTONUP => menu(hwnd),
        RELOAD => hotkeys(hwnd),
        END => {
            icon(hwnd, false);
            unsafe { PostQuitMessage(0) };
        }
        m if Some(&m) == TASKBAR.get() => icon(hwnd, true),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

pub fn run(shared: Arc<Shared>) -> windows_core::Result<()> {
    let _ = SHARED.set(shared);
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("KecksReplayMotor"), hInstance: GetModuleHandleW(None)?.into(), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("KecksReplayMotor"), w!("Kecks Replay Motor"), WS_POPUP, 0, 0, 0, 0, None, None, Some(class.hInstance), None)?;
        WINDOW.store(hwnd.0 as isize, Relaxed);
        let _ = TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        if std::env::var_os("KECKSREPLAY_DATA").is_none() {
            icon(hwnd, true);
            hotkeys(hwnd);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::bindings;

    #[test]
    fn keys_work_while_running() {
        let keys = [0x77, 0x76, 0x78, 0x4077];
        assert_eq!(bindings(keys, false), [(0, 0x77), (0, 0x4077), (0, 0x2077), (0, 0x6077)]);
        let all = bindings(keys, true);
        assert!(all.contains(&(3, 0x4077)) && !all.contains(&(0, 0x4077)), "eigene Belegung geht vor");
        assert!(all.contains(&(1, 0x2076)) && all.contains(&(2, 0x6078)));
        assert_eq!(bindings([0, 0x304b, 0, 0], true), [(1, 0x304b)]);
    }
}
