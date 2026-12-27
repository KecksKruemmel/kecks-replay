use crate::player;
use crate::settings::data_dir;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW};
use windows_core::PCWSTR;

pub const THUMB: (u32, u32) = (384, 216);

#[derive(Clone, PartialEq, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub game: String,
    pub date: String,
    pub label: String,
    pub size: u64,
    pub made: SystemTime,
}

pub fn day(ago: u16) -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let (mut d, mut m, y) = (t.wDay, t.wMonth, t.wYear);
    if ago >= d {
        m = if m == 1 { 12 } else { m - 1 };
        d += match m {
            2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
    }
    format!("{:02}.{m:02}.", d - ago)
}

fn read_name(game: &str, stem: &str) -> (String, String) {
    if let Some(d) = medal_date(stem) {
        return (format!("{}.{}. {}:{}", &d[6..8], &d[4..6], &d[8..10], &d[10..12]), stem[stem.find(d).unwrap() + d.len()..].trim().to_string());
    }
    let rest = stem.strip_prefix(game).unwrap_or(stem).trim();
    let shape = |s: &str| s.len() == 19 && s.bytes().zip("0000-00-00 00.00.00".bytes()).all(|(a, b)| if b == b'0' { a.is_ascii_digit() } else { a == b });
    match rest.get(..19).filter(|d| shape(d)) {
        Some(d) => (format!("{}.{}. {}:{}", &d[8..10], &d[5..7], &d[11..13], &d[14..16]), rest[19..].trim().to_string()),
        None => (String::new(), rest.to_string()),
    }
}

fn medal_date(stem: &str) -> Option<&str> {
    let digits = stem.strip_prefix("MedalTV")?.split(' ').next()?;
    let at = digits.len().checked_sub(17)?;
    digits.get(at..).filter(|d| d.bytes().all(|b| b.is_ascii_digit()))
}

pub fn medal_folder() -> Option<PathBuf> {
    if std::env::var_os("KECKSREPLAY_DATA").is_some() {
        return None;
    }
    Some(PathBuf::from("C:\\Medal\\Clips")).filter(|p| p.is_dir())
}

pub fn scan_all(folder: &Path, medal: bool) -> Vec<Clip> {
    let mut clips = scan(folder);
    if let Some(m) = medal_folder().filter(|m| medal && m != folder) {
        clips.extend(scan(&m));
        clips.sort_by_key(|c| std::cmp::Reverse(c.made));
    }
    clips
}

fn stars_file() -> PathBuf {
    data_dir().join("favoriten.json")
}

pub fn stars() -> HashSet<PathBuf> {
    std::fs::read(stars_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn keep_stars(stars: &HashSet<PathBuf>) -> std::io::Result<()> {
    let part = stars_file().with_extension("part");
    std::fs::write(&part, serde_json::to_vec_pretty(stars)?)?;
    std::fs::rename(part, stars_file())
}

fn new_stem(game: &str, stem: &str, label: &str) -> String {
    let clean: String = label.chars().map(|c| if "<>:\"/\\|?*.".contains(c) || c.is_control() { ' ' } else { c }).take(80).collect();
    let clean = clean.trim();
    let base = match medal_date(stem) {
        Some(d) => &stem[..stem.find(d).unwrap() + d.len()],
        None if !read_name(game, stem).0.is_empty() => {
            let skip = stem.len() - stem.strip_prefix(game).unwrap_or(stem).trim_start().len();
            &stem[..skip + 19]
        }
        None => "",
    };
    if clean.is_empty() && base.is_empty() { stem.to_string() } else { format!("{base} {clean}").trim().to_string() }
}

pub fn rename(clip: &Clip, label: &str) -> std::io::Result<PathBuf> {
    let stem = clip.path.file_stem().unwrap_or_default().to_string_lossy();
    let new = clip.path.with_file_name(format!("{}.mp4", new_stem(&clip.game, &stem, label)));
    if new == clip.path {
        return Ok(new);
    }
    if new.exists() && !new.as_os_str().eq_ignore_ascii_case(&clip.path) {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(&clip.path, &new)?;
    Ok(new)
}

pub fn scan(folder: &Path) -> Vec<Clip> {
    let mut clips = Vec::new();
    let folders = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    for dir in folders.chain([folder.to_path_buf()]) {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = e.path();
            let Some(stem) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".mp4")).filter(|n| !n.ends_with(".part") && !n.ends_with(".live")) else { continue };
            let Ok(meta) = e.metadata() else { continue };
            let game = if dir == folder { String::new() } else { dir.file_name().unwrap_or_default().to_string_lossy().into_owned() };
            let (date, label) = read_name(&game, stem);
            clips.push(Clip { game: if game.is_empty() { stem.to_string() } else { game }, date, label, size: meta.len(), made: meta.created().or(meta.modified()).unwrap_or(SystemTime::UNIX_EPOCH), path });
        }
    }
    clips.sort_by_key(|c| std::cmp::Reverse(c.made));
    clips
}

