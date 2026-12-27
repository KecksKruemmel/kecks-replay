use crate::kit::sprache::{self, tr};
use crate::kit::{self, flach, stoff, *};
use crate::player::{self, Player};
use crate::settings::Settings;
use crate::shelf::{self, Clip, Job, Thumb};
use crate::{audio, cut, server, share};
use crate::kit::sprache::tf;
use eframe::egui::{self, Align2, Color32, ColorImage, CursorIcon, Painter, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const SIZE: Vec2 = vec2(1188.0, 760.0);
const WHITE: Color32 = Color32::WHITE;

struct Shot {
    out: PathBuf,
    pub(crate) page: usize,
    clicks: Vec<Pos2>,
    frame: u32,
    taken: Arc<AtomicBool>,
}

pub(crate) struct Picture {
    pub(crate) texture: Option<TextureHandle>,
    pub(crate) length: f64,
}

#[derive(Default)]
struct Sources {
    asked: bool,
    ready: bool,
    mics: Vec<(String, String)>,
    apps: Vec<String>,
}

pub struct App {
    pub(crate) settings: Settings,
    dirty: Option<Instant>,
    pub(crate) page: usize,
    pub(crate) status: Arc<Mutex<Value>>,
    focus: Arc<AtomicBool>,
    pub(crate) clips: Vec<Clip>,
    seen: u64,
    pub(crate) new_since: Option<(PathBuf, Instant)>,
    pub(crate) pictures: HashMap<PathBuf, Option<Picture>>,
    pub(crate) ask: Sender<PathBuf>,
    done: Receiver<Thumb>,
    pub(crate) filter: String,
    search: String,
    stars: HashSet<PathBuf>,
    only_stars: bool,
    rename: Option<String>,
    after: &'static str,
    pub(crate) player: Option<Player>,
    pub(crate) open: Option<PathBuf>,
    pub(crate) loaded: bool,
    pub(crate) screen: Option<TextureHandle>,
    raw: Vec<u8>,
    pub(crate) trim: (f64, f64),
    pub(crate) volume: f32,
    pub(crate) needles: [f32; 3],
    pub(crate) job: Option<Job>,
    pub(crate) note: Option<(String, Instant)>,
    delete: Option<Instant>,
    pub(crate) capture: Option<usize>,
    sources: Arc<Mutex<Sources>>,
    menu: Option<usize>,
    folder: (Sender<PathBuf>, Receiver<PathBuf>),
    shot: Option<Shot>,
}

pub fn run() -> eframe::Result {
    let shot = std::env::var("KECKSREPLAY_SHOT").ok().map(|s| {
        let mut parts = s.split(';');
        let out = PathBuf::from(parts.next().unwrap_or_default());
        let page = match parts.next() {
            Some("einstellung") => 1,
            Some(n) => n.parse().unwrap_or(0),
            None => 0,
        };
        let clicks = parts.filter_map(|c| c.split_once(',')).filter_map(|(x, y)| Some(pos2(x.parse().ok()?, y.parse().ok()?))).collect();
        Shot { out, page, clicks, frame: 0, taken: Default::default() }
    });
    let mut view = egui::ViewportBuilder::default().with_title("Kecks Replay").with_inner_size(SIZE).with_resizable(false).with_maximize_button(false).with_decorations(false);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        view = view.with_icon(icon);
    }
    if shot.is_some() {
        view = view.with_position([-20000.0, -20000.0]).with_active(false).with_taskbar(false);
    }
    let options = eframe::NativeOptions { viewport: view, centered: shot.is_none(), ..Default::default() };
    eframe::run_native("Kecks Replay", options, Box::new(move |cc| Ok(Box::new(App::new(cc, shot)))))
}

fn round_corners(cc: &eframe::CreationContext) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    if let Ok(h) = cc.window_handle()
        && let RawWindowHandle::Win32(h) = h.as_raw()
    {
        let round = DWMWCP_ROUND;
        let hwnd = windows::Win32::Foundation::HWND(h.hwnd.get() as *mut _);
        let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, size_of_val(&round) as u32) };
    }
}

pub(crate) fn wants_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut on = windows_core::BOOL(1);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), Default::default()) };
    on.as_bool()
}

pub(crate) fn send(command: &'static str) {
    std::thread::spawn(move || server::ask("POST", command));
}

pub(crate) fn clock(t: f64) -> String {
    let t = t.max(0.0) as u32;
    format!("{}:{:02}", t / 60, t % 60)
}

pub(crate) fn megabytes(b: u64) -> String {
    let mb = b as f64 / 1e6;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1000.0).replace('.', if sprache::code() == "en" { "." } else { "," }) } else { format!("{mb:.0} MB") }
}

pub(crate) fn key_name(code: u32) -> String {
    let mut s = String::new();
    for (bit, name) in [(0x2000, tr("Strg ")), (0x1000, "Alt "), (0x4000, tr("Umschalt "))] {
        if code & bit != 0 {
            s += name;
        }
    }
    match code & 0xff {
        0 => tr("keine").into(),
        v @ 0x70..=0x87 => format!("{s}F{}", v - 0x6f),
        v => format!("{s}{}", v as u8 as char),
    }
}

fn key_code(key: egui::Key, m: egui::Modifiers) -> Option<u32> {
    let mods = m.alt as u32 * 0x1000 | m.ctrl as u32 * 0x2000 | m.shift as u32 * 0x4000;
    let name = key.name();
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(mods | (0x6f + n));
    }
    let b = name.as_bytes();
    (b.len() == 1 && b[0].is_ascii_alphanumeric() && mods & 0x3000 != 0).then(|| mods | b[0].to_ascii_uppercase() as u32)
}

fn line(p: &Painter, at: Pos2, text: &str, size: f32, width: f32, color: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), if size < 14.0 { thin(size) } else { caps(size) }, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let g = p.layout_job(job);
    let w = g.size().x;
    p.galley(at, g, color);
    w
}

pub(crate) fn box_at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

impl App {
    fn new(cc: &eframe::CreationContext, shot: Option<Shot>) -> Self {
        let ctx = &cc.egui_ctx;
        let mut fonts = egui::FontDefinitions::default();
        kit::fonts(&mut fonts);
        ctx.set_fonts(fonts);
        kit::calm(!wants_motion());
        round_corners(cc);
        let settings = Settings::load();
        kit::set(&settings.theme);
        let status = Arc::new(Mutex::new(Value::Null));
        let focus = Arc::new(AtomicBool::new(true));
        let (s, f, c) = (status.clone(), focus.clone(), ctx.clone());
        let own = shot.is_none();
        std::thread::spawn(move || {
            if own && server::ask("GET", "stand").is_none()
                && let Ok(exe) = std::env::current_exe()
            {
                let _ = std::process::Command::new(exe).arg("--still").spawn();
            }
            loop {
                let answer = server::ask("GET", "stand").and_then(|t| serde_json::from_str(&t).ok());
                *s.lock().unwrap() = answer.unwrap_or(Value::Null);
                c.request_repaint();
                std::thread::sleep(Duration::from_millis(if f.load(Relaxed) { 50 } else { 500 }));
            }
        });
        let c = ctx.clone();
        let (ask, done) = shelf::thumbs(move || c.request_repaint());
        let mut app = Self {
            dirty: None,
            page: shot.as_ref().map_or(0, |s| s.page),
            status,
            focus,
            clips: Vec::new(),
            seen: 0,
            new_since: None,
            pictures: HashMap::new(),
            ask,
            done,
            filter: String::new(),
            search: String::new(),
            stars: shelf::stars(),
            only_stars: false,
            rename: None,
            after: "",
            player: Player::new().inspect_err(|e| crate::log(&format!("Player: {e}"))).ok(),
            open: None,
            loaded: false,
            screen: None,
            raw: Vec::new(),
            trim: (0.0, 0.0),
            volume: 0.8,
            needles: [0.0; 3],
            job: None,
            note: None,
            delete: None,
            capture: None,
            sources: Default::default(),
            menu: None,
            folder: channel(),
            shot,
            settings,
        };
        if let Some(p) = &app.player {
            p.volume(if app.shot.is_some() { 0.0 } else { app.volume as f64 });
        }
        app.refresh();
        if let Some(c) = app.clips.first() {
            app.load(c.path.clone(), app.shot.is_some());
        }
        app
    }

