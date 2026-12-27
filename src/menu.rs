use crate::engine::{MIC, Shared, VOICE};
use crate::kit::sprache::{tf, tr};
use crate::kit::{Look, find, is_calm};
use crate::overlay::{self, Clip, Note, PAD, Place, RED, Stage, area, tone};
use crate::ring::SECOND;
use crate::video::Timer;
use crate::{cut, log, now, share, shelf, window};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_core::Result;
use windows_numerics::Vector2;

pub const LENGTHS: [u32; 7] = [10, 15, 30, 60, 120, 180, 300];
const ROWS: [Row; 6] = [Row::Clip, Row::Reel, Row::Photo, Row::Mic, Row::Voice, Row::Last];
const WIDE: f32 = 424.0;
const TOP: f32 = 138.0;
const STEP: f32 = 35.0;
const LAST: f32 = 94.0;
const FOOT: f32 = 40.0;
const HIGH: f32 = TOP + STEP * 5.0 + 6.0 + LAST + FOOT;
const SIZE: (f32, f32) = (WIDE + 2.0 * PAD, HIGH + 2.0 * PAD);
const INSET: f32 = 20.0;
const PATIENCE: Duration = Duration::from_secs(12);
const IN: f32 = 0.30;
const OUT: f32 = 0.16;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Clip,
    Reel,
    Photo,
    Mic,
    Voice,
    Last,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Close,
}

pub struct State {
    row: usize,
    seconds: u32,
    pick: usize,
    sure: bool,
    touched: Instant,
}

impl State {
    fn new(seconds: u32) -> Self {
        Self { row: 0, seconds, pick: 0, sure: false, touched: Instant::now() }
    }

    fn step(&mut self, by: i32) {
        self.row = (self.row as i32 + by).rem_euclid(ROWS.len() as i32) as usize;
    }

    fn stretch(&mut self, up: bool, most: u32) {
        let mut all: Vec<u32> = LENGTHS.into_iter().chain([most]).filter(|l| *l <= most).collect();
        all.sort();
        all.dedup();
        let next = if up { all.iter().find(|l| **l > self.seconds) } else { all.iter().rev().find(|l| **l < self.seconds) };
        self.seconds = next.copied().unwrap_or(self.seconds).min(most);
    }
}

pub static OPEN: AtomicBool = AtomicBool::new(false);

pub fn flip(shared: &Arc<Shared>) {
    if OPEN.load(Relaxed) {
        return close(shared);
    }
    if !shared.recording.load(Relaxed) {
        crate::sound::play(crate::sound::Cue::Empty);
        return overlay::show(shared, Note::Failed(tr("Das Menü geht auf, sobald ein Spiel läuft").into()));
    }
    let mut state = shared.menu.lock().unwrap();
    if state.is_some() {
        return;
    }
    *state = Some(State::new(shared.settings.read().unwrap().seconds));
    drop(state);
    OPEN.store(true, Relaxed);
    crate::tray::reload();
    let me = shared.clone();
    std::thread::spawn(move || {
        if let Err(e) = run(&me) {
            log(&format!("Menü: {e}"));
        }
        close(&me);
        *me.menu.lock().unwrap() = None;
    });
}

pub fn close(_: &Shared) {
    if OPEN.swap(false, Relaxed) {
        crate::tray::reload();
    }
}

pub fn press(shared: &Arc<Shared>, key: Press) {
    if !OPEN.load(Relaxed) {
        return;
    }
    let (row, seconds, pick, sure) = {
        let mut state = shared.menu.lock().unwrap();
        let Some(s) = state.as_mut() else { return };
        s.touched = Instant::now();
        match key {
            Press::Up => s.step(-1),
            Press::Down => s.step(1),
            Press::Left | Press::Right if ROWS[s.row] == Row::Clip => {
                let most = shared.settings.read().unwrap().keep_seconds() - 6;
                s.stretch(key == Press::Right, most);
            }
            Press::Left if ROWS[s.row] == Row::Last => s.pick = s.pick.saturating_sub(1),
            Press::Right if ROWS[s.row] == Row::Last => s.pick = (s.pick + 1).min(2),
            _ => {}
        }
        let sure = s.sure;
        s.sure = key == Press::Enter && ROWS[s.row] == Row::Last && s.pick == 2;
        (ROWS[s.row], s.seconds, s.pick, sure)
    };
    if key == Press::Close {
        return close(shared);
    }
    let side = matches!(key, Press::Left | Press::Right);
    if key != Press::Enter && !(side && matches!(row, Row::Mic | Row::Voice)) {
        return;
    }
    match row {
        Row::Clip => {
            close(shared);
            shared.clip_of(seconds);
        }
        Row::Reel => {
            shared.flip_reel();
            close(shared);
        }
        Row::Photo => {
            close(shared);
            shared.take_photo();
        }
        Row::Mic | Row::Voice => {
            let mut s = shared.settings.write().unwrap();
            if row == Row::Mic { s.mic = !s.mic } else { s.voice = !s.voice }
            let _ = s.save();
        }
        Row::Last => {
            let clip = shared.last_clip.lock().unwrap().1.clone();
            if !clip.path.is_file() || pick == 2 && !sure {
                return;
            }
            close(shared);
            match pick {
                0 => copied(shared, share::copy(&clip.path)),
                1 => send(shared, clip),
                _ => throw(shared, clip.path),
            }
        }
    }
}

