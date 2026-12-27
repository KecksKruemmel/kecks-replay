use crate::settings::Settings;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::PWSTR;

#[derive(Clone, PartialEq, Debug)]
pub struct Game {
    pub hwnd: isize,
    pub pid: u32,
    pub exe: String,
    pub name: String,
}

const FOLDERS: [&str; 10] = [
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\xboxgames\\",
    "\\ea games\\",
    "\\riot games\\",
    "\\gog games\\",
    "\\rockstar games\\",
    "\\ubisoft game launcher\\games\\",
    "\\origin games\\",
    "\\heroic\\",
];
const NOT_GAMES: [&str; 11] =
    ["\\launcher\\", "launcher.exe", "wallpaper_engine", "\\blender\\", "\\steamvr\\", "\\soundpad\\", "\\aseprite\\", "\\obs-studio\\", "\\godot", "riotclient", "\\vrchat creator"];
const HELPERS: [&str; 6] = ["crashhandler", "crashreport", "crashpad", "crashsender", "crashdump", "unins"];
const KNOWN: [(&str, &str); 9] = [
    ("robloxplayerbeta.exe", "Roblox"),
    ("cs2.exe", "Counter-Strike 2"),
    ("minecraft.windows.exe", "Minecraft Bedrock"),
    ("fivem_gtaprocess.exe", "FiveM"),
    ("gta5.exe", "Grand Theft Auto V"),
    ("cod.exe", "Call of Duty"),
    ("beamng.drive.x64.exe", "BeamNG.drive"),
    ("aces.exe", "War Thunder"),
    ("testbild.exe", "Testbild"),
];

pub fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub fn recognise(path: &str, class: &str, s: &Settings) -> Option<String> {
    let low = path.to_lowercase();
    let exe = file_name(path);
    if exe.is_empty() || s.ignored.iter().any(|i| i.eq_ignore_ascii_case(&exe)) {
        return None;
    }
    let stem = || Path::new(path).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if exe == "javaw.exe" || exe == "java.exe" {
        return (class.starts_with("GLFW") || class == "LWJGL").then(|| "Minecraft".into());
    }
    if let Some(k) = KNOWN.iter().find(|k| k.0 == exe) {
        return Some(k.1.into());
    }
    if exe.starts_with("fivem_") && exe.contains("gtaprocess") {
        return Some("FiveM".into());
    }
    if s.extra_games.iter().any(|i| i.eq_ignore_ascii_case(&exe)) {
        return Some(stem());
    }
    let bare = exe.replace(['_', '-'], "");
    if NOT_GAMES.iter().any(|n| low.contains(n)) || HELPERS.iter().any(|n| bare.contains(n)) {
        return None;
    }
    let folder = FOLDERS.iter().find_map(|f| low.find(f).map(|i| i + f.len()))?;
    path.get(folder..)?.split('\\').next().filter(|n| !n.to_lowercase().ends_with(".exe")).map(str::to_string)
}

pub fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let done = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len);
        let _ = CloseHandle(p);
        done.ok()?;
        Some(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

pub fn foreground() -> Option<(isize, u32, String, String)> {
    unsafe {
        let hwnd = if std::env::var_os("KECKSREPLAY_PROBE").is_some() {
            FindWindowW(windows_core::w!("KecksTestbild"), None).unwrap_or_default()
        } else {
            GetAncestor(GetForegroundWindow(), GA_ROOT)
        };
        if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0u16; 128];
        let n = GetClassNameW(hwnd, &mut class) as usize;
        Some((hwnd.0 as isize, pid, process_path(pid)?, String::from_utf16_lossy(&class[..n])))
    }
}

pub fn alive(hwnd: isize) -> bool {
    unsafe { IsWindow(Some(HWND(hwnd as *mut _))).as_bool() }
}

pub fn window_size(hwnd: isize) -> Option<(i32, i32)> {
    let mut inner = RECT::default();
    let _ = unsafe { GetClientRect(HWND(hwnd as *mut _), &mut inner) };
    (inner.right >= 960 && inner.bottom >= 540).then_some((inner.right, inner.bottom))
}