    pub(crate) fn refresh(&mut self) {
        self.clips = shelf::scan_all(&self.settings.folder, self.settings.medal);
        if !self.filter.is_empty() && !self.clips.iter().any(|c| c.game == self.filter) {
            self.filter.clear();
        }
    }

    pub(crate) fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    pub(crate) fn load(&mut self, path: PathBuf, play: bool) {
        if let Some(p) = &self.player {
            p.open(&path);
            p.play(play);
        }
        self.open = Some(path);
        self.loaded = false;
        self.delete = None;
        self.trim = (0.0, 0.0);
        self.rename = None;
    }

    pub(crate) fn eject(&mut self) {
        if let Some(p) = &self.player {
            p.close();
        }
        self.open = None;
        self.loaded = false;
    }

    pub(crate) fn changed(&mut self) {
        self.dirty = Some(Instant::now());
    }

    pub(crate) fn work(&mut self, ctx: &egui::Context) {
        self.focus.store(ctx.input(|i| i.focused) || self.shot.is_some(), Relaxed);
        if self.dirty.is_some_and(|d| d.elapsed() > Duration::from_millis(600)) {
            self.dirty = None;
            if let Err(e) = self.settings.save() {
                self.say(tf!("Einstellung nicht gespeichert: {e}"; e));
            }
            send("neu");
        } else if self.dirty.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let status = self.status.lock().unwrap().clone();
        let s = &self.settings;
        let differs = [("aktiv", s.active), ("mikro", s.mic), ("sprache", s.voice)].iter().any(|(k, v)| status[*k].as_bool().is_some_and(|a| a != *v));
        if self.dirty.is_none() && differs && let Ok(s) = Settings::read() {
            (self.settings.active, self.settings.mic, self.settings.voice) = (s.active, s.mic, s.voice);
        }
        let count = status["clips"].as_u64().unwrap_or(0);
        if count != self.seen {
            let fresh = count > self.seen && self.seen > 0 || count == 1;
            self.seen = count;
            self.refresh();
            if fresh && let Some(p) = status["clip"].as_str() {
                self.new_since = Some((p.into(), Instant::now()));
            }
        }
        for t in self.done.try_iter() {
            let texture = t.picture.map(|p| ctx.load_texture("bild", ColorImage::from_rgba_premultiplied([shelf::THUMB.0 as usize, shelf::THUMB.1 as usize], &p), TextureOptions::LINEAR));
            self.pictures.insert(t.path, Some(Picture { texture, length: t.length }));
        }
        if let Ok(p) = self.folder.1.try_recv() {
            self.settings.folder = p;
            self.changed();
            self.eject();
            self.refresh();
        }
        let result = self.job.as_ref().and_then(|j| j.result.lock().unwrap().take());
        if let Some(r) = result {
            self.job = None;
            match r {
                Ok(p) => {
                    self.refresh();
                    self.say(tr(self.after));
                    self.new_since = Some((p.clone(), Instant::now()));
                    self.load(p, true);
                }
                Err(e) => self.say(tf!("Hat nicht geklappt: {e}"; e)),
            }
        }
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(p) = &self.player
            && self.open.is_some()
        {
            if p.picture(&mut self.raw) {
                let image = ColorImage::from_rgba_premultiplied([player::SIZE.0 as usize, player::SIZE.1 as usize], &self.raw);
                match &mut self.screen {
                    Some(t) => t.set(image, TextureOptions::LINEAR),
                    None => self.screen = Some(ctx.load_texture("schirm", image, TextureOptions::LINEAR)),
                }
                if !self.loaded {
                    self.loaded = true;
                    self.trim = (0.0, p.length());
                }
            }
            if !p.failed() && (p.playing() || !self.loaded || self.shot.is_some()) {
                ctx.request_repaint_after(Duration::from_millis(8));
            } else {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        }
        let mut moving = false;
        for (i, n) in self.needles.iter_mut().enumerate() {
            let peak = status["pegel"][i].as_f64().unwrap_or(0.0) as f32;
            let want = ((20.0 * peak.max(1e-5).log10() + 50.0) / 50.0).clamp(0.0, 1.0);
            let step = ctx.input(|i| i.stable_dt).min(0.05) * if want > *n { 18.0 } else { 5.0 };
            *n += (want - *n) * step.min(1.0);
            moving |= (want - *n).abs() > 0.004;
        }
        if moving && self.focus.load(Relaxed) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    pub(crate) fn head(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let bar = ui.interact(box_at(0.0, 0.0, SIZE.x, 56.0), ui.scope_id().with("kopf"), Sense::click_and_drag());
        if bar.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        title(ui.painter(), pos2(48.0, 32.0), "Replay");
        groove(ui.painter(), pos2(0.0, 60.0), pos2(SIZE.x, 60.0));
        let mut x = 176.0;
        for (i, name) in [tr("Clips"), tr("Einstellungen")].into_iter().enumerate() {
            let width = ui.painter().layout_no_wrap(name.into(), thin(13.0), WHITE).size().x + 28.0;
            let at = box_at(x, 15.0, width, 34.0);
            x += width + 4.0;
            if tab(ui, at, name, (self.page > 0) == (i == 1)).clicked() {
                self.page = i;
                self.capture = None;
                if let Some(p) = self.player.as_ref().filter(|_| self.page > 0) {
                    p.play(false);
                }
            }
        }
        for (x, name, text) in [(1106.0, "klein", tr("Minimieren")), (1142.0, "zu", tr("Schließen"))] {
            let c = pos2(x, 32.0);
            let r = ui.interact(Rect::from_center_size(c, Vec2::splat(30.0)), ui.scope_id().with(name), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
            round_button(ui, ui.painter(), c, name, r.hovered() || r.has_focus());
            if r.clicked() {
                ctx.send_viewport_cmd(if name == "zu" { egui::ViewportCommand::Close } else { egui::ViewportCommand::Minimized(true) });
            }
        }
    }

    pub(crate) fn deck(&mut self, ui: &mut Ui) {
        let l = now();
        let rect = box_at(55.0, 83.0, 704.0, 396.0);
        let touch = ui.interact(rect, ui.scope_id().with("schirm"), Sense::click());
        let p = ui.painter().clone();
        p.rect_filled(rect, 4.0, Color32::from_rgb(9, 9, 11));
        let broken = self.player.as_ref().is_none_or(|p| p.failed());
        if self.loaded && let Some(t) = &self.screen {
            p.image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), WHITE);
        } else {
            let text = match (&self.open, broken) {
                (Some(_), true) => tr("Dieser Clip lässt sich nicht abspielen"),
                (Some(_), false) => "",
                _ if self.clips.is_empty() => tr("Noch keine Clips"),
                _ => tr("Kein Clip ausgewählt"),
            };
            spaced(&p, rect.center(), Align2::CENTER_CENTER, text, 13.0, Color32::from_gray(120));
        }
        bezel(&p, rect);
        let playing = self.playing();
        let mut toggle = self.touch(touch);

        self.caption(ui);
        let (time, length) = self.place();
        let track = box_at(90.0, 526.0, 586.0, 34.0);
        well(&p, track);
        let inner = track.shrink2(vec2(9.0, 0.0));
        let x = |t: f64| inner.left() + (if length > 0.0 { t / length } else { 0.0 }) as f32 * inner.width();
        if length > 0.0 {
            let part = Rect::from_min_max(pos2(x(self.trim.0), track.top() + 4.0), pos2(x(self.trim.1), track.bottom() - 4.0));
            p.rect_filled(part, 2.0, l.accent.gamma_multiply(0.3));
            for i in 1..(length.ceil() as i32) {
                let big = i % 5 == 0;
                let h = if big { 5.0 } else { 2.5 };
                p.line_segment([pos2(x(i as f64), track.bottom() - 2.0 - h), pos2(x(i as f64), track.bottom() - 2.0)], Stroke::new(1.0, l.text.gamma_multiply(if big { 0.35 } else { 0.18 })));
            }
            self.scrub(ui, track, inner, length);
            for t in [self.trim.0, self.trim.1] {
                p.rect_filled(Rect::from_center_size(pos2(x(t), track.center().y), vec2(4.0, 30.0)), 1.0, l.accent);
            }
            let head = x(time);
            p.line_segment([pos2(head, track.top() - 3.0), pos2(head, track.bottom() + 3.0)], Stroke::new(2.0, l.text));
        }
        spaced(&p, pos2(766.0, track.center().y), Align2::RIGHT_CENTER, &format!("{} / {}", clock(time), clock(length)), 11.5, l.text.gamma_multiply(0.85));

        let has = self.loaded && self.job.is_none();
        let cut_wanted = has && (self.trim.0 > 0.05 || self.trim.1 < length - 0.05);
        let sure = self.sure();
        let names = [if playing { tr("Pause") } else { tr("Abspielen") }, tr("Anfang"), tr("Ende"), tr("Schneiden"), tr("Hochformat"), "Discord", tr("Kopieren"), tr("Ordner"), if sure { tr("Sicher?") } else { tr("Löschen") }];
        let wide = names.map(|n| p.layout_no_wrap(n.into(), thin(12.0), WHITE).size().x);
        let spare = ((718.0 - 7.0 * 6.0 - wide[1..].iter().sum::<f32>()) / 16.0).clamp(6.0, 14.0);
        let mut left = 48.0;
        let mut right = 766.0 - wide[4..].iter().map(|w| w + 2.0 * spare + 6.0).sum::<f32>() + 6.0;
        for (i, name) in names.into_iter().enumerate() {
            let usable = [self.loaded, has, has, cut_wanted, has, has, self.open.is_some(), true, has][i];
            let hit = if i == 0 {
                let sign = if playing { "pause" } else { "spielen" };
                let r = ui.add_enabled_ui(usable, |ui| key(ui, box_at(48.0, 526.0, 34.0, 34.0), "abspielen", false, |p, r, c| flach::icon(p, sign, r.center(), c))).inner;
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                r.on_hover_text(name).clicked()
            } else {
                let at = if i < 4 { &mut left } else { &mut right };
                let r = box_at(*at, 572.0, wide[i] + 2.0 * spare, 34.0);
                *at = r.right() + 6.0;
                ui.add_enabled_ui(usable, |ui| if i == 8 && !sure { tab(ui, r, name, false) } else { key_text(ui, r, name, sure && i == 8) }.clicked()).inner
            };
            if !hit {
                continue;
            }
            toggle |= self.act(ui.ctx(), i, time, length);
        }
        if sure {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        self.play_keys(ui, toggle);
    }

    pub(crate) fn scrub(&mut self, ui: &Ui, track: Rect, inner: Rect, length: f64) {
        let x = |t: f64| inner.left() + (t / length) as f32 * inner.width();
        let slide = ui.interact(track.expand2(vec2(4.0, 6.0)), ui.scope_id().with("leiste"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
        if let Some(at) = slide.interact_pointer_pos().filter(|_| slide.is_pointer_button_down_on() || slide.clicked()) {
            let t = ((at.x - inner.left()) / inner.width()).clamp(0.0, 1.0) as f64 * length;
            let id = ui.scope_id().with("griff");
            if slide.drag_started() || ui.input(|i| i.pointer.any_pressed()) {
                let grab = if (at.x - x(self.trim.0)).abs() < 9.0 {
                    1
                } else if (at.x - x(self.trim.1)).abs() < 9.0 {
                    2
                } else {
                    0
                };
                ui.data_mut(|d| d.insert_temp::<i32>(id, grab));
            }
            match ui.data(|d| d.get_temp::<i32>(id)).unwrap_or(0) {
                1 => self.trim.0 = t.min(self.trim.1 - 1.0).max(0.0),
                2 => self.trim.1 = t.max(self.trim.0 + 1.0).min(length),
                _ => {}
            }
            if let Some(p) = &self.player {
                p.seek(t);
            }
        }
    }

    pub(crate) fn act(&mut self, ctx: &egui::Context, i: usize, time: f64, length: f64) -> bool {
        let sure = self.sure();
        let ctx = ctx.clone();
        let path = self.open.clone();
        match (i, path) {
            (0, _) => return true,
            (1, _) => self.trim.0 = time.min(self.trim.1 - 1.0).max(0.0),
            (2, _) => self.trim.1 = time.max(self.trim.0 + 1.0).min(length),
            (3, Some(path)) => {
                let (a, b) = self.trim;
                self.after = "Fertig, der neue Clip ist da";
                self.job = Some(Job::start(tr("Schneidet"), move || ctx.request_repaint(), move |_| cut::trim(&path, a, b)));
            }
            (4, Some(path)) => {
                let (a, b) = self.trim;
                self.after = "Fertig, der neue Clip ist da";
                self.job = Some(Job::start(tr("Hochformat"), move || ctx.request_repaint(), move |n| cut::tall(&path, a, b, n)));
            }
            (5, Some(path)) => {
                let (a, b) = self.trim;
                self.after = "Kopiert, in Discord mit Strg+V einfügen";
                self.job = Some(Job::start("Discord", move || ctx.request_repaint(), move |n| cut::small(&path, a, b, n).and_then(|p| share::copy(&p).map(|_| p))));
            }
            (6, Some(path)) => match share::copy(&path) {
                Ok(()) => self.say(tr("Clip kopiert")),
                Err(e) => self.say(tf!("Hat nicht geklappt: {e}"; e)),
            },
            (7, Some(path)) => {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
            }
            (7, None) => send("ordner"),
            (8, Some(_)) if !sure => self.delete = Some(Instant::now()),
            (8, Some(path)) => {
                self.delete = None;
                self.let_go(&path);
                let gone = shelf::recycle(&path);
                self.refresh();
                if gone {
                    self.say(tr("Liegt im Papierkorb"));
                } else if !shelf::free(&path) {
                    self.say(tr("Ließ sich nicht löschen, der Clip wird noch benutzt"));
                }
            }
            _ => {}
        }
        false
    }

    fn let_go(&mut self, path: &std::path::Path) {
        self.eject();
        for _ in 0..12 {
            if shelf::free(path) {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn caption(&mut self, ui: &mut Ui) {
        let Some(clip) = self.open.as_ref().and_then(|o| self.clips.iter().find(|c| c.path == *o)).cloned() else { return };
        let l = now();
        let star = self.stars.contains(&clip.path);
        let r = box_at(46.0, 494.0, 22.0, 22.0);
        let hit = ui.interact(r, ui.scope_id().with("stern"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, star, tr("Favorit")));
        draw_star(ui.painter(), r.center(), 7.5, if star { l.accent } else { l.muted.lerp_to_gamma(l.text, f32::from(hit.hovered() || hit.has_focus())) }, star);
        if hit.on_hover_text(tr("Favorit")).clicked() {
            if !self.stars.remove(&clip.path) {
                self.stars.insert(clip.path.clone());
            }
            self.save_stars();
        }
        let field = box_at(74.0, 493.0, 420.0, 24.0);
        if let Some(text) = &mut self.rename {
            well(ui.painter(), field);
            let edit = egui::TextEdit::singleline(text).font(caps(12.5)).text_color(l.text).frame(egui::Frame::NONE).char_limit(80).hint_text(tr("Name für den Clip"));
            let answer = ui.put(field.shrink2(vec2(10.0, 3.0)), edit);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.rename = None;
            } else if answer.lost_focus() {
                let name = self.rename.take().unwrap_or_default();
                if name.trim() != clip.label {
                    self.give_name(&clip, &name);
                }
            } else if !answer.has_focus() {
                answer.request_focus();
            }
            return;
        }
        let name = if clip.label.is_empty() { &clip.game } else { &clip.label };
        let mut facts = vec![clip.date.clone(), megabytes(clip.size)];
        if !clip.label.is_empty() {
            facts.insert(0, clip.game.clone());
        }
        facts.retain(|f| !f.is_empty());
        ui.painter().text(pos2(766.0, field.center().y), Align2::RIGHT_CENTER, facts.join(", "), thin(12.5), l.muted);
        let hit = ui.interact(field, ui.scope_id().with("name"), Sense::click()).on_hover_cursor(CursorIcon::Text);
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {name}", tr("Umbenennen"))));
        line(ui.painter(), field.min + vec2(0.0, 1.0), name, 16.0, field.width(), l.text);
        if hit.on_hover_text(tr("Umbenennen")).clicked() && self.job.is_none() {
            self.rename = Some(clip.label.clone());
        }
    }

    fn save_stars(&mut self) {
        if let Err(e) = shelf::keep_stars(&self.stars) {
            self.say(tf!("Hat nicht geklappt: {e}"; e));
        }
    }

    fn give_name(&mut self, clip: &Clip, name: &str) {
        self.let_go(&clip.path);
        let path = match shelf::rename(clip, name) {
            Ok(new) => {
                if self.stars.remove(&clip.path) {
                    self.stars.insert(new.clone());
                    self.save_stars();
                }
                new
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.say(tr("Diesen Namen gibt es schon"));
                clip.path.clone()
            }
            Err(e) => {
                self.say(tf!("Hat nicht geklappt: {e}"; e));
                clip.path.clone()
            }
        };
        self.refresh();
        self.load(path, false);
    }

    pub(crate) fn sure(&self) -> bool {
        self.delete.is_some_and(|d| d.elapsed() < Duration::from_secs(3))
    }

    pub(crate) fn play_keys(&mut self, ui: &Ui, mut toggle: bool) {
        let playing = self.playing();
        let (time, length) = self.place();
        if self.loaded && ui.memory(|m| m.focused().is_none()) {
            let (space, step) = ui.input(|i| (i.key_pressed(egui::Key::Space), i.num_presses(egui::Key::ArrowRight) as f64 - i.num_presses(egui::Key::ArrowLeft) as f64));
            toggle |= space;
            if step != 0.0 && let Some(p) = &self.player {
                p.seek(time + step);
            }
        }
        if toggle && let Some(p) = &self.player {
            if !playing && time >= length - 0.1 {
                p.seek(0.0);
            }
            p.play(!playing);
        }
    }

    pub(crate) fn playing(&self) -> bool {
        self.loaded && self.player.as_ref().is_some_and(|p| p.playing())
    }

    pub(crate) fn place(&self) -> (f64, f64) {
        self.player.as_ref().filter(|_| self.loaded).map_or((0.0, 0.0), |p| (p.time(), p.length()))
    }

    pub(crate) fn touch(&mut self, touch: egui::Response) -> bool {
        let mut toggle = touch.clicked() && self.loaded;
        if touch.double_clicked() && let Some(path) = &self.open {
            let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
            if let Some(p) = &self.player {
                p.play(false);
            }
            toggle = false;
        }
        if self.loaded {
            touch.on_hover_text(tr("Klick: Pause, Doppelklick: groß öffnen"));
        }
        toggle
    }

    pub(crate) fn state(&self, ctx: &egui::Context, status: &Value) -> String {
        let recording = status["aufnahme"].as_bool().unwrap_or(false);
        let trouble = status["fehler"].as_str().unwrap_or("");
        if let Some(j) = &self.job {
            match j.progress.load(Relaxed) {
                0 => format!("{} …", j.name),
                n => format!("{} {n} %", j.name),
            }
        } else if let Some((t, _)) = self.note.as_ref().filter(|n| n.1.elapsed() < Duration::from_secs(5)) {
            ctx.request_repaint_after(Duration::from_millis(500));
            t.clone()
        } else if status.is_null() {
            tr("Motor startet").into()
        } else if !trouble.is_empty() {
            trouble.into()
        } else if recording {
            tf!("Nimmt auf: {}", status["spiel"].as_str().unwrap_or(""))
        } else if self.settings.active {
            tr("Wartet auf ein Spiel").into()
        } else {
            tr("Aufnahme ist aus").into()
        }
    }

    pub(crate) fn catch_key(&mut self, ui: &Ui) {
        if let Some(slot) = self.capture {
            let pressed = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, m)) = pressed {
                if key == egui::Key::Escape {
                    self.capture = None;
                } else if let Some(code) = key_code(key, m) {
                    let old = self.settings.keys();
                    if let Some(other) = old.iter().position(|k| *k == code) {
                        *self.settings.key_mut(other) = old[slot];
                    }
                    *self.settings.key_mut(slot) = code;
                    self.capture = None;
                    self.changed();
                } else {
                    self.say(tr("Nimm eine F-Taste oder etwas mit Strg oder Alt"));
                }
            }
        }
    }

    pub(crate) fn choose_folder(&self, ctx: &egui::Context) {
        let (tx, ctx) = (self.folder.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(p) = pick_folder() {
                let _ = tx.send(p);
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn games(&self, status: &Value) -> Vec<(String, bool)> {
        let mut list: Vec<(String, bool)> = Vec::new();
        let now_exe = status["exe"].as_str().unwrap_or("").to_string();
        let recent = status["zuletzt"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(str::to_string);
        let mine = [now_exe].into_iter().filter(|e| !e.is_empty()).chain(self.settings.extra_games.iter().cloned()).map(|e| (e, true));
        for (e, on) in mine.chain(self.settings.ignored.iter().cloned().map(|e| (e, false))).chain(recent.map(|e| (e, false))) {
            if !list.iter().any(|o| o.0 == e) {
                list.push((e, on));
            }
        }
        list
    }

    pub(crate) fn flip_game(&mut self, exe: &String, on: bool) {
        let s = &mut self.settings;
        let (from, to) = if on { (&mut s.extra_games, &mut s.ignored) } else { (&mut s.ignored, &mut s.extra_games) };
        let known = from.iter().any(|e| e == exe);
        from.retain(|e| e != exe);
        if !known {
            to.push(exe.clone());
        }
        self.changed();
    }

    pub(crate) fn speak(&mut self, i: usize) {
        self.settings.language = sprache::LANGS[i].0.into();
        sprache::set(&self.settings.language);
        self.changed();
    }

    pub(crate) fn tongue(&self) -> usize {
        sprache::LANGS.iter().position(|l| l.0 == self.settings.language).unwrap_or(0)
    }

    pub(crate) fn shelf(&mut self, ui: &mut Ui) {
        let l = now();
        let mut games: Vec<&str> = self.clips.iter().map(|c| c.game.as_str()).collect();
        games.sort();
        games.dedup();
        let shown: Vec<Clip> = self.clips.iter()
            .filter(|c| self.filter.is_empty() || c.game == self.filter)
            .filter(|c| !self.only_stars || self.stars.contains(&c.path))
            .filter(|c| {
                let all = format!("{} {} {}", c.game, c.label, c.date).to_lowercase();
                self.search.to_lowercase().split_whitespace().all(|w| all.contains(w))
            })
            .cloned()
            .collect();
        let name = if self.filter.is_empty() { tr("Alle Spiele").to_string() } else { self.filter.clone() };
        let next = games.iter().position(|g| *g == self.filter).map_or(0, |i| i + 1);
        let next = games.get(next).map(|g| g.to_string()).unwrap_or_default();
        let r = box_at(794.0, 76.0, 118.0, 32.0);
        let hit = key(ui, r, "filter", !self.filter.is_empty(), |p, r, c| {
            let p = p.with_clip_rect(r.shrink(6.0));
            spaced(&p, r.center(), Align2::CENTER_CENTER, &name, 10.0, c);
        });
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        if hit.on_hover_text(tr("Nach Spiel filtern")).clicked() {
            self.filter = next;
        }
        let field = box_at(918.0, 76.0, 184.0, 32.0);
        well(ui.painter(), field);
        let edit = egui::TextEdit::singleline(&mut self.search).font(caps(11.5)).text_color(l.text).frame(egui::Frame::NONE).char_limit(60).hint_text(tr("Suchen"));
        ui.put(field.shrink2(vec2(10.0, 6.0)), edit);
        let only = self.only_stars;
        let hit = key(ui, box_at(1108.0, 76.0, 32.0, 32.0), "sterne", only, |p, r, c| draw_star(p, r.center(), 7.0, c, only));
        hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, only, tr("Nur Favoriten")));
        if hit.on_hover_text(tr("Nur Favoriten")).clicked() {
            self.only_stars = !only;
        }
        let size: u64 = shown.iter().map(|c| c.size).sum();
        spaced(ui.painter(), pos2(1138.0, 128.0), Align2::RIGHT_CENTER, &tf!(if shown.len() == 1 { "{} Clip, {}" } else { "{} Clips, {}" }, shown.len(), megabytes(size)), 9.5, l.text.gamma_multiply(0.8));

        let area = box_at(788.0, 118.0, 358.0, 494.0);
        let today = shelf::day(0);
        let yesterday = shelf::day(1);
        let mut rows: Vec<(f32, Option<String>, Option<&Clip>)> = Vec::new();
        let (mut y, mut last) = (0.0, String::new());
        for clip in &shown {
            let day = clip.date.split(' ').next().unwrap_or_default().to_string();
            if day != last || rows.is_empty() {
                let name = if day.is_empty() { tr("ohne Datum").to_string() } else if day == today { tr("Heute").into() } else if day == yesterday { tr("Gestern").into() } else { day.clone() };
                rows.push((y, Some(name), None));
                y += 28.0;
                last = day;
            }
            rows.push((y, None, Some(clip)));
            y += 70.0;
        }
        let mut pick = None;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
        child.spacing_mut().scroll = egui::style::ScrollStyle::thin();
        egui::ScrollArea::vertical().id_salt("regal").auto_shrink([false, false]).max_height(area.height()).show(&mut child, |ui| {
            let origin = ui.min_rect().min;
            ui.allocate_space(vec2(340.0, y));
            let visible = ui.clip_rect().expand(40.0);
            for (y, name, clip) in &rows {
                if let Some(name) = name {
                    ui.painter().text(origin + vec2(6.0, y + 14.0), Align2::LEFT_CENTER, name, thin(12.5), l.muted);
                }
                let Some(clip) = clip else { continue };
                let mut r = Rect::from_min_size(origin + vec2(0.0, *y), vec2(344.0, 68.0));
                if !visible.intersects(r) {
                    continue;
                }
                let age = self.new_since.as_ref().filter(|n| n.0 == clip.path).map_or(9.0, |n| n.1.elapsed().as_secs_f32());
                if age < 0.45 && !is_calm() {
                    let t = 1.0 - age / 0.45;
                    r = r.translate(vec2(0.0, -70.0 * t * t * t));
                    ui.ctx().request_repaint();
                }
                let resp = ui.interact(r, ui.scope_id().with(&clip.path), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {} {}", clip.game, clip.date, clip.label)));
                let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || resp.has_focus(), if is_calm() { 0.0 } else { 0.12 });
                let p = ui.painter();
                if self.open.as_ref() == Some(&clip.path) {
                    p.add(stoff::pressed(r, 7.0, l.key));
                } else {
                    p.rect_filled(r, 7.0, l.text.gamma_multiply(0.05 * hover));
                }
                let face = Rect::from_min_size(r.min + vec2(6.0, 5.0), vec2(103.0, 58.0));
                p.rect_filled(face, 3.0, l.well);
                if !self.pictures.contains_key(&clip.path) {
                    self.pictures.insert(clip.path.clone(), None);
                    let _ = self.ask.send(clip.path.clone());
                }
                let picture = self.pictures.get(&clip.path).and_then(|p| p.as_ref());
                if let Some(t) = picture.and_then(|p| p.texture.as_ref()) {
                    p.image(t.id(), face, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), WHITE);
                }
                let length = picture.filter(|p| p.length > 0.0).map(|p| clock(p.length));
                let star = self.stars.contains(&clip.path);
                if star {
                    draw_star(p, r.right_center() - vec2(16.0, 0.0), 6.0, l.accent, true);
                }
                let room = if star { 194.0 } else { 218.0 };
                let title = if clip.label.is_empty() { &clip.game } else { &clip.label };
                let time = clip.date.split(' ').nth(1).unwrap_or_default().to_string();
                let game = if clip.label.is_empty() { String::new() } else { clip.game.clone() };
                let facts = [game, time, length.unwrap_or_default()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ");
                line(p, r.min + vec2(121.0, 15.0), title, 13.5, room, l.text);
                line(p, r.min + vec2(121.0, 35.0), &facts, 12.5, room, l.muted);
                if resp.clicked() {
                    pick = Some(clip.path.clone());
                }
            }
        });
        if shown.is_empty() {
            let text = if !self.clips.is_empty() { tr("Nichts gefunden").to_string() } else if self.settings.hotkey & 0xff == 0 { tr("Drück beim Spielen auf CLIP").to_string() } else { tf!("Drück beim Spielen {}", key_name(self.settings.hotkey)) };
            spaced(ui.painter(), area.center(), Align2::CENTER_CENTER, &text, 12.0, l.muted);
        }
        if let Some(p) = pick {
            self.load(p, true);
        }
    }

    pub(crate) fn panel(&mut self, ui: &mut Ui) {
        let l = now();
        let foot = Rect::from_min_max(pos2(0.0, 626.0), SIZE.to_pos2());
        let p = ui.painter().clone();
        p.rect_filled(foot, 0.0, l.key.lerp_to_gamma(l.plate, 0.5));
        groove(&p, foot.left_top(), foot.right_top());
        let status = self.status.lock().unwrap().clone();
        let recording = status["aufnahme"].as_bool().unwrap_or(false);
        let text = self.state(ui.ctx(), &status);
        let red = Color32::from_rgb(255, 62, 40);
        let mut soft = false;
        let mut seconds = self.settings.seconds as f32;
        let knob = dial(ui, pos2(90.0, 693.0), tr("Länge"), &mut seconds, 10.0..=300.0, 5.0, false);
        if knob.changed() {
            self.settings.seconds = seconds.round() as u32;
            soft = true;
        }
        knob.on_hover_text(tr("Länge"));
        let length = if self.settings.seconds < 60 { format!("{} s", self.settings.seconds) } else { clock(self.settings.seconds as f64) };
        p.text(pos2(90.0, 698.0), Align2::CENTER_CENTER, length, thin(12.0), l.text);
        let held = status["vorrat"].as_f64().unwrap_or(0.0);
        line(&p, pos2(148.0, 673.0), &format!("{} {}", clock(held.round()), tr("Im Speicher")), 14.0, 206.0, l.text);
        line(&p, pos2(148.0, 696.0), &text, 12.5, 206.0, l.muted);
        let reel = status["mitschnitt"].as_f64();
        let name = reel.map_or(tr("Mitschnitt").to_string(), |t| format!("{}  {}", tr("Stopp"), clock(t)));
        ui.add_enabled_ui(recording, |ui| {
            let r = key(ui, box_at(366.0, 659.0, 108.0, 32.0), "mitschnitt", reel.is_some(), |p, r, c| {
                spaced(p, r.center(), Align2::CENTER_CENTER, &name, 10.5, if reel.is_some() { red } else { c });
            });
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, reel.is_some(), &name));
            if r.on_hover_text(tr("Schreibt ganze Runden mit, bis du stoppst")).clicked() {
                send("mitschnitt");
            }
            if key_text(ui, box_at(366.0, 697.0, 108.0, 32.0), tr("Foto"), false).clicked() {
                send("foto");
            }
        });

        let voice = self.voice_name();
        let s = &mut self.settings;
        for (i, (name, on)) in [(tr("Spiel"), None), (tr("Mikro"), Some(&mut s.mic)), (voice.as_str(), Some(&mut s.voice))].into_iter().enumerate() {
            let x = 498.0 + i as f32 * 134.0;
            line(&p, pos2(x, 670.0), name, 12.5, 66.0, l.muted);
            if let Some(on) = on {
                soft |= switch(ui, box_at(x + 70.0, 667.0, 40.0, 22.0), on, name);
            }
            meter(&p, box_at(x, 700.0, 110.0, 11.0), self.needles[i], l.accent);
        }
        for (i, (on, name)) in [(&mut s.active, tr("Aufnahme")), (&mut s.auto_kills, "Auto-Clip")].into_iter().enumerate() {
            let y = 667.0 + i as f32 * 30.0;
            soft |= switch(ui, box_at(904.0, y, 40.0, 22.0), on, name);
            line(&p, pos2(952.0, y + 3.0), name, 12.5, 72.0, l.text);
        }
        if soft {
            self.changed();
        }

        let r = ui.interact(box_at(1030.0, 664.0, 110.0, 58.0), ui.scope_id().with("clip"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Clip speichern")));
        let saving = status["speichert"].as_bool().unwrap_or(false);
        let hover = ui.ctx().animate_bool_with_time(r.id.with("h"), r.hovered() || r.has_focus(), pace(0.12));
        p.add(key_tinted(r.rect, saving || r.is_pointer_button_down_on(), l.accent.lerp_to_gamma(WHITE, 0.1 * hover)));
        if r.has_focus() {
            p.rect_stroke(r.rect.expand(3.0), 9.0, Stroke::new(1.5, l.text), egui::StrokeKind::Outside);
        }
        let ink = on_accent();
        let hotkey = if self.settings.hotkey & 0xff == 0 { String::new() } else { key_name(self.settings.hotkey) };
        let long = hotkey.chars().count() > 3;
        let word = if long || hotkey.is_empty() { "Clip".to_string() } else { format!("Clip  {hotkey}") };
        p.text(r.rect.center() - vec2(0.0, if long { 9.0 } else { 0.0 }), Align2::CENTER_CENTER, word, caps(16.0), ink);
        if long {
            p.text(r.rect.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, hotkey, thin(11.5), ink);
        }
        if r.clicked() {
            send("clip");
            if !recording {
                self.say(tr("Gerade läuft kein Spiel, es gibt nichts zu speichern"));
            }
        }
    }

    pub(crate) fn choices(&mut self, ui: &mut Ui, at: Pos2, width: f32, title: &str, now_at: usize, names: &[&str]) -> Option<usize> {
        let l = now();
        spaced(ui.painter(), at + vec2(0.0, 15.0), Align2::LEFT_CENTER, title, 11.5, l.text.gamma_multiply(0.9));
        let w = (width - 162.0) / names.len() as f32;
        let mut hit = None;
        for (i, name) in names.iter().enumerate() {
            let r = Rect::from_min_size(at + vec2(162.0 + i as f32 * w, 0.0), vec2(w - 7.0, 30.0));
            if ui.push_id(title, |ui| key_text(ui, r, name, i == now_at).clicked()).inner {
                hit = Some(i);
            }
        }
        hit.filter(|i| *i != now_at)
    }

    fn voice_name(&self) -> String {
        if self.settings.voice_app.is_empty() { "Discord".into() } else { app_name(&self.settings.voice_app).chars().take(10).collect() }
    }

    fn look_for_sources(&mut self, ctx: &egui::Context) {
        self.sources.lock().unwrap().asked = true;
        let (sources, ctx) = (self.sources.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mics = audio::microphones().unwrap_or_default();
            let mut apps = audio::speakers().unwrap_or_default();
            apps.retain(|a| !a.starts_with("kecks"));
            *sources.lock().unwrap() = Sources { asked: true, ready: true, mics, apps };
            ctx.request_repaint();
        });
    }

    fn source(&mut self, ui: &mut Ui, at: Pos2, width: f32, slot: usize) {
        let l = now();
        let title = [tr("Mikrofon"), tr("Sprachchat")][slot];
        let chosen = [&self.settings.mic_device, &self.settings.voice_app][slot].clone();
        let mut list = vec![(String::new(), [tr("Standard von Windows"), tr("Automatisch (Discord, TeamSpeak)")][slot].to_string())];
        let ready = {
            let s = self.sources.lock().unwrap();
            if slot == 0 { list.extend(s.mics.iter().cloned()) } else { list.extend(s.apps.iter().map(|a| (a.clone(), app_name(a)))) }
            s.ready
        };
        if !list.iter().any(|e| e.0 == chosen) {
            let name = if slot == 1 { app_name(&chosen) } else { tr(if ready { "Nicht angeschlossen" } else { "Sucht" }).into() };
            list.insert(1, (chosen.clone(), name));
        }
        let name = list.iter().find(|e| e.0 == chosen).map(|e| e.1.clone()).unwrap_or_default();
        spaced(ui.painter(), at + vec2(0.0, 15.0), Align2::LEFT_CENTER, title, 11.5, l.text.gamma_multiply(0.9));
        let r = Rect::from_min_size(at + vec2(162.0, 0.0), vec2(width - 169.0, 30.0));
        let open = self.menu == Some(slot);
        let hit = key(ui, r, ("quelle", slot), open, |p, r, c| {
            line(p, r.left_center() + vec2(12.0, -8.0), &name, 11.5, r.width() - 40.0, c);
            flach::icon(p, "unten", r.right_center() - vec2(16.0, 0.0), c);
        });
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{title}: {name}")));
        if hit.clicked() {
            self.menu = if open { None } else { Some(slot) };
            self.look_for_sources(ui.ctx());
            return;
        }
        if !open {
            return;
        }
        let size = vec2(r.width(), list.len().min(9) as f32 * 32.0 + 8.0);
        let sheet = Rect::from_min_size(r.left_top() - vec2(0.0, size.y + 6.0), size);
        let mut pick = None;
        egui::Area::new(egui::Id::unique(("quellen", slot))).order(egui::Order::Foreground).fixed_pos(sheet.min).show(ui.ctx(), |ui| {
            ui.allocate_space(size);
            ui.painter().rect_filled(sheet.translate(vec2(0.0, 4.0)).expand(3.0), 12.0, Color32::from_black_alpha(70));
            ui.painter().rect(sheet, 10.0, l.plate, Stroke::new(1.0, l.muted.gamma_multiply(0.45)), egui::StrokeKind::Inside);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sheet.shrink(4.0)));
            child.spacing_mut().scroll = egui::style::ScrollStyle::thin();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut child, |ui| {
                let origin = ui.min_rect().min;
                ui.allocate_space(vec2(size.x - 20.0, list.len() as f32 * 32.0));
                for (i, (value, name)) in list.iter().enumerate() {
                    let r = Rect::from_min_size(origin + vec2(1.0, 1.0 + i as f32 * 32.0), vec2(size.x - 18.0, 30.0));
                    let on = *value == chosen;
                    let hit = key(ui, r, ("eintrag", i), on, |p, r, c| {
                        line(p, r.left_center() + vec2(12.0, -8.0), name, 11.5, r.width() - 24.0, c);
                    });
                    hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
                    if hit.clicked() {
                        pick = Some(value.clone());
                    }
                }
            });
        });
        let away = ui.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !sheet.contains(p) && !r.contains(p)));
        if let Some(value) = pick {
            if value != chosen {
                *[&mut self.settings.mic_device, &mut self.settings.voice_app][slot] = value;
                self.changed();
            }
            self.menu = None;
        } else if away {
            self.menu = None;
        }
    }

