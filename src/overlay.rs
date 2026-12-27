use crate::engine::Shared;
use crate::kit::sprache::{tf, tr};
use crate::kit::{Look, find};
use crate::log;
use crate::ring::SECOND;
use crate::shelf::THUMB;
use crate::video::Timer;
use eframe::egui::Color32;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

pub(crate) const PAD: f32 = 16.0;
const BIG: (f32, f32) = (420.0, 104.0);
const WELL: (f32, f32) = (153.0, 86.0);
const SLIM: f32 = 60.0;
const TWO_LINES: f32 = 76.0;
const INDENT: f32 = 60.0;
const FULL: (f32, f32) = (BIG.0 + 2.0 * PAD, BIG.1 + 2.0 * PAD);
const EDGE: f32 = 6.0;
const IN: f32 = 0.34;
const OUT: f32 = 0.22;
pub(crate) const RED: Color32 = Color32::from_rgb(0xf0, 0x4a, 0x38);

#[derive(Clone, Default)]
pub struct Clip {
    pub path: PathBuf,
    pub what: String,
    pub length: f64,
    pub marks: Vec<f32>,
}

#[derive(Clone)]
pub enum Note {
    Ready(String),
    Saving(String),
    Saved(Clip),
    Kills(u32),
    Photo(String, Vec<u8>),
    Shrinking(Arc<AtomicU32>),
    Failed(String),
    Reel(String),
    Info(String, String),
}

struct Card {
    note: Note,
    keys: [String; 4],
    seconds: u32,
    left: bool,
    look: &'static Look,
    hwnd: isize,
    before: u32,
}

struct Pose {
    age: f32,
    size: (f32, f32),
    goal: (f32, f32),
    swap: f32,
    fade: f32,
}

impl Card {
    fn words(&self) -> (String, String) {
        match &self.note {
            Note::Ready(game) => (game.clone(), tr("Wird aufgenommen").into()),
            Note::Saving(game) => (tr("Speichert").into(), game.clone()),
            Note::Saved(c) => (tr("Clip gespeichert").into(), format!("{} · {}", c.what, crate::window::clock(c.length))),
            Note::Kills(5..) => ("Ace".into(), tr("Clip wird gesichert").into()),
            Note::Kills(1) => ("Kill".into(), tr("Clip wird gesichert").into()),
            Note::Kills(n) => (format!("{n} Kills"), tr("Clip wird gesichert").into()),
            Note::Photo(game, _) => (tr("Foto gespeichert").into(), game.clone()),
            Note::Shrinking(done) => ("Discord".into(), format!("{} · {} %", tr("Clip wird verkleinert"), done.load(Relaxed).min(100))),
            Note::Failed(text) => (tr("Kein Clip").into(), text.clone()),
            Note::Reel(game) => (tr("Mitschnitt läuft").into(), game.clone()),
            Note::Info(head, sub) => (head.clone(), sub.clone()),
        }
    }

    fn keys(&self) -> Vec<(String, String)> {
        let list = match &self.note {
            Note::Ready(_) => [(0, tf!("letzte {} s", self.seconds)), (1, tr("Menü").into())],
            Note::Reel(_) => [(2, tr("Stopp").into()), (1, tr("Menü").into())],
            _ => return Vec::new(),
        };
        list.into_iter().filter(|(i, _)| !self.keys[*i].is_empty()).map(|(i, what)| (self.keys[i].clone(), what)).collect()
    }

    fn pictured(&self) -> bool {
        matches!(self.note, Note::Saved(..) | Note::Photo(..))
    }

    fn size(&self, c: &Canvas) -> Result<(f32, f32)> {
        if self.pictured() {
            return Ok(BIG);
        }
        let (head, sub) = self.words();
        let keys = self.keys();
        let low = if keys.is_empty() { c.width(&sub, &c.small)? } else { c.keys_width(&keys)? };
        let spare = if matches!(self.note, Note::Shrinking(_)) { 38.0 } else { 22.0 };
        let wide = INDENT + c.width(&head, &c.big)?.max(low) + spare;
        Ok((wide.clamp(190.0, BIG.0), if keys.is_empty() && wide > BIG.0 { TWO_LINES } else { SLIM }))
    }

    fn life(&self) -> f32 {
        match self.note {
            Note::Ready(_) | Note::Saved(..) => 4.5,
            Note::Saving(_) => 45.0,
            Note::Shrinking(_) => 600.0,
            Note::Reel(_) | Note::Kills(_) | Note::Photo(..) => 3.6,
            Note::Info(..) => 2.8,
            Note::Failed(_) => 5.0,
        }
    }
}

pub fn show(shared: &Shared, note: Note) {
    let s = shared.settings.read().unwrap();
    if s.overlay == "aus" {
        return;
    }
    let keys = s.keys().map(|k| if k & 0xff == 0 { String::new() } else { crate::window::key_name(k) });
    let card = Card { note, keys, seconds: s.seconds, left: s.overlay == "links", look: find(&s.theme), hwnd: shared.game.lock().unwrap().as_ref().map_or(0, |g| g.hwnd), before: 0 };
    drop(s);
    static ASK: OnceLock<Mutex<Sender<Card>>> = OnceLock::new();
    let ask = ASK.get_or_init(|| {
        let (ask, cards) = channel();
        std::thread::spawn(move || run(&cards));
        Mutex::new(ask)
    });
    let _ = ask.lock().unwrap().send(card);
}

