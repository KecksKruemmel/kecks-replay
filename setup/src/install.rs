use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
use windows::core::{GUID, HSTRING, Interface, PWSTR, w};

const NAME: &str = "Kecks Replay";
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Kecks Replay";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const BUSY: &str = "Kecks Replay läuft noch. Bitte beenden und noch einmal versuchen.";
const NO_WINDOW: u32 = 0x0800_0000;

pub struct Options {
    pub autostart: bool,
    pub desktop: bool,
    pub launch: bool,
}

pub fn wanted() -> Options {
    let update = program().exists();
    let run = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(NAME), RRF_RT_REG_SZ, None, None, None) };
    let desktop = known(&FOLDERID_Desktop).is_some_and(|p| p.join("Kecks Replay.lnk").exists());
    Options { autostart: !update || run.is_ok(), desktop, launch: true }
}

fn base(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

pub fn folder() -> PathBuf {
    base("LOCALAPPDATA").join("Programs").join(NAME)
}

pub fn program() -> PathBuf {
    folder().join("Kecks Replay.exe")
}

fn close_windows(exe: &Path) {
    unsafe {
        let mut at: Option<HWND> = None;
        while let Ok(hwnd) = FindWindowExW(None, at, None, w!("Kecks Replay")) {
            at = Some(hwnd);
            let mut id = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut id));
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { continue };
            let (mut name, mut len) = ([0u16; 1024], 1024);
            let known = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            if known && String::from_utf16_lossy(&name[..len as usize]).eq_ignore_ascii_case(&exe.to_string_lossy()) {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn free(exe: &Path, mut step: impl FnMut() -> bool) -> Result<(), String> {
    if step() {
        return Ok(());
    }
    let _ = Command::new(exe).arg("ende").creation_flags(NO_WINDOW).status();
    close_windows(exe);
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(250));
        if step() {
            return Ok(());
        }
    }
    Err(BUSY.into())
}

pub fn install(payload: &[u8], opts: &Options) -> Result<(), String> {
    let (dir, exe) = (folder(), program());
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let new = dir.join("Kecks Replay.neu");
    std::fs::write(&new, payload).map_err(|e| e.to_string())?;
    free(&exe, || std::fs::rename(&new, &exe).is_ok()).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })?;

    let remover = dir.join("uninstall.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me.canonicalize().ok() != remover.canonicalize().ok() || !remover.exists() {
        std::fs::copy(&me, &remover).map_err(|e| e.to_string())?;
    }

    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    for (id, wanted) in [(&FOLDERID_Programs, true), (&FOLDERID_Desktop, opts.desktop)] {
        let Some(link) = known(id).map(|p| p.join("Kecks Replay.lnk")) else { continue };
        if wanted {
            shortcut(&exe, &dir, &link)?;
        } else {
            let _ = std::fs::remove_file(link);
        }
    }

    let path = exe.display().to_string();
    if opts.autostart {
        text(RUN, NAME, &format!("\"{path}\" --still"));
    } else {
        forget(RUN, NAME);
    }
    text(UNINSTALL, "DisplayName", NAME);
    text(UNINSTALL, "DisplayVersion", env!("CARGO_PKG_VERSION"));
    text(UNINSTALL, "Publisher", "KecksKruemmel");
    text(UNINSTALL, "DisplayIcon", &path);
    text(UNINSTALL, "InstallLocation", &dir.display().to_string());
    text(UNINSTALL, "URLInfoAbout", "https://github.com/KecksKruemmel/kecks-replay");
    text(UNINSTALL, "UninstallString", &format!("\"{}\" --uninstall", remover.display()));
    text(UNINSTALL, "QuietUninstallString", &format!("\"{}\" --uninstall --silent", remover.display()));
    number(UNINSTALL, "EstimatedSize", payload.len() as u32 / 1024 * 2);
    number(UNINSTALL, "NoModify", 1);
    number(UNINSTALL, "NoRepair", 1);

    if opts.launch {
        Command::new(&exe).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn uninstall(settings: bool) -> Result<(), String> {
    let (dir, exe) = (folder(), program());
    if exe.exists() {
        let _ = Command::new(&exe).arg("--abbau").creation_flags(NO_WINDOW).status();
        free(&exe, || std::fs::remove_file(&exe).is_ok() || !exe.exists())?;
    }
    for id in [&FOLDERID_Programs, &FOLDERID_Desktop] {
        if let Some(p) = known(id) {
            let _ = std::fs::remove_file(p.join("Kecks Replay.lnk"));
        }
    }
    forget(RUN, NAME);
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL)) };
    if settings {
        let _ = std::fs::remove_dir_all(base("APPDATA").join("KecksReplay"));
    }
    let _ = Command::new("cmd.exe")
        .raw_arg(format!("/C ping 127.0.0.1 -n 4 > nul & del /Q \"{0}\\uninstall.exe\" & rmdir \"{0}\"", dir.display()))
        .current_dir(std::env::temp_dir())
        .creation_flags(NO_WINDOW)
        .spawn();
    Ok(())
}

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn shortcut(target: &Path, dir: &Path, link: &Path) -> Result<(), String> {
    let make = || -> windows::core::Result<()> {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(target))?;
            l.SetWorkingDirectory(&HSTRING::from(dir))?;
            l.SetDescription(w!("Kecks Replay"))?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
        }
    };
    make().map_err(|e| e.message().to_string())
}

fn text(key: &str, name: &str, value: &str) {
    let data: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(data.as_ptr() as *const _), data.len() as u32 * 2) };
}

fn number(key: &str, name: &str, value: u32) {
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_DWORD.0, Some(&value as *const u32 as *const _), 4) };
}

fn forget(key: &str, name: &str) {
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
}