    pub(crate) fn options(&mut self, ui: &mut Ui) {
        let l = now();
        let p = ui.painter().clone();
        let (x, w) = (48.0, 520.0);
        heading(&p, pos2(x + w / 2.0, 92.0), w, tr("Bild"));
        let heights = [720, 1080, 1440, 2160];
        let at = heights.iter().position(|h| *h == self.settings.height).unwrap_or(9);
        if let Some(i) = self.choices(ui, pos2(x, 110.0), w, tr("Auflösung"), at, &["720p", "1080p", "1440p", "4K"]) {
            self.settings.height = heights[i];
            self.changed();
        }
        let rates = [30, 60, 120];
        let at = rates.iter().position(|h| *h == self.settings.fps).unwrap_or(9);
        if let Some(i) = self.choices(ui, pos2(x, 147.0), w, tr("Bilder je Sekunde"), at, &["30", "60", "120"]) {
            self.settings.fps = rates[i];
            self.changed();
        }
        let codecs = ["hevc", "av1", "h264"];
        let at = codecs.iter().position(|h| *h == self.settings.codec).unwrap_or(9);
        if let Some(i) = self.choices(ui, pos2(x, 184.0), w, tr("Format"), at, &["HEVC", "AV1", "H.264"]) {
            self.settings.codec = codecs[i].into();
            self.changed();
        }
        spaced(&p, pos2(x, 236.0), Align2::LEFT_CENTER, tr("Qualität"), 11.5, l.text.gamma_multiply(0.9));
        let mut mbit = self.settings.mbit as f32;
        if flach::slider(ui, pos2(x + 170.0, 236.0), 250.0, tr("Qualität"), &mut mbit, 8.0..=80.0, 2.0).changed() {
            self.settings.mbit = mbit.round() as u32;
            self.changed();
        }
        p.text(pos2(x + w - 7.0, 236.0), Align2::RIGHT_CENTER, format!("{} Mbit", self.settings.mbit), thin(13.0), l.text);
        if let Some(i) = self.choices(ui, pos2(x, 258.0), w, tr("Wasserzeichen"), !self.settings.mark as usize, &[tr("An"), tr("Aus")]) {
            self.settings.mark = i == 0;
            self.changed();
        }
        heading(&p, pos2(x + w / 2.0, 312.0), w, "Auto-Clip");
        if let Some(i) = self.choices(ui, pos2(x, 330.0), w, tr("CS2 ab Kills"), self.settings.min_kills as usize - 1, &["1", "2", "3", "4", "5"]) {
            self.settings.min_kills = i as u32 + 1;
            self.changed();
        }
        if let Some(i) = self.choices(ui, pos2(x, 367.0), w, tr("Wenn ich laut werde"), !self.settings.auto_loud as usize, &[tr("An"), tr("Aus")]) {
            self.settings.auto_loud = i == 0;
            self.changed();
        }
        if let Some(i) = self.choices(ui, pos2(x, 404.0), w, tr("Ton beim Speichern"), !self.settings.sound as usize, &[tr("An"), tr("Aus")]) {
            self.settings.sound = i == 0;
            self.changed();
        }
        let sides = ["links", "rechts", "aus"];
        let at = sides.iter().position(|o| *o == self.settings.overlay).unwrap_or(1);
        if let Some(i) = self.choices(ui, pos2(x, 441.0), w, tr("Overlay im Spiel"), at, &[tr("Links"), tr("Rechts"), tr("Aus")]) {
            self.settings.overlay = sides[i].into();
            if self.settings.save().is_ok() {
                self.dirty = None;
                std::thread::spawn(|| {
                    server::ask("POST", "neu");
                    server::ask("POST", "overlay");
                });
            } else {
                self.changed();
            }
        }
        heading(&p, pos2(x + w / 2.0, 495.0), w, tr("Taste und Ordner"));
        for (i, name) in ["Clip", tr("Menü"), tr("Mitschnitt"), tr("Foto")].into_iter().enumerate() {
            let on = self.capture == Some(i);
            let text = format!("{name}  {}", if on { "…".into() } else { key_name(self.settings.keys()[i]) });
            let r = box_at(x + i as f32 * 130.0, 513.0, 123.0, 30.0);
            let hit = key(ui, r, ("taste", i), on, |p, r, c| {
                spaced(&p.with_clip_rect(r.shrink(4.0)), r.center(), Align2::CENTER_CENTER, &text, 10.5, c);
            });
            hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &text));
            if hit.on_hover_text(tr("Anklicken, dann die neue Taste drücken")).clicked() {
                self.capture = if on { None } else { Some(i) };
            }
        }
        self.catch_key(ui);
        spaced(&p, pos2(x, 565.0), Align2::LEFT_CENTER, tr("Clips liegen in"), 11.5, l.text.gamma_multiply(0.9));
        let r = box_at(x + 162.0, 550.0, 244.0, 30.0);
        well(&p, r);
        line(&p, r.min + vec2(10.0, 6.5), &self.settings.folder.display().to_string(), 11.5, r.width() - 20.0, l.text);
        if key_text(ui, box_at(x + 420.0, 550.0, 93.0, 30.0), tr("Ändern"), false).clicked() {
            self.choose_folder(ui.ctx());
        }

        if let Some(i) = self.choices(ui, pos2(x, 587.0), w, tr("Sprache"), self.tongue(), &["Auto", "DE", "EN", "FR", "ES", "PL", "TR"]) {
            self.speak(i);
        }
        if shelf::medal_folder().is_some()
            && let Some(i) = self.choices(ui, pos2(x, 624.0), w, tr("Clips von Medal"), !self.settings.medal as usize, &[tr("Zeigen"), tr("Verstecken")])
        {
            self.settings.medal = i == 0;
            self.changed();
            self.refresh();
        }

        let (x, w) = (620.0, 520.0);
        heading(&p, pos2(x + w / 2.0, 92.0), w, tr("Aussehen"));
        for (i, look) in PLAIN.iter().enumerate() {
            let r = box_at(x + (i % 4) as f32 * 131.0, 124.0 + (i / 4) as f32 * 46.0, 125.0, 35.0);
            let on = look.id == self.settings.theme;
            if flach::chip(ui, r, look, on).clicked() {
                self.settings.theme = look.id.into();
                kit::set(look.id);
                self.changed();
            }
        }
        heading(&p, pos2(x + w / 2.0, 276.0), w, tr("Spiele"));
        let status = self.status.lock().unwrap().clone();
        p.text(pos2(x, 298.0), Align2::LEFT_TOP, tr("Fehlt ein Spiel? Starte es kurz und klick es hier an."), thin(12.5), l.muted);
        let list = self.games(&status);
        if list.is_empty() {
            p.text(pos2(x + w / 2.0, 385.0), Align2::CENTER_CENTER, tr("Noch kein Programm gesehen"), thin(12.5), l.muted);
        }
        for (i, (exe, on)) in list.iter().take(9).enumerate() {
            let r = box_at(x + (i % 3) as f32 * 176.0, 334.0 + (i / 3) as f32 * 36.0, 168.0, 31.0);
            let hit = key(ui, r, ("spiel", exe), *on, |p, r, c| {
                line(p, r.left_center() + vec2(12.0, -8.0), exe.trim_end_matches(".exe"), 12.0, r.width() - 24.0, c);
            });
            hit.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, *on, exe));
            if hit.clicked() {
                self.flip_game(exe, *on);
            }
        }
        heading(&p, pos2(x + w / 2.0, 462.0), w, tr("Tonquellen"));
        if !self.sources.lock().unwrap().asked {
            self.look_for_sources(ui.ctx());
        }
        self.source(ui, pos2(x, 480.0), w, 0);
        self.source(ui, pos2(x, 517.0), w, 1);
        spaced(&p, pos2(1140.0, 730.0), Align2::RIGHT_CENTER, "Kecks_Krümmel", 9.0, l.text.gamma_multiply(0.45));
    }

    pub(crate) fn picture(&mut self, ctx: &egui::Context) {
        let ready = self.pictures.values().all(|p| p.is_some()) && (self.loaded || self.open.is_none());
        let Some(shot) = &mut self.shot else { return };
        if shot.taken.load(Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        shot.frame += 1;
        if (shot.frame > 90 + shot.clicks.len() as u32 * 40 && ready && self.job.is_none() || shot.frame > 3000) && shot.frame < 10_000 {
            shot.frame = 10_000;
            let (out, taken) = (shot.out.clone(), shot.taken.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let _ = save_png(&out, img.width() as u32, img.height() as u32, img.as_raw());
                taken.store(true, Relaxed);
            })));
        }
        ctx.request_repaint_after(Duration::from_millis(10));
    }
}