fn copied(shared: &Shared, done: Result<()>) {
    overlay::show(shared, match done {
        Ok(()) => Note::Info(tr("Clip kopiert").into(), tr("In Discord mit Strg+V einfügen").into()),
        Err(e) => Note::Failed(e.message().to_string()),
    });
}

fn send(shared: &Arc<Shared>, clip: Clip) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Relaxed) {
        return;
    }
    let me = shared.clone();
    std::thread::spawn(move || {
        let fits = std::fs::metadata(&clip.path).is_ok_and(|m| m.len() <= cut::DISCORD);
        let small = if fits {
            Ok(clip.path)
        } else {
            let done = Arc::new(AtomicU32::new(0));
            overlay::show(&me, Note::Shrinking(done.clone()));
            cut::small(&clip.path, 0.0, clip.length, &done)
        };
        copied(&me, small.and_then(|p| share::copy(&p)));
        BUSY.store(false, Relaxed);
    });
}

fn throw(shared: &Arc<Shared>, path: PathBuf) {
    let me = shared.clone();
    std::thread::spawn(move || {
        if shelf::recycle(&path) {
            let mut last = me.last_clip.lock().unwrap();
            let next = if last.1.path == path { Clip::default() } else { last.1.clone() };
            *last = (last.0 + 1, next);
            drop(last);
            overlay::show(&me, Note::Info(tr("Clip gelöscht").into(), tr("Liegt im Papierkorb").into()));
        } else {
            overlay::show(&me, Note::Failed(tr("Ließ sich nicht löschen, der Clip wird noch benutzt").into()));
        }
    });
}

struct Seen {
    row: usize,
    lines: [(String, String, f32); 5],
    title: String,
    sub: String,
    reel: bool,
    most: f64,
    held: f64,
    seconds: u32,
    marks: Vec<f32>,
    last: Option<Clip>,
    pick: usize,
    sure: bool,
}

fn look_at(shared: &Shared) -> Option<Seen> {
    let (row, seconds, pick, sure) = shared.menu.lock().unwrap().as_ref().map(|s| (s.row, s.seconds, s.pick, s.sure))?;
    let s = shared.settings.read().unwrap().clone();
    let held = {
        let ring = shared.video.lock().unwrap();
        ring.packets.front().zip(ring.packets.back()).map_or(0.0, |(a, b)| (b.time - a.time) as f64 / SECOND as f64)
    };
    let most = s.keep_seconds() as f64 - 6.0;
    let held = held.min(most);
    let level = |slot: usize| ((20.0 * (shared.peaks[slot].swap(0, Relaxed) as f32 / 32768.0).max(1e-5).log10() + 50.0) / 50.0).clamp(0.0, 1.0);
    let on = |b: bool| tr(if b { "An" } else { "Aus" }).to_string();
    let reel = shared.reel_time();
    let lines = [
        (tr("Clip speichern").into(), format!("‹  {}  ›", window::clock(seconds as f64)), 0.0),
        (tr("Mitschnitt").into(), reel.map_or(tr("Starten").into(), |t| format!("{}  {}", tr("Stopp"), window::clock(t))), 0.0),
        (tr("Foto").into(), if s.key_photo & 0xff == 0 { String::new() } else { window::key_name(s.key_photo) }, 0.0),
        (tr("Mikrofon").into(), on(s.mic), if s.mic { level(MIC) } else { 0.0 }),
        (tr("Sprachchat").into(), on(s.voice), if s.voice { level(VOICE) } else { 0.0 }),
    ];
    let title = shared.game.lock().unwrap().as_ref().map(|g| g.name.clone()).unwrap_or_default();
    let sub = tf!("{} im Speicher · {}p · {} fps", window::clock(held), s.height, s.fps);
    let end = now();
    let marks = shared.kills.lock().unwrap().marks(end - (most * SECOND as f64) as i64, end);
    let marks = marks.into_iter().filter(|m| *m as f64 >= 1.0 - held / most).collect();
    let last = Some(shared.last_clip.lock().unwrap().1.clone()).filter(|c| c.path.is_file());
    Some(Seen { row, lines, title, sub, reel: reel.is_some(), most, held, seconds, marks, last, pick, sure })
}

