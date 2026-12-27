use crate::audio::{self, Source};
use crate::games::{self, Game};
use crate::kit::sprache::tr;
use crate::moments::{Kills, Loud, Moment};
use crate::ring::{AudioRing, RATE, SECOND, Take, VideoRing, join, mix};
use crate::settings::Settings;
use crate::video::{self, MediaType};
use crate::overlay::{self, Clip, Note};
use crate::{log, now, save};
use crate::kit::sprache::tf;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub const GAME: usize = 0;
pub const MIC: usize = 1;
pub const VOICE: usize = 2;

#[derive(Default)]
pub struct Shared {
    pub settings: RwLock<Settings>,
    pub game: Mutex<Option<Game>>,
    pub video: Mutex<VideoRing>,
    pub sounds: [Mutex<AudioRing>; 3],
    pub peaks: [AtomicU32; 3],
    pub kind: Mutex<Option<MediaType>>,
    pub frames: AtomicU32,
    pub dropped: AtomicU32,
    pub recording: AtomicBool,
    pub restart: AtomicBool,
    pub quit: AtomicBool,
    pub saving: AtomicU32,
    pub kills: Mutex<Kills>,
    pub loud: Mutex<Loud>,
    pub problem: Mutex<String>,
    pub key_taken: Mutex<String>,
    pub last_clip: Mutex<(u32, Clip)>,
    pub last_press: AtomicI64,
    pub recent: Mutex<Vec<String>>,
    pub photo: AtomicBool,
    pub reel_on: AtomicBool,
    pub reel_since: AtomicI64,
    pub reels: AtomicU32,
    pub menu: crate::menu::Menu,
}

impl Shared {
    pub fn status(&self) -> Value {
        let ring = self.video.lock().unwrap();
        let held = match (ring.packets.front(), ring.packets.back()) {
            (Some(a), Some(b)) => (b.time - a.time) as f64 / SECOND as f64,
            _ => 0.0,
        };
        let bytes = ring.bytes;
        drop(ring);
        let s = self.settings.read().unwrap();
        let clip = self.last_clip.lock().unwrap();
        let trouble = [&self.key_taken, &self.problem].iter().map(|p| p.lock().unwrap().clone()).find(|p| !p.is_empty()).unwrap_or_default();
        json!({
            "aktiv": s.active,
            "mikro": s.mic,
            "sprache": s.voice,
            "mitschnitt": self.reel_time(),
            "aufnahme": self.recording.load(Relaxed),
            "spiel": self.game.lock().unwrap().as_ref().map(|g| g.name.clone()).unwrap_or_default(),
            "exe": self.game.lock().unwrap().as_ref().map(|g| g.exe.clone()).unwrap_or_default(),
            "vorrat": held.min(s.seconds as f64),
            "mb": bytes / 1_000_000,
            "bilder": self.frames.load(Relaxed),
            "verworfen": self.dropped.load(Relaxed),
            "pegel": self.peaks.iter().map(|p| p.swap(0, Relaxed) as f32 / 32768.0).collect::<Vec<_>>(),
            "speichert": self.saving.load(Relaxed) > 0,
            "kills": self.kills.lock().unwrap().round,
            "clips": clip.0,
            "clip": clip.1.path.to_string_lossy(),
            "fehler": trouble,
            "zuletzt": *self.recent.lock().unwrap(),
        })
    }

    pub fn clip(self: &Arc<Self>) {
        let before = self.last_press.swap(now(), Relaxed);
        if before != 0 && now() - before < 3 * SECOND {
            return;
        }
        let seconds = self.settings.read().unwrap().seconds;
        self.clip_of(seconds);
    }

    pub fn clip_of(self: &Arc<Self>, seconds: u32) {
        let to = now();
        let from = to - seconds as i64 * SECOND;
        self.save(Moment { from, to, ..Default::default() });
    }

    pub fn reel_time(&self) -> Option<f64> {
        let since = self.reel_since.load(Relaxed);
        (since != 0).then(|| (now() - since) as f64 / SECOND as f64)
    }

    pub fn flip_reel(self: &Arc<Self>) {
        if self.reel_on.load(Relaxed) { self.reel_on.store(false, Relaxed) } else { crate::reel::start(self) }
    }

