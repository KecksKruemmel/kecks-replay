use crate::kit::sprache::tr;
use crate::ring::{RATE, SECOND, VideoRing};
use crate::video::{self, Converter, Encoder, MediaType, Options, Tall, Target};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Variant::VT_I8;
use windows_core::{HSTRING, Interface, Result};

const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const END: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;

pub fn go_to(reader: &IMFSourceReader, time: i64) -> Result<()> {
    unsafe {
        let mut v = PROPVARIANT::default();
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_I8;
        inner.Anonymous.hVal = time.max(0);
        reader.SetCurrentPosition(&windows_core::GUID::zeroed(), &v)
    }
}

pub fn free_name(source: &Path, label: &str) -> PathBuf {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let mut path = source.with_file_name(format!("{stem} {label}.mp4"));
    let mut n = 2;
    while path.exists() {
        path = source.with_file_name(format!("{stem} {label} ({n}).mp4"));
        n += 1;
    }
    path
}

fn finish(part: &Path, path: PathBuf, done: Result<()>) -> Result<PathBuf> {
    if let Err(e) = done {
        let _ = std::fs::remove_file(part);
        return Err(e);
    }
    std::fs::rename(part, &path).map_err(|e| windows_core::Error::new(E_FAIL, e.to_string()))?;
    Ok(path)
}

pub fn trim(source: &Path, from: f64, to: f64) -> Result<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
    }
    let path = free_name(source, tr("Schnitt"));
    let part = path.with_extension("part.mp4");
    let done = copy(source, &part, (from * 1e7) as i64, (to * 1e7) as i64);
    finish(&part, path, done)
}

fn copy(source: &Path, part: &Path, from: i64, to: i64) -> Result<()> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(source), None)?;
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(part), None, &a)?;
        reader.SetStreamSelection(ALL, true)?;
        let mut streams = Vec::new();
        while let Ok(kind) = reader.GetNativeMediaType(streams.len() as u32, 0) {
            let picture = kind.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Video;
            let to = writer.AddStream(&kind)?;
            writer.SetInputMediaType(to, &kind, None)?;
            streams.push((to, picture, false));
        }
        writer.BeginWriting()?;
        go_to(&reader, from)?;
        let mut zero = None;
        let mut early: Vec<(u32, IMFSample, i64)> = Vec::new();
        while streams.iter().any(|s| !s.2) {
            let (mut index, mut flags, mut time, mut sample) = (0, 0, 0, None);
            reader.ReadSample(ANY, 0, Some(&mut index), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            let Some(stream) = streams.get_mut(index as usize) else { break };
            if flags & END != 0 || time > to {
                stream.2 = true;
                reader.SetStreamSelection(index, false)?;
                continue;
            }
            let Some(sample): Option<IMFSample> = sample else { continue };
            if stream.1 && zero.is_none() {
                zero = Some(time);
                for (to, s, t) in early.drain(..) {
                    if t >= time {
                        s.SetSampleTime(t - time)?;
                        writer.WriteSample(to, &s)?;
                    }
                }
            }
            match zero {
                None => early.push((stream.0, sample, time)),
                Some(z) if time >= z => {
                    sample.SetSampleTime(time - z)?;
                    writer.WriteSample(stream.0, &sample)?;
                }
                _ => {}
            }
        }
        writer.Finalize()
    }
}

fn sound(source: &Path, from: i64, to: i64) -> Result<Vec<[i16; 2]>> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(source), None)?;
        let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(stream, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        reader.SetCurrentMediaType(stream, None, &t)?;
        go_to(&reader, from)?;
        let mut ring = crate::ring::AudioRing { keep: (to - from) / SECOND * RATE + 4 * RATE, ..Default::default() };
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & END != 0 || time > to {
                break;
            }
            let Some(sample): Option<IMFSample> = sample else { continue };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            ring.push(time, std::slice::from_raw_parts(data as *const [i16; 2], len as usize / 4));
            buffer.Unlock()?;
        }
        Ok(ring.cut(from, to))
    }
}

enum Shape {
    Tall(Tall),
    Plain(Converter, RECT),
}

pub fn tall(source: &Path, from: f64, to: f64, progress: &AtomicU32) -> Result<PathBuf> {
    render(source, from, to, None, tr("Hochformat"), progress)
}

pub const DISCORD: u64 = 9_900_000;
const SOUND: f64 = 200_000.0;

fn budget(length: f64) -> f64 {
    DISCORD as f64 * 8.0 * 0.95 / length.max(1.0) - SOUND
}

fn height_for(bits: f64) -> u32 {
    if bits >= 6e6 { 1080 } else if bits >= 1.8e6 { 720 } else { 480 }
}