fn run(shared: &Arc<Shared>) -> Result<()> {
    let (theme, side) = {
        let s = shared.settings.read().unwrap();
        (find(&s.theme), s.overlay == "links")
    };
    let hwnd = shared.game.lock().unwrap().as_ref().map_or(0, |g| g.hwnd);
    let mut place = Place::of(hwnd, !side, SIZE);
    place.middle(SIZE.1);
    let stage = Stage::new(place, SIZE)?;
    let timer = Timer::new()?;
    let opened = Instant::now();
    let (mut mark, mut levels, mut closing) = (0.0f32, [0.0f32; 5], None::<Instant>);
    let mut reach = 0.0f32;
    let mut shown: Option<(PathBuf, Option<Vec<u8>>)> = None;
    let mut coming = None;
    let mut before = now();
    loop {
        overlay::pump();
        let Some(seen) = look_at(shared) else { return Ok(()) };
        let patient = shared.menu.lock().unwrap().as_ref().is_some_and(|s| s.touched.elapsed() < PATIENCE);
        if !patient {
            close(shared);
        }
        if closing.is_none() && !OPEN.load(Relaxed) {
            closing = Some(Instant::now());
        }
        let out = closing.map_or(0.0, |c| c.elapsed().as_secs_f32() / OUT);
        if out >= 1.0 {
            return Ok(());
        }
        let dt = ((now() - before) as f32 / SECOND as f32).min(0.1);
        before = now();
        let to = seen.row as f32;
        mark = if is_calm() || (to - mark).abs() < 0.004 { to } else { mark + (to - mark) * (1.0 - (-dt * 22.0).exp()) };
        for (l, line) in levels.iter_mut().zip(&seen.lines) {
            *l = line.2.max(*l - dt * 1.8);
        }
        let far = (seen.seconds as f64 / seen.most) as f32;
        reach = if is_calm() || (far - reach).abs() < 0.002 { far } else { reach + (far - reach) * (1.0 - (-dt * 14.0).exp()) };
        if let Some(clip) = seen.last.as_ref().filter(|c| shown.as_ref().is_none_or(|s| s.0 != c.path)) {
            shown = Some((clip.path.clone(), None));
            coming = Some(overlay::preview(clip.path.clone()));
        }
        if let Some((pixels, _)) = coming.as_ref().and_then(|c| c.try_recv().ok()) {
            shown.as_mut().unwrap().1 = Some(pixels);
        }
        let picture = shown.as_ref().and_then(|s| s.1.as_deref());
        let open = (opened.elapsed().as_secs_f32() / IN).min(1.0);
        stage.canvas.frame(|c, t| unsafe { paint(c, t, theme, &seen, (mark, reach), &levels, picture, if is_calm() { 9.0 } else { opened.elapsed().as_secs_f32() }) })?;
        stage.present((1.0 - (1.0 - open).powi(4)) * (1.0 - out * out))?;
        let busy = open < 1.0 || closing.is_some() || mark != to || reach != far;
        timer.until(now() + if busy { SECOND / 60 } else { SECOND / 20 });
    }
}

type Target = ID2D1DCRenderTarget;