pub fn picture_size(hwnd: isize) -> (i32, i32) {
    use windows::Win32::Graphics::Gdi::*;
    if let Some(size) = window_size(hwnd) {
        return size;
    }
    unsafe {
        let hwnd = HWND(hwnd as *mut _);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        (info.rcMonitor.right - info.rcMonitor.left, info.rcMonitor.bottom - info.rcMonitor.top)
    }
}

pub fn voice_process(choice: &str) -> Option<u32> {
    const APPS: [&str; 6] = ["discord.exe", "discordptb.exe", "discordcanary.exe", "vesktop.exe", "teamspeak.exe", "ts3client_win64.exe"];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found: Vec<(u32, u32)> = Vec::new();
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            if if choice.is_empty() { APPS.contains(&name.as_str()) } else { name == choice } {
                found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            }
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found.iter().find(|f| !found.iter().any(|g| g.0 == f.1)).map(|f| f.0)
    }
}

pub fn steam_libraries() -> Vec<PathBuf> {
    use windows::Win32::System::Registry::*;
    use windows_core::w;
    let mut buffer = [0u16; 512];
    let mut size = size_of_val(&buffer) as u32;
    let done = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam"), w!("SteamPath"), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr() as _), Some(&mut size)) };
    if done.is_err() {
        return Vec::new();
    }
    let root = PathBuf::from(String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]).replace('/', "\\"));
    let text = std::fs::read_to_string(root.join("steamapps\\libraryfolders.vdf")).unwrap_or_default();
    let mut all = libraries(&text);
    if !all.contains(&root) {
        all.push(root);
    }
    all
}

fn libraries(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.trim().split('"').filter(|p| !p.trim().is_empty());
            (parts.next()? == "path").then(|| parts.next().map(|p| PathBuf::from(p.replace("\\\\", "\\"))))?
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_games() {
        let s = Settings { extra_games: vec!["mein.exe".into()], ignored: vec!["nein.exe".into()], ..Default::default() };
        let r = |p: &str, c: &str| recognise(p, c, &s);
        assert_eq!(r("C:\\Steam\\steamapps\\common\\Counter-Strike Global Offensive\\game\\bin\\win64\\cs2.exe", ""), Some("Counter-Strike 2".into()));
        assert_eq!(r("D:\\SteamLibrary\\steamapps\\common\\Teardown\\teardown.exe", ""), Some("Teardown".into()));
        assert_eq!(r("C:\\Java\\bin\\javaw.exe", "GLFW30"), Some("Minecraft".into()));
        assert_eq!(r("C:\\Java\\bin\\javaw.exe", "SunAwtFrame"), None);
        assert_eq!(r("C:\\Program Files (x86)\\Epic Games\\Launcher\\Portal\\EpicGamesLauncher.exe", ""), None);
        assert_eq!(r("C:\\Steam\\steamapps\\common\\wallpaper_engine\\wallpaper64.exe", ""), None);
        assert_eq!(r("C:\\Windows\\explorer.exe", ""), None);
        assert_eq!(r("C:\\Steam\\steamapps\\common\\Crash Bandicoot\\CrashBandicootNSaneTrilogy.exe", ""), Some("Crash Bandicoot".into()));
        assert_eq!(r("C:\\Steam\\steamapps\\common\\X\\UnityCrashHandler64.exe", ""), None);
        assert_eq!(r("C:\\Steam\\steamapps\\common\\X\\crashpad_handler.exe", ""), None);
        assert_eq!(r("C:\\Steam\\steamapps\\common\\X\\unins000.exe", ""), None);
        assert_eq!(r("C:\\x\\Mein.exe", ""), Some("Mein".into()));
        assert_eq!(r("C:\\Steam\\steamapps\\common\\X\\nein.exe", ""), None);
    }

    #[test]
    fn reads_steam_folders() {
        let t = "\"libraryfolders\"\n{\n \"0\"\n {\n  \"path\"\t\t\"C:\\\\Steam\"\n  \"label\" \"\"\n }\n \"1\"\n {\n  \"path\"  \"D:\\\\Spiele\"\n }\n}";
        assert_eq!(libraries(t), vec![PathBuf::from("C:\\Steam"), PathBuf::from("D:\\Spiele")]);
    }
}
