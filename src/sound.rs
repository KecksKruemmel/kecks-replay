use std::sync::OnceLock;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows_core::PCWSTR;

#[derive(Clone, Copy)]
pub enum Cue {
    Saved,
    Empty,
}

fn click(t: f32, at: f32, tone: f32, power: f32) -> f32 {
    let d = t - at;
    if d < 0.0 {
        return 0.0;
    }
    let n = ((d * 48_000.0) as u32).wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 16 & 0x7fff;
    let noise = n as f32 / 16_384.0 - 1.0;
    power * ((-d * 420.0).exp() * noise * 0.7 + (-d * 70.0).exp() * (d * tone * 6.283).sin() * 0.6)
}

fn bell(t: f32, at: f32, tone: f32, power: f32) -> f32 {
    let d = t - at;
    if d < 0.0 { 0.0 } else { power * (1.0 - (-d * 900.0).exp()) * (-d * 13.0).exp() * ((d * tone * 6.283).sin() + 0.25 * (d * tone * 12.566).sin()) }
}

fn build(cue: Cue) -> Vec<u8> {
    let len = 24_000usize;
    let mut out = Vec::with_capacity(44 + len * 2);
    out.extend(b"RIFF");
    out.extend((36 + len as u32 * 2).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    for v in [1u16, 1] {
        out.extend(v.to_le_bytes());
    }
    out.extend(48_000u32.to_le_bytes());
    out.extend(96_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((len as u32 * 2).to_le_bytes());
    for i in 0..len {
        let t = i as f32 / 48_000.0;
        let v = match cue {
            Cue::Saved => click(t, 0.0, 170.0, 0.8) + click(t, 0.075, 260.0, 0.5) + bell(t, 0.09, 988.0, 0.16) + bell(t, 0.17, 1319.0, 0.18),
            Cue::Empty => click(t, 0.0, 120.0, 0.7) + click(t, 0.11, 95.0, 0.7),
        };
        out.extend((((v * 0.5).clamp(-1.0, 1.0) * 32_000.0) as i16).to_le_bytes());
    }
    out
}

pub fn play(cue: Cue) {
    static SOUNDS: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    let all = SOUNDS.get_or_init(|| [build(Cue::Saved), build(Cue::Empty)]);
    let _ = unsafe { PlaySoundW(PCWSTR(all[cue as usize].as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}