#[allow(clippy::too_many_arguments)]
unsafe fn paint(c: &overlay::Canvas, t: &Target, l: &Look, seen: &Seen, (mark, reach): (f32, f32), levels: &[f32; 5], picture: Option<&[u8]>, age: f32) -> Result<()> {
    unsafe {
        t.Clear(Some(&D2D1_COLOR_F::default()));
        let brush = |c: D2D1_COLOR_F| t.CreateSolidColorBrush(&c, None);
        let plate = area(PAD, PAD, WIDE, HIGH);
        c.plate(t, l, plate)?;
        let (left, right) = (plate.left + INSET, plate.right - INSET);
        let inner = right - left;
        let line = |y: f32| -> Result<()> {
            t.FillRectangle(&area(left, y, inner, 1.0), &brush(tone(l.muted, 0.18))?);
            Ok(())
        };
        c.text(t, &seen.title, &c.big, left, plate.top + 25.0, inner - 26.0, tone(l.text, 1.0), false)?;
        c.text(t, &seen.sub, &c.small, left, plate.top + 46.0, inner, tone(l.muted, 1.0), false)?;
        let dot = D2D1_ELLIPSE { point: Vector2 { x: right - 5.0, y: plate.top + 25.0 }, radiusX: 5.0, radiusY: 5.0 };
        t.FillEllipse(&dot, &brush(tone(if seen.reel { RED } else { l.accent }, 1.0))?);

        let well = area(plate.left + 12.0, plate.top + 64.0, WIDE - 24.0, 58.0);
        c.well(t, l, well, 7.0, 1.0)?;
        let rule = area(well.left + 14.0, well.top + 10.0, WIDE - 52.0, 20.0);
        c.scale(t, l, rule, 1.0 - (seen.held / seen.most) as f32, (1.0 - reach, 1.0), &seen.marks)?;
        c.text(t, &format!("−{}", window::clock(seen.most)), &c.small, rule.left, well.bottom - 14.0, 80.0, tone(l.muted, 1.0), false)?;
        c.text(t, tr("jetzt"), &c.small, rule.right - 80.0, well.bottom - 14.0, 80.0, tone(l.muted, 1.0), true)?;

        let top = plate.top + TOP;
        let stay = (5.0 - mark).clamp(0.0, 1.0);
        if stay > 0.0 {
            c.well(t, l, area(plate.left + 12.0, top + mark * STEP + 1.5, WIDE - 24.0, STEP - 3.0), 7.0, stay)?;
        }
        for (i, (name, value, _)) in seen.lines.iter().enumerate() {
            let come = 1.0 - (1.0 - ((age - 0.05 - i as f32 * 0.028) / 0.22).clamp(0.0, 1.0)).powi(3);
            let (mid, x) = (top + (i as f32 + 0.5) * STEP, left + 4.0 + (1.0 - come) * 18.0);
            let near = (1.0 - (mark - i as f32).abs()).clamp(0.0, 1.0);
            c.text(t, name, &c.big, x, mid - 0.5, 210.0, tone(l.text.lerp_to_gamma(l.accent, near), come), false)?;
            let ink = if i == 1 && seen.reel { RED } else { l.muted.lerp_to_gamma(l.text, near) };
            c.text(t, value, &c.small, right - 154.0, mid - 0.5, 150.0, tone(ink, come), true)?;
            if ROWS[i] == Row::Mic || ROWS[i] == Row::Voice {
                for k in 0..16 {
                    let hot = levels[i] > (k as f32 + 0.5) / 16.0;
                    let ink = if hot { tone(l.accent, come) } else { tone(l.muted, 0.35 * come) };
                    t.FillRectangle(&area(right - 124.0 + k as f32 * 4.5, mid - 5.0, 1.5, 10.0), &brush(ink)?);
                }
            }
        }

        let y = top + STEP * 5.0 + 6.0;
        line(y)?;
        let frame = area(left + 4.0, y + 12.0, 124.4, 70.0);
        c.well(t, l, frame, 6.0, 1.0)?;
        if let Some(p) = picture.filter(|_| seen.last.is_some()) {
            c.image(t, p, frame, 6.0, 1.0)?;
        }
        let x = frame.right + 14.0;
        let on = seen.row == 5;
        let name = tone(l.text.lerp_to_gamma(l.accent, 1.0 - stay), 1.0);
        c.text(t, tr("Letzter Clip"), &c.big, x, frame.top + 9.0, right - x, name, false)?;
        match &seen.last {
            Some(clip) => {
                let wide = c.width(tr("Letzter Clip"), &c.big)?;
                c.text(t, &window::clock(clip.length), &c.small, x + wide + 10.0, frame.top + 10.0, 60.0, tone(l.muted, 1.0), false)?;
                c.scale(t, l, area(x + 1.0, frame.top + 21.0, right - x - 2.0, 13.0), 0.0, (0.0, 0.0), &clip.marks)?;
                let mut at = x;
                for (i, label) in [tr("Kopieren"), "Discord", tr(if seen.sure { "Sicher?" } else { "Löschen" })].into_iter().enumerate() {
                    let wide = c.width(label, &c.small)? + 18.0;
                    let hit = on && seen.pick == i;
                    c.key(t, l, area(at, frame.bottom - 28.0, wide, 27.0), label, hit, if hit && i == 2 && seen.sure { RED } else if hit { l.accent } else { l.text })?;
                    at += wide + 7.0;
                }
            }
            None => c.text(t, tr("Noch keiner"), &c.small, x, frame.top + 31.0, right - x, tone(l.muted, 1.0), false)?,
        }
        line(y + LAST)?;
        let help = [("↑ ↓", tr("wählen").to_string()), ("← →", tr("ändern").to_string()), ("Enter", "OK".to_string()), ("Esc", tr("Schließen").to_lowercase())].map(|(k, w)| (k.to_string(), w));
        c.keys(t, l, left + 4.0, plate.bottom - FOOT / 2.0 + 0.5, &help)
    }
}