pub fn small(source: &Path, from: f64, to: f64, progress: &AtomicU32) -> Result<PathBuf> {
    let mut bits = budget(to - from).min(12e6);
    for _ in 0..3 {
        if bits < 500_000.0 {
            break;
        }
        let path = render(source, from, to, Some(bits), "Discord", progress)?;
        let size = std::fs::metadata(&path).map_or(u64::MAX, |m| m.len());
        if size <= DISCORD {
            return Ok(path);
        }
        let _ = std::fs::remove_file(&path);
        bits *= DISCORD as f64 / size as f64 * 0.92;
    }
    Err(windows_core::Error::new(E_FAIL, tr("Zu lang für Discord, kürz den Clip erst")))
}

fn render(source: &Path, from: f64, to: f64, bits: Option<f64>, label: &str, progress: &AtomicU32) -> Result<PathBuf> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let (from, to) = ((from * 1e7) as i64, (to * 1e7) as i64);
        let (device, context) = video::d3d()?;
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.unwrap();
        manager.ResetDevice(&device, token)?;
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(source), &a)?;
        reader.SetStreamSelection(ALL, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(VIDEO, None, &t)?;
        let size = reader.GetCurrentMediaType(VIDEO)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let size = ((size >> 32) as i32, size as u32 as i32);
        go_to(&reader, from)?;

        let out = bits.map_or((1080, 1920), |b| video::output_size(size, height_for(b)));
        let options = Options { height: out.1, fps: 60, bits: bits.unwrap_or(16e6) as u32, codec: "h264".into(), mark: false };
        let mut encoder = Encoder::new(&device, out, &options)?;
        let mut picture = if bits.is_some() {
            Shape::Plain(Converter::new(&device, &context, out, 60, true)?, RECT { left: 0, top: 0, right: size.0, bottom: size.1 })
        } else {
            Shape::Tall(Tall::new(&device, &context, size, crate::settings::Settings::read().is_ok_and(|s| s.mark))?)
        };
        let ring = Mutex::new(VideoRing { keep: i64::MAX / 2, ..Default::default() });
        let (kind, frames, dropped, stop) = (Mutex::new(None::<MediaType>), AtomicU32::new(0), AtomicU32::new(0), AtomicBool::new(false));
        let target = Target { ring: &ring, kind: &kind, frames: &frames, dropped: &dropped, stop: &stop };
        let mut last = None;
        let mut count = 0;
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & END != 0 || time > to {
                break;
            }
            let Some(sample): Option<IMFSample> = sample else { continue };
            if time < from {
                continue;
            }
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let texture = ID3D11Texture2D::from_raw(raw);
            let slice = buffer.GetSubresourceIndex()?;
            let done = match &mut picture {
                Shape::Tall(t) => t.compose(&texture, slice)?,
                Shape::Plain(c, all) => c.convert(&texture, slice, *all)?,
            };
            let mut waited = 0;
            while !encoder.feed(&done, time, SECOND / 60)? {
                encoder.poll(&target)?;
                std::thread::sleep(std::time::Duration::from_micros(300));
                waited += 1;
                if waited > 10_000 {
                    return Err(windows_core::Error::empty());
                }
            }
            encoder.poll(&target)?;
            count += 1;
            last = Some(time);
            progress.store(((time - from) * 100 / (to - from).max(1)) as u32, std::sync::atomic::Ordering::Relaxed);
        }
        encoder.drain(&target, count)?;
        let packets: Vec<_> = ring.lock().unwrap().packets.iter().cloned().collect();
        let (Some(last), Some(first), Some(kind)) = (last, packets.first().map(|p| p.time), kind.into_inner().unwrap()) else { return Err(windows_core::Error::empty()) };
        let track = sound(source, first, last + SECOND / 60)?;
        let path = free_name(source, label);
        let part = path.with_extension("part.mp4");
        let done = crate::save::write(&part, &kind, &packets, &[track], 60);
        finish(&part, path, done)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn discord_budget() {
        let size = |s: f64| (super::budget(s) + super::SOUND) * s / 8.0;
        assert!([10.0, 30.0, 100.0].iter().all(|s| size(*s) < super::DISCORD as f64));
        assert_eq!(super::height_for(super::budget(10.0)), 1080);
        assert_eq!(super::height_for(super::budget(30.0)), 720);
        assert!(super::budget(300.0) < 500_000.0);
    }

    #[test]
    #[ignore = "braucht KECKSREPLAY_CLIP und eine Grafikkarte"]
    fn real_files() {
        let clip = std::path::PathBuf::from(std::env::var("KECKSREPLAY_CLIP").unwrap());
        let start = std::time::Instant::now();
        println!("{:?} {:?}", super::trim(&clip, 3.0, 8.0).unwrap(), start.elapsed());
        let start = std::time::Instant::now();
        println!("{:?} {:?}", super::tall(&clip, 3.0, 8.0, &Default::default()).unwrap(), start.elapsed());
        let start = std::time::Instant::now();
        let small = super::small(&clip, 0.0, 9.0, &Default::default()).unwrap();
        println!("{small:?} {:?} {} Byte", start.elapsed(), std::fs::metadata(&small).unwrap().len());
        assert!(std::fs::metadata(&small).unwrap().len() <= super::DISCORD);
    }
}