fn app_name(exe: &str) -> String {
    let stem = exe.trim_end_matches(".exe");
    stem.chars().next().map_or(String::new(), |c| c.to_uppercase().chain(stem.chars().skip(1)).collect())
}

pub(crate) fn save_png(out: &std::path::Path, w: u32, h: u32, data: &[u8]) -> Result<(), png::EncodingError> {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out)?), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_compression(png::Compression::Fast);
    e.write_header()?.write_image_data(data)
}

fn switch(ui: &Ui, rect: Rect, on: &mut bool, name: &str) -> bool {
    let r = ui.interact(rect.expand(5.0), ui.scope_id().with(("schalter", name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if r.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(r.id, *on, pace(0.12));
    stoff::toggle(ui.painter(), rect, t, f32::from(r.hovered()));
    if r.has_focus() {
        ui.painter().rect_stroke(rect.expand(3.0), 7.0, Stroke::new(1.0, now().accent), egui::StrokeKind::Outside);
    }
    let state = *on;
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, state, name));
    r.clicked()
}

fn draw_star(p: &Painter, c: Pos2, size: f32, color: Color32, full: bool) {
    let point = |i: usize, by: f32| {
        let a = i as f32 * std::f32::consts::PI / 5.0 - std::f32::consts::FRAC_PI_2;
        c + vec2(a.cos(), a.sin()) * by
    };
    let edge: Vec<Pos2> = (0..10).map(|i| point(i, if i % 2 == 0 { size } else { size * 0.45 })).collect();
    if full {
        for i in (0..10).step_by(2) {
            p.add(egui::Shape::convex_polygon(vec![edge[(i + 9) % 10], edge[i], edge[i + 1]], color, Stroke::NONE));
        }
        p.add(egui::Shape::convex_polygon((0..5).map(|i| edge[i * 2 + 1]).collect(), color, Stroke::NONE));
    }
    p.add(egui::Shape::closed_line(edge, Stroke::new(1.3, color)));
}

fn pick_folder() -> Option<PathBuf> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::*;
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        d.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        d.Show(None).ok()?;
        let name = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.work(&ctx);
        let all = Rect::from_min_size(Pos2::ZERO, SIZE);
        plate(ui.painter(), all);
        self.head(ui);
        if self.page > 0 {
            self.options(ui);
            let text = self.state(&ctx, &self.status.lock().unwrap().clone());
            line(ui.painter(), pos2(48.0, 722.0), &text, 12.5, 700.0, now().muted);
        } else {
            self.deck(ui);
            self.shelf(ui);
            self.panel(ui);
        }
        self.picture(&ctx);
    }

    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        let Some(shot) = &self.shot else { return };
        let Some(step) = shot.frame.checked_sub(60) else { return };
        if let Some(&pos) = shot.clicks.get(step as usize / 40)
            && step % 40 < 3
        {
            raw.events.push(egui::Event::PointerMoved(pos));
            if step % 40 > 0 {
                raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: step % 40 == 1, modifiers: Default::default() });
            }
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if self.dirty.is_some() && self.settings.save().is_ok() {
            server::ask("POST", "neu");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let none = egui::Modifiers::NONE;
        assert_eq!(key_code(egui::Key::F8, none), Some(0x77));
        assert_eq!(key_name(0x77), "F8");
        assert_eq!(key_code(egui::Key::K, none), None);
        let code = key_code(egui::Key::K, egui::Modifiers { ctrl: true, alt: true, ..none }).unwrap();
        assert_eq!((code, key_name(code)), (0x304b, "Strg Alt K".into()));
        assert_eq!(clock(75.4), "1:15");
    }
}