    pub fn take_photo(&self) {
        if self.recording.load(Relaxed) {
            self.photo.store(true, Relaxed);
        } else {
            crate::sound::play(crate::sound::Cue::Empty);
            overlay::show(self, Note::Failed(tr("Gerade läuft kein Spiel, es gibt nichts zu speichern").into()));
        }
    }

    fn keep_photo(self: &Arc<Self>, game: &Game, raw: video::Raw) {
        let (me, game) = (self.clone(), game.clone());
        std::thread::spawn(move || {
            let done = me.new_file(&game, tr("Foto"), "png").and_then(|path| {
                let mut data = raw.data;
                data.chunks_exact_mut(4).for_each(|p| {
                    p.swap(0, 2);
                    p[3] = 255;
                });
                let small = overlay::shrink(&data, raw.size);
                crate::window::save_png(&path, raw.size.0, raw.size.1, &data).map_err(|e| e.to_string()).map(|_| (path, small))
            });
            match done {
                Ok((path, small)) => {
                    log(&format!("Foto: {}", path.display()));
                    overlay::show(&me, Note::Photo(game.name, small));
                    if me.settings.read().unwrap().sound {
                        crate::sound::play(crate::sound::Cue::Saved);
                    }
                }
                Err(e) => {
                    log(&format!("Foto: {e}"));
                    overlay::show(&me, Note::Failed(e));
                }
            }
        });
    }

    pub fn new_file(&self, game: &Game, label: &str, kind: &str) -> Result<PathBuf, String> {
        let clean: String = game.name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c }).collect();
        let clean = clean.trim().trim_end_matches('.').to_string();
        let folder = self.settings.read().unwrap().folder.join(&clean);
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let name = format!("{clean} {} {label}", stamp());
        let name = name.trim_end();
        let mut path = folder.join(format!("{name}.{kind}"));
        let mut n = 2;
        while path.exists() {
            path = folder.join(format!("{name} ({n}).{kind}"));
            n += 1;
        }
        Ok(path)
    }

    pub fn save(self: &Arc<Self>, m: Moment) {
        let game = self.game.lock().unwrap().clone();
        let Some(game) = game else {
            crate::sound::play(crate::sound::Cue::Empty);
            overlay::show(self, Note::Failed(tr("Gerade läuft kein Spiel, es gibt nichts zu speichern").into()));
            return;
        };
        if m.label.is_empty() {
            overlay::show(self, Note::Saving(game.name.clone()));
        }
        let me = self.clone();
        me.saving.fetch_add(1, Relaxed);
        std::thread::spawn(move || {
            use windows::Win32::System::Threading::*;
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            let rest = m.to + SECOND / 5 - now();
            if rest > 0 {
                std::thread::sleep(Duration::from_nanos(rest as u64 * 100));
            }
            let began = std::time::Instant::now();
            let result = me.write(&game, m);
            me.saving.fetch_sub(1, Relaxed);
            let sound = me.settings.read().unwrap().sound;
            match result {
                Ok(clip) => {
                    log(&format!("Clip: {} ({} ms)", clip.path.display(), began.elapsed().as_millis()));
                    me.problem.lock().unwrap().clear();
                    overlay::show(&me, Note::Saved(clip.clone()));
                    let mut last = me.last_clip.lock().unwrap();
                    *last = (last.0 + 1, clip);
                    if sound {
                        crate::sound::play(crate::sound::Cue::Saved);
                    }
                }
                Err(e) => {
                    log(&format!("Clip nicht gespeichert: {e}"));
                    *me.problem.lock().unwrap() = tf!("Clip nicht gespeichert: {e}"; e);
                    overlay::show(&me, Note::Failed(e));
                    crate::sound::play(crate::sound::Cue::Empty);
                }
            }
        });
    }

    fn take(&self, from: i64, to: i64, takes: &mut Vec<Take>) -> bool {
        let last = takes.last().map(|t| t.to).filter(|end| from < end + 3 * SECOND);
        let packets = {
            let ring = self.video.lock().unwrap();
            last.map_or_else(|| ring.cut(from, to), |end| ring.between(end - SECOND / 60, to))
        };
        let Some(from) = last.or(packets.first().map(|p| p.time)) else { return false };
        let to = packets.last().map_or(from, |p| p.time + SECOND / 60);
        let tracks = std::array::from_fn(|i| {
            let s = self.sounds[i].lock().unwrap();
            (i == GAME || s.has_data(from)).then(|| s.cut(from, to))
        });
        takes.push(Take { from, to, packets, tracks });
        true
    }

    fn write(&self, game: &Game, m: Moment) -> Result<Clip, String> {
        static ONE: Mutex<()> = Mutex::new(());
        let mut takes = m.takes;
        if m.to > m.from {
            self.take(m.from, m.to, &mut takes);
        }
        let (packets, mut tracks) = join(&takes);
        if packets.len() < 10 {
            return Err(tr("noch nichts aufgenommen").into());
        }
        let kind = self.kind.lock().unwrap().clone().ok_or(tr("Videoformat fehlt"))?;
        tracks.insert(0, mix(&tracks));
        let fps = self.settings.read().unwrap().fps;
        let _one = ONE.lock().unwrap();
        let path = self.new_file(game, &m.label, "mp4")?;
        let part = path.with_extension("part.mp4");
        save::write(&part, &kind, &packets, &tracks, fps).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })?;
        std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
        let what = if m.label.is_empty() { game.name.clone() } else { m.label.clone() };
        let length: i64 = takes.iter().map(|t| t.to - t.from).sum();
        let (mut marks, mut at) = (Vec::new(), 0);
        let kills = self.kills.lock().unwrap();
        for t in &takes {
            let long = t.to - t.from;
            marks.extend(kills.marks(t.from, t.to).iter().map(|m| (at as f32 + m * long as f32) / length as f32));
            at += long;
        }
        Ok(Clip { path, what, length: length as f64 / SECOND as f64, marks })
    }

    pub fn reload(&self) {
        let Ok(new) = Settings::read() else { return };
        let mut old = self.settings.write().unwrap();
        let hard = (&old.ignored, old.active, old.height, old.fps, old.mbit, &old.codec, old.mark) != (&new.ignored, new.active, new.height, new.fps, new.mbit, &new.codec, new.mark);
        let keep = new.keep_seconds() as i64;
        *old = new;
        drop(old);
        self.keep(keep);
        if hard {
            self.restart.store(true, Relaxed);
        }
    }
}