fn run(cards: &Receiver<Card>) {
    let mut told = false;
    while let Ok(card) = cards.recv() {
        if let Err(e) = play(card, cards)
            && !told
        {
            log(&format!("Overlay: {e}"));
            told = true;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Place {
    x: i32,
    y: i32,
    scale: f32,
    left: bool,
    screen: (i32, i32),
}

fn place(card: &Card) -> Place {
    Place::of(card.hwnd, card.left, FULL)
}

impl Place {
    pub(crate) fn of(hwnd: isize, left: bool, full: (f32, f32)) -> Place {
    unsafe {
        let hwnd = if hwnd != 0 { HWND(hwnd as *mut _) } else { GetForegroundWindow() };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
        let r = info.rcMonitor;
        let scale = (dpi as f32 / 96.0).max((r.bottom - r.top) as f32 / 1080.0).clamp(1.0, 3.0);
        let (wide, gap) = ((full.0 * scale).ceil() as i32, (8.0 * scale) as i32);
        Place { x: if left { r.left + gap } else { r.right - gap - wide }, y: r.top + ((r.bottom - r.top) as f32 * 0.32) as i32, scale, left, screen: (r.top, r.bottom) }
    }
    }

    pub(crate) fn middle(&mut self, high: f32) {
        self.y = (self.screen.0 + self.screen.1 - (high * self.scale) as i32) / 2;
    }
}

pub(crate) struct Stage {
    hwnd: HWND,
    pub(crate) canvas: Canvas,
    place: Place,
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

impl Stage {
    pub(crate) fn new(place: Place, size: (f32, f32)) -> Result<Self> {
        static CLASS: OnceLock<()> = OnceLock::new();
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            CLASS.get_or_init(|| {
                RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("KecksReplayOverlay"), hInstance: module, ..Default::default() });
            });
            let canvas = Canvas::new(place.scale, size)?;
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(style, w!("KecksReplayOverlay"), w!("Kecks Replay Overlay"), WS_POPUP, place.x, place.y, canvas.wide, canvas.high, None, None, Some(module), None)?;
            if crate::video::SCREEN.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            Ok(Self { hwnd, canvas, place })
        }
    }

    pub(crate) fn present(&self, shown: f32) -> Result<()> {
        let slide = if crate::kit::is_calm() { 0.0 } else { (1.0 - shown) * 44.0 * self.place.scale };
        let at = POINT { x: self.place.x + if self.place.left { -slide } else { slide } as i32, y: self.place.y };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: (shown.clamp(0.0, 1.0) * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let size = SIZE { cx: self.canvas.wide, cy: self.canvas.high };
        unsafe {
            UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(self.canvas.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)?;
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

type Picture = Receiver<(Vec<u8>, f64)>;

pub(crate) fn preview(path: PathBuf) -> Picture {
    let (give, got) = channel();
    std::thread::spawn(move || {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        use windows::Win32::System::Threading::*;
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Ok(found) = crate::player::thumbnail(&path, THUMB) {
            let _ = give.send(found);
        }
    });
    got
}

fn picture(card: &Card) -> Option<Picture> {
    match &card.note {
        Note::Saved(clip) => Some(preview(clip.path.clone())),
        Note::Photo(_, pixels) => {
            let (give, got) = channel();
            let _ = give.send((pixels.clone(), 0.0));
            Some(got)
        }
        _ => None,
    }
}

pub(crate) fn shrink(raw: &[u8], (wide, high): (u32, u32)) -> Vec<u8> {
    let by = (wide as f32 / THUMB.0 as f32).min(high as f32 / THUMB.1 as f32);
    let (left, top) = ((wide as f32 - by * THUMB.0 as f32) / 2.0, (high as f32 - by * THUMB.1 as f32) / 2.0);
    let mut out = Vec::with_capacity((THUMB.0 * THUMB.1 * 4) as usize);
    for y in 0..THUMB.1 {
        for x in 0..THUMB.0 {
            let mut sum = [0u32; 3];
            for i in 0..16 {
                let px = (left + (x as f32 + (i % 4) as f32 / 4.0 + 0.125) * by).clamp(0.0, wide as f32 - 1.0) as usize;
                let py = (top + (y as f32 + (i / 4) as f32 / 4.0 + 0.125) * by).clamp(0.0, high as f32 - 1.0) as usize;
                let at = (py * wide as usize + px) * 4;
                sum.iter_mut().zip(&raw[at..at + 3]).for_each(|(s, v)| *s += *v as u32);
            }
            out.extend(sum.map(|s| (s / 16) as u8).into_iter().chain([255]));
        }
    }
    out
}

pub(crate) fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

fn play(mut card: Card, cards: &Receiver<Card>) -> Result<()> {
    let mut stage = Stage::new(place(&card), FULL)?;
    let timer = Timer::new()?;
    let (opened, mut born) = (Instant::now(), Instant::now());
    let (mut wanted, mut pixels, mut arrived) = (picture(&card), None, Instant::now());
    let mut closing: Option<Instant> = None;
    let mut goal = card.size(&stage.canvas)?;
    let (mut size, mut swapped, mut last) = (goal, None::<Instant>, Instant::now());
    loop {
        pump();
        match wanted.as_ref().map(|w| w.try_recv()) {
            Some(Ok((p, _))) => (pixels, wanted, arrived) = (Some(p), None, Instant::now()),
            Some(Err(TryRecvError::Disconnected)) => wanted = None,
            _ => {}
        }
        let age = born.elapsed().as_secs_f32();
        if closing.is_none() && age > card.life() {
            closing = Some(Instant::now());
        }
        let out = closing.map_or(0.0, |c| c.elapsed().as_secs_f32() / OUT);
        if out >= 1.0 {
            return Ok(());
        }
        let open = (opened.elapsed().as_secs_f32() / IN).min(1.0);
        let shown = (1.0 - (1.0 - open).powi(4)) * (1.0 - out * out);
        let fade = if pixels.is_some() { (arrived.elapsed().as_secs_f32() / 0.25).min(1.0) } else { 0.0 };
        let calm = crate::kit::is_calm();
        let step = 1.0 - (-last.elapsed().as_secs_f32().min(0.05) * 17.0).exp();
        last = Instant::now();
        size = if calm || (goal.0 - size.0).abs() + (goal.1 - size.1).abs() < 0.4 { goal } else { (size.0 + (goal.0 - size.0) * step, size.1 + (goal.1 - size.1) * step) };
        let swap = if calm { 1.0 } else { swapped.map_or(1.0, |s| (s.elapsed().as_secs_f32() / 0.22).min(1.0)) };
        stage.canvas.draw(&card, &Pose { age, size, goal, swap, fade }, pixels.as_deref())?;
        stage.present(shown)?;
        let busy = open < 1.0 || closing.is_some() || age < 1.1 || size != goal || swap < 1.0 || wanted.is_some() || fade > 0.0 && fade < 1.0 || matches!(card.note, Note::Saving(_) | Note::Shrinking(_)) && !calm;
        let next = if busy {
            timer.until(crate::now() + SECOND / 60);
            cards.try_recv().ok()
        } else {
            match cards.recv_timeout(Duration::from_millis(100)) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        if let Some(mut c) = next {
            match (&card.note, &c.note) {
                (Note::Kills(old), Note::Kills(new)) => c.before = if new > old { *old } else { 0 },
                _ => swapped = Some(Instant::now()),
            }
            card = c;
            (born, closing, pixels, wanted) = (Instant::now(), None, None, picture(&card));
            let to = place(&card);
            if to != stage.place {
                stage = Stage::new(to, FULL)?;
            }
            goal = card.size(&stage.canvas)?;
        }
    }
}

pub(crate) struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    #[cfg(test)]
    bits: *const u8,
    wide: i32,
    high: i32,
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    round: ID2D1StrokeStyle,
    write: IDWriteFactory,
    wrap: IDWriteTextFormat,
    pub(crate) big: IDWriteTextFormat,
    pub(crate) small: IDWriteTextFormat,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub(crate) fn tone(c: Color32, alpha: f32) -> D2D1_COLOR_F {
    let [r, g, b, _] = c.to_array().map(|v| v as f32 / 255.0);
    D2D1_COLOR_F { r, g, b, a: alpha }
}

pub(crate) fn area(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

pub(crate) fn soft(rect: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius }
}

pub(crate) fn grown(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: r.left - by, top: r.top - by, right: r.right + by, bottom: r.bottom + by }
}

impl Canvas {
    pub(crate) fn new(scale: f32, full: (f32, f32)) -> Result<Self> {
        unsafe {
            let (wide, high) = ((full.0 * scale).ceil() as i32, (full.1 * scale).ceil() as i32);
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: format, dpiX: 96.0 * scale, dpiY: 96.0 * scale, ..Default::default() })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let round = factory.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() }, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = |weight, size| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(w!("Segoe UI Variable Text"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("de-de"))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &write.CreateEllipsisTrimmingSign(&f)?)?;
                Ok(f)
            };
            let (big, small) = (font(DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.5)?, font(DWRITE_FONT_WEIGHT_NORMAL, 12.5)?);
            let wrap = font(DWRITE_FONT_WEIGHT_NORMAL, 12.5)?;
            wrap.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: wide, biHeight: -high, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).inspect_err(|_| {
                let _ = DeleteDC(dc);
            })?;
            let before = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                before,
                #[cfg(test)]
                bits: bits as *const u8,
                wide,
                high,
                factory,
                target,
                round,
                write,
                wrap,
                big,
                small,
            })
        }
    }

    fn arc(&self, c: Vector2, r: f32, from: f32, sweep: f32) -> Result<ID2D1PathGeometry> {
        unsafe {
            let on = |a: f32| Vector2 { x: c.x + r * a.cos(), y: c.y + r * a.sin() };
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(on(from), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT { point: on(from + sweep), size: D2D_SIZE_F { width: r, height: r }, rotationAngle: 0.0, sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: if sweep > std::f32::consts::PI { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL } });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            Ok(path)
        }
    }

    fn draw(&self, card: &Card, pose: &Pose, pixels: Option<&[u8]>) -> Result<()> {
        self.frame(|_, t| unsafe { self.paint(t, card, pose, pixels) })
    }

    fn rewind(&self, t: &ID2D1DCRenderTarget, c: Vector2, r: f32, tip: f32, sweep: f32, thick: f32, ink: &ID2D1SolidColorBrush) -> Result<()> {
        unsafe {
            let on = |a: f32, r: f32| Vector2 { x: c.x + r * a.cos(), y: c.y + r * a.sin() };
            let from = tip + 0.7;
            t.DrawGeometry(&self.arc(c, r, from, sweep)?, ink, thick, &self.round);
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(on(from, r * 0.68), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(on(from, r * 1.32));
            sink.AddLine(on(tip, r * 0.98));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            t.FillGeometry(&path, ink, None);
            Ok(())
        }
    }

    unsafe fn gleam(&self, t: &ID2D1DCRenderTarget, l: &Look, plate: D2D_RECT_F, part: f32) -> Result<()> {
        if part <= 0.0 || part >= 1.0 {
            return Ok(());
        }
        unsafe {
            let x = plate.left - 60.0 + (plate.right - plate.left + 120.0) * part;
            let stops = [(0.0, 0.0), (0.5, if l.dark { 0.20 } else { 0.75 }), (1.0, 0.0)].map(|(position, a)| D2D1_GRADIENT_STOP { position, color: tone(Color32::WHITE, a) });
            let stops = t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let light = t.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { x: x - 45.0, y: plate.top }, endPoint: Vector2 { x: x + 45.0, y: plate.top + 26.0 } }, None, &stops)?;
            t.FillRoundedRectangle(&soft(plate, 10.0), &light);
            Ok(())
        }
    }

    pub(crate) fn frame(&self, paint: impl FnOnce(&Self, &ID2D1DCRenderTarget) -> Result<()>) -> Result<()> {
        unsafe {
            let t = &self.target;
            t.BindDC(self.dc, &RECT { left: 0, top: 0, right: self.wide, bottom: self.high })?;
            t.BeginDraw();
            let done = paint(self, t);
            t.EndDraw(None, None)?;
            let _ = GdiFlush();
            done
        }
    }

    pub(crate) unsafe fn plate(&self, t: &ID2D1DCRenderTarget, l: &Look, plate: D2D_RECT_F) -> Result<()> {
        unsafe {
            let brush = |c: D2D1_COLOR_F| t.CreateSolidColorBrush(&c, None);
            for i in 1..=7 {
                let mut r = grown(plate, i as f32 * 1.7);
                (r.top, r.bottom) = (r.top + 2.5, r.bottom + 2.5);
                t.FillRoundedRectangle(&soft(r, 10.0 + i as f32 * 1.7), &brush(tone(Color32::BLACK, 0.05))?);
            }
            let stops = [(0.0, l.key.lerp_to_gamma(Color32::WHITE, if l.dark { 0.07 } else { 0.0 })), (1.0, l.plate)].map(|(position, c)| D2D1_GRADIENT_STOP { position, color: tone(c, 0.97) });
            let stops = t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let metal = t.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { x: 0.0, y: plate.top }, endPoint: Vector2 { x: 0.0, y: plate.bottom } }, None, &stops)?;
            t.FillRoundedRectangle(&soft(plate, 10.0), &metal);
            let light = if l.dark { [tone(Color32::WHITE, 0.42), tone(Color32::WHITE, 0.12)] } else { [tone(Color32::BLACK, 0.10), tone(Color32::BLACK, 0.24)] };
            let stops = t.CreateGradientStopCollection(&[D2D1_GRADIENT_STOP { position: 0.0, color: light[0] }, D2D1_GRADIENT_STOP { position: 1.0, color: light[1] }], D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let rim = t.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: Vector2 { x: 0.0, y: plate.top }, endPoint: Vector2 { x: 0.0, y: plate.top + 60.0 } }, None, &stops)?;
            t.DrawRoundedRectangle(&soft(grown(plate, -0.5), 9.5), &rim, 1.0, None);
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn text(&self, t: &ID2D1DCRenderTarget, text: &str, font: &IDWriteTextFormat, x: f32, mid: f32, wide: f32, c: D2D1_COLOR_F, right: bool) -> Result<()> {
        unsafe {
            let text: Vec<u16> = text.encode_utf16().collect();
            font.SetTextAlignment(if right { DWRITE_TEXT_ALIGNMENT_TRAILING } else { DWRITE_TEXT_ALIGNMENT_LEADING })?;
            font.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            t.DrawText(&text, font, &area(x, mid - 14.0, wide, 28.0), &t.CreateSolidColorBrush(&c, None)?, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            Ok(())
        }
    }

    pub(crate) fn width(&self, text: &str, font: &IDWriteTextFormat) -> Result<f32> {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            font.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            self.write.CreateTextLayout(&text, font, 2000.0, 100.0)?.GetMetrics(&mut m)?;
        }
        Ok(m.width.ceil())
    }

    pub(crate) unsafe fn well(&self, t: &ID2D1DCRenderTarget, l: &Look, r: D2D_RECT_F, radius: f32, alpha: f32) -> Result<()> {
        unsafe {
            let brush = |c: D2D1_COLOR_F| t.CreateSolidColorBrush(&c, None);
            let mut low = r;
            (low.top, low.bottom) = (r.top + 1.0, r.bottom + 1.0);
            t.FillRoundedRectangle(&soft(low, radius), &brush(tone(Color32::WHITE, alpha * if l.dark { 0.13 } else { 0.9 }))?);
            t.FillRoundedRectangle(&soft(r, radius), &brush(tone(l.well, alpha))?);
            t.DrawRoundedRectangle(&soft(grown(r, -0.5), radius - 0.5), &brush(tone(Color32::BLACK, alpha * if l.dark { 0.45 } else { 0.14 }))?, 1.0, None);
            Ok(())
        }
    }

    pub(crate) unsafe fn key(&self, t: &ID2D1DCRenderTarget, l: &Look, r: D2D_RECT_F, label: &str, on: bool, ink: Color32) -> Result<()> {
        unsafe {
            if on {
                self.well(t, l, r, 6.0, 1.0)?;
            } else {
                let face = if l.dark { l.key.lerp_to_gamma(Color32::WHITE, 0.12) } else { Color32::WHITE };
                t.FillRoundedRectangle(&soft(r, 6.0), &t.CreateSolidColorBrush(&tone(face, 1.0), None)?);
                t.DrawRoundedRectangle(&soft(grown(r, -0.5), 5.5), &t.CreateSolidColorBrush(&tone(if l.dark { Color32::WHITE } else { Color32::BLACK }, 0.18), None)?, 1.0, None);
            }
            let wide = self.width(label, &self.small)?;
            self.text(t, label, &self.small, (r.left + r.right - wide) / 2.0, (r.top + r.bottom) / 2.0 - 0.5, wide + 4.0, tone(ink, 1.0), false)
        }
    }

    pub(crate) unsafe fn keys(&self, t: &ID2D1DCRenderTarget, l: &Look, mut x: f32, mid: f32, list: &[(String, String)]) -> Result<()> {
        unsafe {
            for (key, what) in list {
                let wide = self.width(key, &self.small)?.max(10.0) + 12.0;
                self.key(t, l, area(x, mid - 10.0, wide, 20.0), key, false, l.text)?;
                x += wide + 6.0;
                if !what.is_empty() {
                    let wide = self.width(what, &self.small)?;
                    self.text(t, what, &self.small, x, mid - 0.5, wide + 4.0, tone(l.muted, 1.0), false)?;
                    x += wide + 14.0;
                }
            }
            Ok(())
        }
    }

    fn keys_width(&self, list: &[(String, String)]) -> Result<f32> {
        let mut wide = 0.0;
        for (key, what) in list {
            wide += self.width(key, &self.small)?.max(10.0) + 18.0 + self.width(what, &self.small)? + 14.0;
        }
        Ok(wide - 14.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn scale(&self, t: &ID2D1DCRenderTarget, l: &Look, r: D2D_RECT_F, from: f32, lit: (f32, f32), marks: &[f32]) -> Result<()> {
        unsafe {
            let brush = |c: D2D1_COLOR_F| t.CreateSolidColorBrush(&c, None);
            let (hot, calm, gone, kill) = (brush(tone(l.accent, 1.0))?, brush(tone(l.muted, 0.45))?, brush(tone(l.muted, 0.16))?, brush(tone(l.text, 1.0))?);
            let (wide, high) = (r.right - r.left, r.bottom - r.top);
            let n = ((wide / 30.0).round() as i32 * 5).max(5);
            for i in 0..=n {
                let part = i as f32 / n as f32;
                let tall = high * if i % 5 == 0 { 0.8 } else { 0.45 };
                let ink = if lit.1 > lit.0 && part > lit.0 - 0.001 && part < lit.1 + 0.001 { &hot } else if part < from - 0.001 { &gone } else { &calm };
                t.FillRectangle(&area(r.left + part * wide - 0.75, r.bottom - tall, 1.5, tall), ink);
            }
            for m in marks {
                let x = r.left + m.clamp(0.0, 1.0) * wide;
                t.FillRoundedRectangle(&soft(area(x - 1.75, r.top - 1.0, 3.5, high + 1.0), 1.75), &kill);
            }
            Ok(())
        }
    }

    pub(crate) unsafe fn image(&self, t: &ID2D1DCRenderTarget, pixels: &[u8], r: D2D_RECT_F, radius: f32, opacity: f32) -> Result<()> {
        if pixels.len() != (THUMB.0 * THUMB.1 * 4) as usize {
            return Ok(());
        }
        unsafe {
            let bgra: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
            let image = t.CreateBitmap(D2D_SIZE_U { width: THUMB.0, height: THUMB.1 }, Some(bgra.as_ptr() as *const _), THUMB.0 * 4, &D2D1_BITMAP_PROPERTIES { pixelFormat: format, dpiX: 96.0, dpiY: 96.0 })?;
            let how = D2D1_BRUSH_PROPERTIES { opacity, transform: Matrix3x2 { m11: (r.right - r.left) / THUMB.0 as f32, m22: (r.bottom - r.top) / THUMB.1 as f32, m31: r.left, m32: r.top, ..Default::default() } };
            t.FillRoundedRectangle(&soft(r, radius), &t.CreateBitmapBrush(&image, None, Some(&how))?);
            Ok(())
        }
    }

    unsafe fn paint(&self, t: &ID2D1DCRenderTarget, card: &Card, pose: &Pose, pixels: Option<&[u8]>) -> Result<()> {
        unsafe {
            t.Clear(Some(&D2D1_COLOR_F::default()));
            let (wide, high) = pose.size;
            let plate = area(if card.left { PAD } else { PAD + BIG.0 - wide }, PAD, wide, high);
            self.plate(t, card.look, plate)?;
            let age = if crate::kit::is_calm() { 9.0 } else { pose.age };
            if matches!(card.note, Note::Kills(5..)) {
                self.gleam(t, card.look, plate, (age - 0.45) / 0.6)?;
            }
            let layer = pose.swap < 1.0 || pose.size != pose.goal;
            if layer {
                t.PushLayer(&D2D1_LAYER_PARAMETERS { contentBounds: plate, maskTransform: Matrix3x2::identity(), opacity: pose.swap, ..Default::default() }, None);
            }
            let done = self.inside(t, card, area(plate.left, plate.top, pose.goal.0, pose.goal.1), age, pixels, pose.fade);
            if layer {
                t.PopLayer();
            }
            done
        }
    }

    unsafe fn inside(&self, t: &ID2D1DCRenderTarget, card: &Card, plate: D2D_RECT_F, age: f32, pixels: Option<&[u8]>, fade: f32) -> Result<()> {
        unsafe {
            let l = card.look;
            let accent = match card.note {
                Note::Failed(_) => Color32::from_rgb(0xe8, 0x5d, 0x5d),
                Note::Reel(_) => RED,
                _ => l.accent,
            };
            let (head, sub) = card.words();
            if !card.pictured() {
                self.sign(t, card, accent, l, Vector2 { x: plate.left + 31.0, y: (plate.top + plate.bottom) / 2.0 }, 13.0, age)?;
                let x = plate.left + INDENT;
                let wide = plate.right - 14.0 - x;
                let ink = if matches!(card.note, Note::Kills(5..)) { accent } else { l.text };
                self.text(t, &head, &self.big, x, plate.top + 20.0, wide, tone(ink, 1.0), false)?;
                let keys = card.keys();
                if !keys.is_empty() {
                    return self.keys(t, l, x, plate.top + 42.0, &keys);
                }
                if plate.bottom - plate.top < TWO_LINES {
                    return self.text(t, &sub, &self.small, x, plate.top + 40.0, wide, tone(l.muted, 1.0), false);
                }
                let sub: Vec<u16> = sub.encode_utf16().collect();
                t.DrawText(&sub, &self.wrap, &area(x, plate.top + 32.0, wide, 36.0), &t.CreateSolidColorBrush(&tone(l.muted, 1.0), None)?, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                return Ok(());
            }

            let well = area(plate.left + 9.0, plate.top + 9.0, WELL.0, WELL.1);
            self.well(t, l, well, EDGE, 1.0)?;
            if fade < 1.0 || pixels.is_none() {
                self.sign(t, card, accent, l, Vector2 { x: (well.left + well.right) / 2.0, y: (well.top + well.bottom) / 2.0 }, 17.0, age)?;
            }
            if let Some(p) = pixels {
                self.image(t, p, well, EDGE, fade)?;
                t.DrawRoundedRectangle(&soft(grown(well, -0.5), EDGE - 0.5), &t.CreateSolidColorBrush(&tone(Color32::BLACK, 0.5 * fade), None)?, 1.0, None);
            }
            let x = well.right + 16.0;
            let wide = plate.right - 18.0 - x;
            let Note::Saved(clip) = &card.note else {
                self.text(t, &head, &self.big, x, plate.top + 41.0, wide, tone(l.text, 1.0), false)?;
                return self.text(t, &sub, &self.small, x, plate.top + 63.0, wide, tone(l.muted, 1.0), false);
            };
            self.text(t, &head, &self.big, x, plate.top + 24.0, wide, tone(l.text, 1.0), false)?;
            self.text(t, &sub, &self.small, x, plate.top + 46.0, wide, tone(l.muted, 1.0), false)?;
            let far = 1.0 - (1.0 - ((age - 0.10) / 0.60).clamp(0.0, 1.0)).powi(3);
            let marks: Vec<f32> = clip.marks.iter().copied().filter(|m| *m <= far).collect();
            self.scale(t, l, area(x + 1.0, plate.bottom - 34.0, wide - 2.0, 18.0), 0.0, (0.0, far), &marks)
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn sign(&self, t: &ID2D1DCRenderTarget, card: &Card, accent: Color32, l: &Look, c: Vector2, r: f32, age: f32) -> Result<()> {
        use std::f32::consts::TAU;
        unsafe {
            let ink = t.CreateSolidColorBrush(&tone(accent, 1.0), None)?;
            let faint = t.CreateSolidColorBrush(&tone(l.muted, 0.28), None)?;
            let ring = D2D1_ELLIPSE { point: c, radiusX: r, radiusY: r };
            let thick = r / 6.0;
            let at = |x: f32, y: f32| Vector2 { x: c.x + x * r, y: c.y + y * r };
            let line = |a: Vector2, b: Vector2, part: f32| {
                if part > 0.0 {
                    let end = Vector2 { x: a.x + (b.x - a.x) * part.min(1.0), y: a.y + (b.y - a.y) * part.min(1.0) };
                    t.DrawLine(a, end, &ink, thick * 1.1, &self.round);
                }
            };
            match card.note {
                Note::Kills(n) => {
                    let had = card.before.min(4);
                    for i in 0..4 {
                        let x = (i as f32 - 1.5) * 0.62;
                        let (a, b) = (at(x, -0.85), at(x, 0.85));
                        t.DrawLine(a, b, &faint, thick * 1.3, &self.round);
                        if i < had {
                            line(a, b, 1.0);
                        } else if i < n {
                            line(a, b, (age - 0.10 - (i - had) as f32 * 0.07) / 0.12);
                        }
                    }
                    if n > 4 {
                        let part = if card.before > 4 { 1.0 } else { (age - 0.14 - (4 - had) as f32 * 0.07) / 0.16 };
                        line(at(-1.35, 0.62), at(1.35, -0.62), part);
                    }
                }
                Note::Ready(_) => {
                    let grow = 1.0 - (1.0 - (age / 0.55).min(1.0)).powi(3);
                    self.rewind(t, c, r, -2.7 + (1.0 - grow) * 3.6, TAU * (0.05 + 0.66 * grow), thick, &ink)?;
                    t.FillEllipse(&D2D1_ELLIPSE { point: c, radiusX: r * 0.42 * grow, radiusY: r * 0.42 * grow }, &ink);
                }
                Note::Reel(..) => {
                    let grow = 1.0 - (1.0 - (age / 0.45).min(1.0)).powi(3);
                    t.DrawEllipse(&ring, &faint, thick, None);
                    t.DrawGeometry(&self.arc(c, r, -TAU / 4.0, (TAU * grow).clamp(0.01, TAU - 0.01))?, &ink, thick, &self.round);
                    t.FillEllipse(&D2D1_ELLIPSE { point: c, radiusX: r * 0.5 * grow, radiusY: r * 0.5 * grow }, &ink);
                }
                Note::Saving(_) => {
                    self.rewind(t, c, r, -2.7 - age * 5.0 % TAU, TAU * 0.71, thick, &ink)?;
                    t.FillEllipse(&D2D1_ELLIPSE { point: c, radiusX: r * 0.42, radiusY: r * 0.42 }, &ink);
                }
                Note::Shrinking(ref done) => {
                    let part = done.load(Relaxed).min(100) as f32 / 100.0;
                    t.DrawEllipse(&ring, &faint, thick, None);
                    t.DrawGeometry(&self.arc(c, r, -TAU / 4.0, (TAU * part).clamp(0.01, TAU - 0.01))?, &ink, thick, &self.round);
                }
                Note::Saved(..) | Note::Photo(..) | Note::Info(..) => {
                    t.DrawEllipse(&ring, &ink, thick, None);
                    line(at(-0.42, 0.03), at(-0.10, 0.36), (age - 0.08) / 0.12);
                    line(at(-0.10, 0.36), at(0.46, -0.32), (age - 0.20) / 0.18);
                }
                Note::Failed(_) => {
                    t.DrawEllipse(&ring, &ink, thick, None);
                    line(at(0.0, -0.45), at(0.0, 0.12), 1.0);
                    line(at(0.0, 0.45), at(0.0, 0.46), 1.0);
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn keep(canvas: &Canvas, name: &str) {
        let dir = PathBuf::from("target/overlay");
        std::fs::create_dir_all(&dir).unwrap();
        let raw = unsafe { std::slice::from_raw_parts(canvas.bits, (canvas.wide * canvas.high * 4) as usize) };
        let shown: Vec<u8> = raw.chunks_exact(4).flat_map(|p| [(p[2], 60u32), (p[1], 90), (p[0], 70)].map(|(v, g)| (v as u32 + g * (255 - p[3] as u32) / 255).min(255) as u8).into_iter().chain([255])).collect();
        crate::window::save_png(&dir.join(format!("{name}.png")), canvas.wide as u32, canvas.high as u32, &shown).unwrap();
    }

    #[test]
    fn photo_shrinks_without_edges() {
        let (wide, high) = (800u32, 360u32);
        let raw: Vec<u8> = (0..wide * high).flat_map(|i| if (80..720).contains(&(i % wide)) { [200, 0, 0, 255] } else { [0, 0, 0, 255] }).collect();
        let small = shrink(&raw, (wide, high));
        assert_eq!(small.len(), (THUMB.0 * THUMB.1 * 4) as usize);
        assert!(small.chunks_exact(4).all(|p| p == [200, 0, 0, 255]));
    }

    #[test]
    fn cards_draw() {
        crate::kit::sprache::start(include_str!("../assets/sprachen.txt"));
        let picture: Vec<u8> = (0..THUMB.0 * THUMB.1).flat_map(|i| [(i % THUMB.0 / 2) as u8, 90, (i / THUMB.0) as u8, 255]).collect();
        let clip = || Note::Saved(Clip { path: PathBuf::new(), what: "4 Kills".into(), length: 17.0, marks: vec![0.35, 0.47, 0.6, 0.76] });
        let all = [
            ("bereit", Note::Ready("Counter-Strike 2".into()), 2.0, None),
            ("speichert", Note::Saving("Counter-Strike 2".into()), 0.5, None),
            ("fertig-frueh", clip(), 0.25, None),
            ("fertig", clip(), 2.0, Some(picture.as_slice())),
            ("mitschnitt", Note::Reel("Counter-Strike 2".into()), 2.0, None),
            ("kills", Note::Kills(4), 2.0, None),
            ("ace", Note::Kills(5), 2.0, None),
            ("foto", Note::Photo("Counter-Strike 2".into(), Vec::new()), 2.0, Some(picture.as_slice())),
            ("discord", Note::Shrinking(Arc::new(AtomicU32::new(62))), 2.0, None),
            ("info", Note::Info("Clip kopiert".into(), "In Discord mit Strg+V einfügen".into()), 2.0, None),
            ("fehler", Note::Failed("Gerade läuft kein Spiel, es gibt nichts zu speichern".into()), 2.0, None),
        ];
        let canvas = Canvas::new(1.5, FULL).unwrap();
        for theme in ["dunkel", "hell", "nord"] {
            for (name, note, age, picture) in &all {
                let card = Card { note: note.clone(), keys: ["F8", "F7", "F9", "F10"].map(String::from), seconds: 30, left: false, look: find(theme), hwnd: 0, before: 0 };
                let goal = card.size(&canvas).unwrap();
                canvas.draw(&card, &Pose { age: *age, size: goal, goal, swap: 1.0, fade: 1.0 }, *picture).unwrap();
                let raw = unsafe { std::slice::from_raw_parts(canvas.bits, (canvas.wide * canvas.high * 4) as usize) };
                let middle = ((canvas.high / 2 * canvas.wide + canvas.wide * 9 / 10) * 4) as usize;
                assert!(raw[3] == 0 && raw[middle + 3] > 240, "Ecke frei, Karte deckt");
                keep(&canvas, &format!("{theme}-{name}"));
            }
        }
    }

    #[test]
    fn card_grows() {
        crate::kit::sprache::start(include_str!("../assets/sprachen.txt"));
        let canvas = Canvas::new(1.5, FULL).unwrap();
        let card = |note| Card { note, keys: ["F8", "F7", "F9", "F10"].map(String::from), seconds: 30, left: true, look: find("dunkel"), hwnd: 0, before: 0 };
        let slim = card(Note::Kills(3)).size(&canvas).unwrap();
        assert!(slim.0 < BIG.0 && slim.1 == SLIM);
        assert_eq!(card(Note::Failed("Kein Platz auf dem Laufwerk. ".repeat(4))).size(&canvas).unwrap(), (BIG.0, TWO_LINES));
        let clip = card(Note::Saved(Clip { path: PathBuf::new(), what: "3 Kills".into(), length: 17.0, marks: vec![0.4] }));
        assert_eq!(clip.size(&canvas).unwrap(), BIG);
        let half = ((slim.0 + BIG.0) / 2.0, (slim.1 + BIG.1) / 2.0);
        canvas.draw(&clip, &Pose { age: 0.2, size: half, goal: BIG, swap: 0.7, fade: 0.0 }, None).unwrap();
        let raw = unsafe { std::slice::from_raw_parts(canvas.bits, (canvas.wide * canvas.high * 4) as usize) };
        let at = |x: f32| raw[(((PAD + 30.0) * 1.5) as i32 * canvas.wide + (x * 1.5) as i32) as usize * 4 + 3];
        assert!(at(PAD + 20.0) > 240 && at(PAD + half.0 + 14.0) < 40, "nur innerhalb der Karte");
        keep(&canvas, "dunkel-wachsen");
    }

    #[test]
    #[ignore = "braucht KECKSREPLAY_BILD"]
    fn readme_pictures() {
        crate::kit::sprache::start(include_str!("../assets/sprachen.txt"));
        let picture = std::fs::read(std::env::var("KECKSREPLAY_BILD").unwrap()).unwrap();
        let canvas = Canvas::new(2.0, FULL).unwrap();
        let clip = Clip { path: PathBuf::new(), what: "4 Kills".into(), length: 17.0, marks: vec![0.35, 0.47, 0.6, 0.76] };
        for (name, note, picture) in [
            ("bereit", Note::Ready("Counter-Strike 2".into()), None),
            ("ace", Note::Kills(5), None),
            ("clip", Note::Saved(clip), Some(picture.as_slice())),
            ("mitschnitt", Note::Reel("Counter-Strike 2".into()), None),
        ] {
            let card = Card { note, keys: ["F8", "F7", "F9", "F10"].map(String::from), seconds: 30, left: false, look: find("dunkel"), hwnd: 0, before: 0 };
            let goal = card.size(&canvas).unwrap();
            canvas.draw(&card, &Pose { age: 3.0, size: goal, goal, swap: 1.0, fade: 1.0 }, picture).unwrap();
            free(&canvas, &format!("frei-{name}"));
        }
    }

    pub(crate) fn free(canvas: &Canvas, name: &str) {
        let raw = unsafe { std::slice::from_raw_parts(canvas.bits, (canvas.wide * canvas.high * 4) as usize) };
        let shown: Vec<u8> = raw.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]].map(|v| (v as u32 * 255 / p[3].max(1) as u32).min(255) as u8).into_iter().chain([p[3]])).collect();
        crate::window::save_png(&PathBuf::from(format!("target/overlay/{name}.png")), canvas.wide as u32, canvas.high as u32, &shown).unwrap();
    }
}
