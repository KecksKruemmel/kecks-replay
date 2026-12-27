#![windows_subsystem = "windows"]

mod install;
#[allow(dead_code, unused_imports, unused_macros)]
#[path = "../../src/kit/mod.rs"]
mod kit;

use eframe::egui::{self, Align2, Rect, pos2, vec2};
use install::Options;
use kit::flach::{Kind, button, clipped, strong, switch};
use kit::sprache::{self, tr};
use kit::{groove, now, thin};
use std::sync::mpsc::{Receiver, channel};

static PROGRAM: &[u8] = include_bytes!(env!("KECKS_REPLAY_EXE"));
const SIZE: egui::Vec2 = vec2(520.0, 356.0);

enum Stage {
    Ask,
    Busy(Receiver<Result<(), String>>),
    Done(Result<(), String>),
}

struct Setup {
    remove: bool,
    update: bool,
    settings: bool,
    opts: Options,
    stage: Stage,
    logo: egui::TextureHandle,
}

fn main() -> eframe::Result {
    sprache::start(include_str!("../../assets/setup-sprachen.txt"));
    let given = |name: &str| std::env::args().any(|a| a == name);
    sprache::set("auto");
    let remove = given("--uninstall");
    if given("--silent") {
        let done = if remove {
            install::uninstall(given("--settings"))
        } else {
            let old = install::wanted();
            install::install(PROGRAM, &Options { autostart: old.autostart && !given("--no-autostart"), desktop: old.desktop || given("--desktop"), launch: false })
        };
        std::process::exit(done.is_err() as i32);
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")).unwrap();
    let picture = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
    let view = egui::ViewportBuilder::default().with_title("Kecks Replay Setup").with_icon(icon).with_inner_size(SIZE).with_resizable(false).with_maximize_button(false);
    let shot = std::env::var_os("KECKSREPLAY_SETUP_SHOT");
    let view = if shot.is_some() { view.with_position([-20000.0, -20000.0]).with_active(false).with_taskbar(false) } else { view };
    let options = eframe::NativeOptions { viewport: view, centered: shot.is_none(), ..Default::default() };
    eframe::run_native(
        "Kecks Replay Setup",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            kit::fonts(&mut fonts);
            cc.egui_ctx.set_fonts(fonts);
            let update = install::program().exists();
            if let Some(out) = shot {
                let ctx = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                        let _ = std::fs::write(&out, img.as_raw());
                        std::process::exit(0);
                    })));
                    ctx.request_repaint();
                });
            }
            Ok(Box::new(Setup {
                remove,
                update,
                settings: false,
                opts: install::wanted(),
                stage: Stage::Ask,
                logo: cc.egui_ctx.load_texture("logo", picture, egui::TextureOptions::LINEAR),
            }))
        }),
    )
}

impl Setup {
    fn go(&mut self, ctx: &egui::Context) {
        let (give, got) = channel();
        let (remove, settings, ctx) = (self.remove, self.settings, ctx.clone());
        let opts = Options { ..self.opts };
        std::thread::spawn(move || {
            let _ = give.send(if remove { install::uninstall(settings) } else { install::install(PROGRAM, &opts) });
            ctx.request_repaint();
        });
        self.stage = Stage::Busy(got);
    }

    fn row(ui: &egui::Ui, y: f32, name: &str, on: &mut bool) {
        clipped(ui.painter(), pos2(32.0, y), name, thin(14.0), 390.0, now().text);
        switch(ui, pos2(488.0, y), on, name);
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Stage::Busy(got) = &self.stage
            && let Ok(done) = got.try_recv()
        {
            self.stage = Stage::Done(done);
        }
        let p = ui.painter().clone();
        let l = now();
        let all = Rect::from_min_size(pos2(0.0, 0.0), SIZE);
        kit::plate(&p, all);
        p.image(self.logo.id(), Rect::from_min_size(pos2(28.0, 24.0), vec2(56.0, 56.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        kit::title(&p, pos2(98.0, 42.0), "Replay");
        kit::flach::text(&p, pos2(98.0, 64.0), Align2::LEFT_CENTER, &format!("Version {}", env!("CARGO_PKG_VERSION")), 13.0, l.muted);
        groove(&p, pos2(32.0, 100.0), pos2(488.0, 100.0));

        let say = |y: f32, words: &str, color: egui::Color32| {
            let text = p.layout(words.to_owned(), thin(14.0), color, 456.0);
            p.galley(pos2(32.0, y), text, color);
        };
        let (left, right) = (Rect::from_min_size(pos2(230.0, 300.0), vec2(112.0, 34.0)), Rect::from_min_size(pos2(352.0, 300.0), vec2(136.0, 34.0)));
        match &self.stage {
            Stage::Ask => {
                if self.remove {
                    say(118.0, tr("Entfernt Programm, Autostart, Verknüpfungen und die Datei im CS2-Ordner. Deine Clips bleiben."), l.text);
                    Self::row(ui, 192.0, tr("Einstellungen auch löschen"), &mut self.settings);
                } else {
                    say(118.0, tr("Installiert nur für dein Konto, ohne Administrator."), l.text);
                    Self::row(ui, 168.0, tr("Mit Windows starten"), &mut self.opts.autostart);
                    Self::row(ui, 206.0, tr("Verknüpfung auf dem Desktop"), &mut self.opts.desktop);
                    Self::row(ui, 244.0, tr("Danach öffnen"), &mut self.opts.launch);
                }
                if button(ui, left, "", tr("Abbrechen"), Kind::Plain).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let (name, kind) = if self.remove { ("Entfernen", Kind::Danger) } else if self.update { ("Aktualisieren", Kind::Main) } else { ("Installieren", Kind::Main) };
                if button(ui, right, "", tr(name), kind).clicked() {
                    self.go(&ctx);
                }
            }
            Stage::Busy(_) => {
                say(118.0, tr("Einen Moment"), l.muted);
            }
            Stage::Done(done) => {
                let failed = done.is_err();
                match done {
                    Ok(()) => {
                        strong(&p, pos2(32.0, 130.0), Align2::LEFT_CENTER, tr(if self.remove { "Entfernt" } else { "Installiert" }), 17.0, l.text);
                        if !self.remove {
                            for (i, (key, what)) in [("F8", "Clip speichern"), ("F7", "Menü im Spiel"), ("F9", "Mitschnitt an und aus"), ("F10", "Foto")].into_iter().enumerate() {
                                let y = 168.0 + i as f32 * 28.0;
                                strong(&p, pos2(32.0, y), Align2::LEFT_CENTER, key, 14.0, l.accent);
                                clipped(&p, pos2(76.0, y), tr(what), thin(14.0), 400.0, l.text);
                            }
                        }
                    }
                    Err(e) => {
                        strong(&p, pos2(32.0, 130.0), Align2::LEFT_CENTER, tr("Das hat nicht geklappt"), 17.0, l.text);
                        say(156.0, tr(e), l.muted);
                    }
                }
                if failed && button(ui, left, "", tr("Noch einmal"), Kind::Plain).clicked() {
                    self.stage = Stage::Ask;
                }
                if button(ui, right, "", tr("Schließen"), Kind::Main).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}