pub fn free(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(path).is_ok()
}

pub fn recycle(path: &Path) -> bool {
    let name: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE as u32, pFrom: PCWSTR(name.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16, ..Default::default() };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() && !path.exists() }
}

pub fn rescue(folder: &Path, readable: impl Fn(&Path) -> bool) {
    let begun = std::time::SystemTime::now();
    for dir in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".live.mp4") else { continue };
            let Some(meta) = e.metadata().ok().filter(|m| m.modified().is_ok_and(|t| t <= begun)) else { continue };
            if meta.len() == 0 {
                let _ = std::fs::remove_file(e.path());
                continue;
            }
            let to = dir.join(format!("{stem}.mp4"));
            if !to.exists() && readable(&e.path()) && std::fs::rename(e.path(), &to).is_ok() {
                crate::log(&format!("Mitschnitt gerettet: {}", to.display()));
            }
        }
    }
}

pub fn sweep(folder: &Path, age: Duration) {
    for dir in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let game = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.strip_suffix(".part.mp4").is_some_and(|stem| stem.starts_with(&format!("{game} ")) && !read_name(&game, stem).0.is_empty());
            let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m.elapsed().is_ok_and(|a| a > age));
            if ours && old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

pub struct Thumb {
    pub path: PathBuf,
    pub picture: Option<Vec<u8>>,
    pub length: f64,
}

fn cache_file(path: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::hash::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()?).hash(&mut h);
    Some(data_dir().join("vorschau").join(format!("{:016x}.bild", h.finish())))
}

fn read_cache(file: &Path) -> Option<(Vec<u8>, f64)> {
    let bytes = std::fs::read(file).ok()?;
    let length = f64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
    let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes[8..])).read_info().ok()?;
    let mut out = vec![0; (THUMB.0 * THUMB.1 * 4) as usize];
    let info = reader.next_frame(&mut out).ok()?;
    (info.width == THUMB.0 && info.height == THUMB.1 && info.color_type == png::ColorType::Rgba).then_some((out, length))
}

fn write_cache(file: &Path, picture: &[u8], length: f64) -> Option<()> {
    let mut bytes = length.to_le_bytes().to_vec();
    let mut e = png::Encoder::new(&mut bytes, THUMB.0, THUMB.1);
    e.set_color(png::ColorType::Rgba);
    e.write_header().ok()?.write_image_data(picture).ok()?;
    std::fs::create_dir_all(file.parent()?).ok()?;
    std::fs::write(file, bytes).ok()
}

fn picture_of(path: &Path) -> (Option<Vec<u8>>, f64) {
    let file = cache_file(path);
    if let Some((p, l)) = file.as_deref().and_then(read_cache) {
        return (Some(p), l);
    }
    match player::thumbnail(path, THUMB) {
        Ok((p, l)) => {
            if let Some(f) = file {
                write_cache(&f, &p, l);
            }
            (Some(p), l)
        }
        Err(_) => (None, 0.0),
    }
}

fn tidy_cache() {
    for e in std::fs::read_dir(data_dir().join("vorschau")).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|m| m.elapsed().is_ok_and(|a| a > Duration::from_secs(120 * 86_400))) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn thumbs(wake: impl Fn() + Send + 'static) -> (Sender<PathBuf>, Receiver<Thumb>) {
    let (ask, wanted) = channel::<PathBuf>();
    let (give, done) = channel();
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        tidy_cache();
        let mut wishes: Vec<PathBuf> = Vec::new();
        loop {
            if wishes.is_empty() {
                let Ok(p) = wanted.recv() else { return };
                wishes.push(p);
            }
            wishes.extend(wanted.try_iter());
            let Some(path) = wishes.pop() else { continue };
            let (picture, length) = picture_of(&path);
            if give.send(Thumb { path, picture, length }).is_err() {
                return;
            }
            wake();
        }
    });
    (ask, done)
}