impl Shared {
    fn keep(&self, seconds: i64) {
        self.video.lock().unwrap().keep = seconds * SECOND;
        self.sounds.iter().for_each(|a| a.lock().unwrap().keep = seconds * RATE + RATE);
    }

    fn wish(&self, slot: usize) -> Option<String> {
        let s = self.settings.read().unwrap();
        match slot {
            GAME => Some(String::new()),
            MIC => s.mic.then(|| s.mic_device.clone()),
            _ => s.voice.then(|| s.voice_app.clone()),
        }
    }
}

fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

fn session(shared: &Arc<Shared>, game: &Game, greeted: &mut u32, resume: &mut u32) {
    let s = shared.settings.read().unwrap().clone();
    let stop = AtomicBool::new(false);
    *shared.video.lock().unwrap() = VideoRing::default();
    shared.sounds.iter().for_each(|a| *a.lock().unwrap() = AudioRing::default());
    shared.keep(shared.settings.read().unwrap().keep_seconds() as i64);
    shared.photo.store(false, Relaxed);
    *shared.kind.lock().unwrap() = None;
    let _ = shared.kills.lock().unwrap().close(1);
    *shared.loud.lock().unwrap() = Loud::default();
    shared.problem.lock().unwrap().clear();
    shared.frames.store(0, Relaxed);
    shared.dropped.store(0, Relaxed);
    log(&format!("Aufnahme: {} ({})", game.name, game.exe));
    let screen = games::picture_size(game.hwnd);
    std::thread::scope(|scope| {
        let (stop, s) = (&stop, &s);
        let video = scope.spawn(move || {
            let o = video::Options { height: s.height, fps: s.fps, bits: s.mbit * 1_000_000, codec: s.codec.clone(), mark: s.mark };
            let target = video::Target { ring: &shared.video, kind: &shared.kind, frames: &shared.frames, dropped: &shared.dropped, stop };
            let photo = video::Photo { wanted: &shared.photo, done: &|raw| shared.keep_photo(game, raw) };
            video::record(game.hwnd, screen, &o, &target, &photo)
        });
        for slot in [GAME, MIC, VOICE] {
            scope.spawn(move || {
                let mut told = false;
                while !stop.load(Relaxed) {
                    let mut rest = 15;
                    let wish = shared.wish(slot);
                    if wish.is_none() {
                        rest = 1;
                    }
                    let source = wish.clone().and_then(|w| match slot {
                        GAME => Some(Source::Process(game.pid)),
                        MIC => Some(Source::Microphone(w)),
                        _ => games::voice_process(&w).map(Source::Process),
                    });
                    if let Some(source) = source {
                        let heard = |t: i64, rms: f32| {
                            if slot == MIC && shared.settings.read().unwrap().auto_loud && shared.loud.lock().unwrap().hear(t, rms) {
                                let seconds = shared.settings.read().unwrap().seconds.min(25) as i64;
                                shared.save(Moment { from: t - (seconds - 5) * SECOND, to: t + 5 * SECOND, label: tr("Laut").into(), ..Default::default() });
                            }
                        };
                        let over = || stop.load(Relaxed) || shared.wish(slot) != wish;
                        match audio::record(source, &shared.sounds[slot], &shared.peaks[slot], &over, &heard) {
                            Ok(()) => rest = 1,
                            Err(e) if !told => {
                                log(&format!("Tonspur {slot}: {e}"));
                                told = true;
                            }
                            Err(_) => {}
                        }
                    }
                    for _ in 0..rest {
                        if !stop.load(Relaxed) && shared.wish(slot) == wish {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                }
            });
        }
        let (began, mut grown) = (video::output_size(screen, s.height), 0);
        shared.recording.store(true, Relaxed);
        crate::tray::reload();
        while !video.is_finished() && !shared.quit.load(Relaxed) && !shared.restart.load(Relaxed) && games::alive(game.hwnd) {
            std::thread::sleep(Duration::from_millis(500));
            let s = shared.settings.read().unwrap().clone();
            let done = {
                let mut kills = shared.kills.lock().unwrap();
                if s.auto_kills { kills.tick(now(), s.min_kills, |from, to, takes| shared.take(from, to, takes)) } else { kills.close(1).and(None) }
            };
            if let Some(m) = done {
                shared.save(m);
            }
            if *greeted != game.pid && shared.frames.load(Relaxed) > 0 {
                *greeted = game.pid;
                overlay::show(shared, Note::Ready(game.name.clone()));
            }
            if *resume == game.pid && shared.frames.load(Relaxed) > 0 {
                *resume = 0;
                crate::reel::start(shared);
            }
            let size = games::window_size(game.hwnd).map(|w| video::output_size(w, s.height));
            grown = if size.is_some_and(|z| z.0 * z.1 > began.0 * began.1) { grown + 1 } else { 0 };
            if grown == 2 {
                break;
            }
            if let Some(other) = current_game(shared, &s)
                && other.pid != game.pid
            {
                break;
            }
        }
        let rest = shared.kills.lock().unwrap().close(s.min_kills);
        if let Some(m) = rest.filter(|_| s.auto_kills) {
            shared.save(m);
        }
        let running = shared.reel_on.swap(false, Relaxed);
        *resume = if running && games::alive(game.hwnd) && shared.settings.read().unwrap().active { game.pid } else { 0 };
        let mut ending = None;
        while shared.saving.load(Relaxed) + shared.reels.load(Relaxed) > 0 && !(shared.quit.load(Relaxed) && ending.get_or_insert_with(std::time::Instant::now).elapsed() > Duration::from_secs(10)) {
            std::thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Relaxed);
        match video.join() {
            Ok(Err(e)) => {
                log(&format!("Bildaufnahme: {e}"));
                *shared.problem.lock().unwrap() = tf!("Bildaufnahme: {e}"; e);
            }
            Err(_) => log("Bildaufnahme abgestürzt"),
            _ => {}
        }
    });
    shared.recording.store(false, Relaxed);
    crate::menu::close(shared);
    crate::tray::reload();
    shared.video.lock().unwrap().clear();
    shared.sounds.iter().for_each(|a| a.lock().unwrap().clear());
    log(&format!("Ende: {} Bilder, {} verworfen", shared.frames.load(Relaxed), shared.dropped.load(Relaxed)));
}

fn current_game(shared: &Shared, s: &Settings) -> Option<Game> {
    let (hwnd, pid, path, class) = games::foreground()?;
    let exe = games::file_name(&path);
    let found = games::recognise(&path, &class, s);
    if found.is_none() && !["explorer.exe", "kecksreplay.exe", "kecks-replay.exe", "kecks replay.exe", "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe", "lockapp.exe"].contains(&exe.as_str()) {
        let mut recent = shared.recent.lock().unwrap();
        if recent.first() != Some(&exe) {
            recent.retain(|e| *e != exe);
            recent.insert(0, exe.clone());
            recent.truncate(6);
        }
    }
    found.map(|name| Game { hwnd, pid, exe, name })
}

pub fn watch(shared: Arc<Shared>) {
    let (mut greeted, mut resume) = (0, 0);
    while !shared.quit.load(Relaxed) {
        shared.restart.store(false, Relaxed);
        let s = shared.settings.read().unwrap().clone();
        let game = current_game(&shared, &s).filter(|_| s.active);
        if let Some(game) = game {
            *shared.game.lock().unwrap() = Some(game.clone());
            session(&shared, &game, &mut greeted, &mut resume);
            *shared.game.lock().unwrap() = None;
            if !shared.problem.lock().unwrap().is_empty() {
                std::thread::sleep(Duration::from_secs(5));
            }
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::Packet;

    fn feed(shared: &Shared, seconds: std::ops::Range<i64>) {
        shared.keep(51);
        for s in seconds {
            for i in 0..60 {
                shared.video.lock().unwrap().push(Packet { time: s * SECOND + i * SECOND / 60, key: i == 0, data: vec![s as u8].into() });
            }
            shared.sounds[GAME].lock().unwrap().push(s * SECOND, &vec![[s as i16, 0]; RATE as usize]);
        }
    }

    #[test]
    fn scenes_outlive_the_buffer_and_join() {
        let shared = Shared::default();
        let mut takes = Vec::new();
        feed(&shared, 0..30);
        assert!(shared.take(14 * SECOND, 24 * SECOND, &mut takes));
        assert!(shared.take(25 * SECOND, 28 * SECOND, &mut takes) && shared.take(22 * SECOND, 28 * SECOND, &mut takes));
        feed(&shared, 30..120);
        assert!(!shared.take(10 * SECOND, 20 * SECOND, &mut Vec::new()));
        shared.sounds[MIC].lock().unwrap().push(119 * SECOND, &vec![[7, 7]; RATE as usize]);
        assert!(shared.take(110 * SECOND, 118 * SECOND, &mut takes));
        let (packets, tracks) = join(&takes);
        let length: i64 = takes.iter().map(|t| t.to - t.from).sum();
        assert!((length - 22 * SECOND).abs() < SECOND / 10, "{length}");
        assert_eq!((packets[0].time, packets[0].key, packets[0].data[0]), (0, true, 14));
        assert!(packets.windows(2).all(|w| (1..SECOND / 50).contains(&(w[1].time - w[0].time))));
        let cut = packets.iter().position(|p| p.data[0] == 110).unwrap();
        assert!(packets[cut].key && packets[cut - 1].data[0] == 28);
        for p in packets.iter().skip(5).step_by(37) {
            assert_eq!(tracks[0][(p.time * RATE / SECOND) as usize + 4][0], p.data[0] as i16);
        }
        assert_eq!(tracks.len(), 2);
        assert!(tracks[0].len().abs_diff(tracks[1].len()) <= 4 && tracks[0].len().abs_diff((length * RATE / SECOND) as usize) <= 4);
    }
}
