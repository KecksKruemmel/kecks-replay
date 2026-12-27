use crate::ring::{Packet, RATE, SECOND};
use crate::video::{MediaType, pack};
use std::path::Path;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows_core::{HSTRING, Result};

fn sample(bytes: &[u8], time: i64, length: i64) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut to = std::ptr::null_mut();
        buffer.Lock(&mut to, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buffer)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(length)?;
        Ok(s)
    }
}

fn sound_type(aac: bool) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, if aac { &MFAudioFormat_AAC } else { &MFAudioFormat_PCM })?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        if aac {
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
        } else {
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
        }
        Ok(t)
    }
}

pub struct Writer {
    writer: IMFSinkWriter,
    picture: u32,
    sounds: Vec<u32>,
    step: i64,
    zero: Option<i64>,
    heard: i64,
    held: Option<Packet>,
}

impl Writer {
    pub fn new(path: &Path, kind: &MediaType, tracks: usize, fps: u32, live: bool) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let mut a = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            let live = live && kind.0.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_HEVC;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, if live { &MFTranscodeContainerType_FMPEG4 } else { &MFTranscodeContainerType_MPEG4 })?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &a)?;
            let kind = &kind.0;
            kind.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
            let picture = writer.AddStream(kind)?;
            writer.SetInputMediaType(picture, kind, None)?;
            let mut sounds = Vec::new();
            for _ in 0..tracks {
                let s = writer.AddStream(&sound_type(true)?)?;
                writer.SetInputMediaType(s, &sound_type(false)?, None)?;
                sounds.push(s);
            }
            writer.BeginWriting()?;
            Ok(Self { writer, picture, sounds, step: SECOND / fps as i64, zero: None, heard: 0, held: None })
        }
    }

    pub fn sound(&mut self, tracks: &[&[[i16; 2]]]) -> Result<()> {
        let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0) as i64;
        for (t, s) in tracks.iter().zip(&self.sounds) {
            if !t.is_empty() {
                let bytes = unsafe { t.as_flattened().align_to::<u8>().1 };
                unsafe { self.writer.WriteSample(*s, &sample(bytes, self.heard * SECOND / RATE, t.len() as i64 * SECOND / RATE)?)? };
            }
        }
        self.heard += len;
        Ok(())
    }

    pub fn video(&mut self, p: &Packet) -> Result<()> {
        self.zero.get_or_insert(p.time);
        match self.held.replace(p.clone()) {
            Some(before) => self.put(&before, p.time - before.time),
            None => Ok(()),
        }
    }

    fn put(&self, p: &Packet, length: i64) -> Result<()> {
        unsafe {
            let s = sample(&p.data, p.time - self.zero.unwrap_or(p.time), length)?;
            s.SetUINT32(&MFSampleExtension_CleanPoint, p.key as u32)?;
            self.writer.WriteSample(self.picture, &s)
        }
    }

    pub fn finish(mut self) -> Result<()> {
        if let Some(last) = self.held.take() {
            self.put(&last, self.step)?;
        }
        unsafe { self.writer.Finalize() }
    }
}

pub fn write(path: &Path, kind: &MediaType, video: &[Packet], tracks: &[Vec<[i16; 2]>], fps: u32) -> Result<()> {
    const BLOCK: usize = 24_000;
    let mut w = Writer::new(path, kind, tracks.len(), fps, false)?;
    let mut part = 0;
    for p in video {
        while part as i64 * SECOND / 2 <= p.time - video[0].time {
            let blocks: Vec<_> = tracks.iter().map(|t| &t[(part * BLOCK).min(t.len())..((part + 1) * BLOCK).min(t.len())]).collect();
            w.sound(&blocks)?;
            part += 1;
        }
        w.video(p)?;
    }
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_opens() {
        for (name, codec) in [("h264", MFVideoFormat_H264), ("hevc", MFVideoFormat_HEVC), ("av1", MFVideoFormat_AV1)] {
            for live in [false, true] {
                let kind = unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
                    let t = MFCreateMediaType().unwrap();
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
                    t.SetGUID(&MF_MT_SUBTYPE, &codec).unwrap();
                    t.SetUINT64(&MF_MT_FRAME_SIZE, pack(1280, 720)).unwrap();
                    t.SetUINT32(&MF_MT_AVG_BITRATE, 8_000_000).unwrap();
                    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32).unwrap();
                    MediaType(t)
                };
                let file = std::env::temp_dir().join(format!("kecksreplay-{}-{name}-{live}.mp4", std::process::id()));
                let made = Writer::new(&file, &kind, 4, 60, live).map(|_| ());
                let _ = std::fs::remove_file(&file);
                made.unwrap_or_else(|e| panic!("{name}, live {live}: {e}"));
            }
        }
    }
}
