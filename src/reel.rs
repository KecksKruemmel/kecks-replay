use crate::engine::{GAME, MIC, Shared, VOICE};
use crate::games::Game;
use crate::kit::sprache::tr;
use crate::overlay::{self, Clip, Note};
use crate::ring::{SECOND, mix};
use crate::save::Writer;
use crate::{log, now};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

const LAG: i64 = SECOND * 3 / 2;

pub fn start(shared: &Arc<Shared>) {
    let game = shared.game.lock().unwrap().clone().filter(|_| shared.recording.load(Relaxed));
    let Some(game) = game else {
        crate::sound::play(crate::sound::Cue::Empty);
        return overlay::show(shared, Note::Failed(tr("Gerade läuft kein Spiel, es gibt nichts zu speichern").into()));
    };
    if shared.reels.compare_exchange(0, 1, Relaxed, Relaxed).is_err() {
        return;
    }
    let from = now();
    shared.reel_on.store(true, Relaxed);
    shared.reel_since.store(from, Relaxed);
    overlay::show(shared, Note::Reel(game.name.clone()));
    let me = shared.clone();
    std::thread::spawn(move || {
        let result = write(&me, &game, from);
        me.reel_on.store(false, Relaxed);
        me.reel_since.store(0, Relaxed);
        match result {
            Ok((path, length)) => {
                log(&format!("Mitschnitt: {}", path.display()));
                let marks = me.kills.lock().unwrap().marks(from, from + (length * SECOND as f64) as i64);
                let clip = Clip { path, what: tr("Mitschnitt").into(), length, marks };
                overlay::show(&me, Note::Saved(clip.clone()));
                let mut last = me.last_clip.lock().unwrap();
                *last = (last.0 + 1, clip);
            }
            Err(e) => {
                log(&format!("Mitschnitt nicht gespeichert: {e}"));
                overlay::show(&me, Note::Failed(e));
                crate::sound::play(crate::sound::Cue::Empty);
            }
        }
        me.reels.store(0, Relaxed);
    });
}

fn write(shared: &Shared, game: &Game, from: i64) -> Result<(PathBuf, f64), String> {
    let s = shared.settings.read().unwrap().clone();
    let path = shared.new_file(game, tr("Mitschnitt"), "mp4")?;
    let part = path.with_extension("live.mp4");
    let done = pump(shared, &part, from, s.fps, [true, s.mic, s.voice]);
    match done {
        Ok(length) if length > 0.0 => {
            std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
            Ok((path, length))
        }
        Ok(_) => Err(tr("noch nichts aufgenommen").into()),
        Err(e) => {
            if std::fs::metadata(&part).is_ok_and(|m| m.len() == 0) {
                let _ = std::fs::remove_file(&part);
            }
            Err(e.to_string())
        }
    }
}

fn pump(shared: &Shared, part: &std::path::Path, from: i64, fps: u32, tracks: [bool; 3]) -> windows_core::Result<f64> {
    let slots: Vec<usize> = [GAME, MIC, VOICE].into_iter().filter(|i| tracks[*i]).collect();
    let mut writer: Option<Writer> = None;
    let (mut seen, mut begin, mut heard) = (from, 0, 0);
    loop {
        let over = !shared.reel_on.load(Relaxed);
        let until = if over {
            let end = now();
            std::thread::sleep(Duration::from_millis(300));
            end
        } else {
            now() - LAG
        };
        let packets = shared.video.lock().unwrap().between(seen, until);
        if writer.is_none()
            && let Some(first) = packets.iter().find(|p| p.key)
            && let Some(kind) = shared.kind.lock().unwrap().clone()
        {
            writer = Some(Writer::new(part, &kind, slots.len() + 1, fps, true)?);
            (begin, heard) = (first.time, first.time);
        }
        if let (Some(w), Some(last)) = (&mut writer, packets.last()) {
            for p in packets.iter().filter(|p| p.time >= begin) {
                while heard <= p.time {
                    let to = (heard + SECOND / 2).min(last.time + SECOND / fps as i64);
                    let parts: Vec<_> = shared.sounds.iter().map(|a| a.lock().unwrap().cut(heard, to)).collect();
                    let mut all = vec![mix(&parts)];
                    all.extend(slots.iter().map(|i| parts[*i].clone()));
                    w.sound(&all.iter().map(Vec::as_slice).collect::<Vec<_>>())?;
                    heard = to;
                }
                w.video(p)?;
            }
            seen = last.time;
        }
        if over {
            break;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    match writer {
        Some(w) => w.finish().map(|_| (seen - begin) as f64 / SECOND as f64),
        None => Ok(0.0),
    }
}