#[derive(Clone)]
pub struct Job {
    pub name: &'static str,
    pub progress: Arc<AtomicU32>,
    pub result: Arc<Mutex<Option<Result<PathBuf, String>>>>,
}

impl Job {
    pub fn start(name: &'static str, wake: impl Fn() + Send + 'static, work: impl FnOnce(&AtomicU32) -> windows_core::Result<PathBuf> + Send + 'static) -> Self {
        let job = Self { name, progress: Default::default(), result: Default::default() };
        let me = job.clone();
        std::thread::spawn(move || {
            let r = work(&me.progress).map_err(|e| e.message().to_string());
            *me.result.lock().unwrap() = Some(r);
            wake();
        });
        job
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweeps_only_old_own_parts() {
        let root = std::env::temp_dir().join(format!("kecksreplay-sweep-{}", std::process::id()));
        let dir = root.join("CS2");
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, minutes: u64| {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(minutes * 60)).unwrap();
        };
        make("CS2 2026-12-25 13.45.10.part.mp4", 11);
        make("CS2 2026-12-25 13.45.11 Schnitt.part.mp4", 1);
        make("Urlaub.part.mp4", 11);
        make("CS2 2026-12-25 13.45.12.mp4", 11);
        sweep(&root, Duration::from_secs(600));
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["CS2 2026-12-25 13.45.11 Schnitt.part.mp4", "CS2 2026-12-25 13.45.12.mp4", "Urlaub.part.mp4"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(read_name("CS2", "CS2 2026-12-25 13.45.10 3 Kills"), ("25.12. 13:45".into(), "3 Kills".into()));
        assert_eq!(read_name("CS2", "CS2 2026-12-25 13.45.10"), ("25.12. 13:45".into(), "".into()));
        assert_eq!(read_name("CS2", "Mein Ace"), ("".into(), "Mein Ace".into()));
        assert_eq!(read_name("Äöü", "Äöü ßßßßßßßßßßßß"), ("".into(), "ßßßßßßßßßßßß".into()));
        assert_eq!(read_name("Among Us", "MedalTVAmongUs20260622190850512"), ("22.06. 19:08".into(), "".into()));
        assert_eq!(read_name("Among Us", "MedalTVAmongUs20260622190850512 Ace"), ("22.06. 19:08".into(), "Ace".into()));
    }

    #[test]
    fn renaming_keeps_game_and_date() {
        assert_eq!(new_stem("CS2", "CS2 2026-12-25 13.45.10 3 Kills", " Bester: Ace? "), "CS2 2026-12-25 13.45.10 Bester  Ace");
        assert_eq!(new_stem("CS2", "CS2 2026-12-25 13.45.10 3 Kills", ""), "CS2 2026-12-25 13.45.10");
        assert_eq!(new_stem("Among Us", "MedalTVAmongUs20260622190850512", "Lustig"), "MedalTVAmongUs20260622190850512 Lustig");
        assert_eq!(new_stem("CS2", "Mein Ace", "Neu"), "Neu");
        assert_eq!(new_stem("CS2", "Mein Ace", "..."), "Mein Ace");
    }

    #[test]
    fn rename_never_overwrites() {
        let root = std::env::temp_dir().join(format!("kecksreplay-rename-{}", std::process::id()));
        let dir = root.join("CS2");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["CS2 2026-12-25 13.45.10.mp4", "CS2 2026-12-25 13.45.10 Ace.mp4", "CS2 2026-12-25 13.45.11 Mitschnitt.live.mp4"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let clips = scan(&root);
        assert_eq!(clips.len(), 2);
        let plain = clips.iter().find(|c| c.label.is_empty()).unwrap();
        assert!(rename(plain, "Ace").is_err());
        assert!(rename(plain, "Neu").unwrap().ends_with("CS2 2026-12-25 13.45.10 Neu.mp4"));
        let empty = dir.join("CS2 2026-12-25 13.45.12 Mitschnitt.live.mp4");
        std::fs::write(&empty, "").unwrap();
        rescue(&root, |_| false);
        assert_eq!((scan(&root).len(), empty.exists()), (2, false));
        rescue(&root, |_| true);
        assert_eq!(scan(&root).len(), 3);
        std::fs::remove_dir_all(root).unwrap();
    }
}