pub type Menu = Mutex<Option<State>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_and_stretches() {
        let mut s = State::new(30);
        s.step(-1);
        assert_eq!(ROWS[s.row], Row::Last);
        s.step(1);
        assert_eq!(ROWS[s.row], Row::Clip);
        s.stretch(true, 45);
        assert_eq!(s.seconds, 45);
        s.stretch(true, 45);
        assert_eq!(s.seconds, 45);
        s.stretch(false, 45);
        assert_eq!(s.seconds, 30);
        for _ in 0..9 {
            s.stretch(false, 45);
        }
        assert_eq!(s.seconds, 10);
    }

    #[test]
    fn menu_draws() {
        crate::kit::sprache::start(include_str!("../assets/sprachen.txt"));
        let line = |a: &str, b: &str| (a.to_string(), b.to_string(), 0.0);
        let picture: Vec<u8> = (0..shelf::THUMB.0 * shelf::THUMB.1).flat_map(|i| [(i % shelf::THUMB.0 / 2) as u8, 90, (i / shelf::THUMB.0) as u8, 255]).collect();
        let mut seen = Seen {
            row: 0,
            lines: [line("Clip speichern", "‹  0:30  ›"), line("Mitschnitt", "Stopp  12:34"), line("Foto", "F10"), line("Mikrofon", "An"), line("Sprachchat", "Aus")],
            title: "Counter-Strike 2".into(),
            sub: "0:52 im Speicher · 1440p · 60 fps".into(),
            reel: true,
            most: 60.0,
            held: 52.0,
            seconds: 30,
            marks: vec![0.62, 0.7, 0.81],
            last: Some(Clip { length: 17.0, marks: vec![0.35, 0.5, 0.76], ..Default::default() }),
            pick: 1,
            sure: false,
        };
        let canvas = overlay::Canvas::new(1.5, SIZE).unwrap();
        for theme in ["dunkel", "hell", "nord"] {
            for (name, age, mark) in [("menue", 9.0, 0.0), ("menue-frueh", 0.14, 0.4), ("menue-clip", 9.0, 5.0), ("menue-sicher", 9.0, 5.0), ("menue-leer", 9.0, 3.0)] {
                (seen.row, seen.sure, seen.pick) = (mark as usize, name == "menue-sicher", if name == "menue-sicher" { 2 } else { 1 });
                seen.last = (name != "menue-leer").then(|| Clip { length: 17.0, marks: vec![0.35, 0.5, 0.76], ..Default::default() });
                canvas.frame(|c, t| unsafe { paint(c, t, find(theme), &seen, (mark, 0.5), &[0.0, 0.0, 0.0, 0.7, 0.0], Some(&picture), age) }).unwrap();
                overlay::tests::keep(&canvas, &format!("{theme}-{name}"));
                if let Ok(raw) = std::env::var("KECKSREPLAY_BILD") {
                    let picture = std::fs::read(raw).unwrap();
                    canvas.frame(|c, t| unsafe { paint(c, t, find(theme), &seen, (mark, 0.5), &[0.0, 0.0, 0.0, 0.7, 0.0], Some(&picture), age) }).unwrap();
                    overlay::tests::free(&canvas, &format!("frei-{theme}-{name}"));
                }
            }
        }
    }
}
