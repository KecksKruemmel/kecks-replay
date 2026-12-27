use crate::video::d3d;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows_core::{BSTR, HSTRING, Interface, Result, implement};

pub const SIZE: (u32, u32) = (1344, 756);

#[implement(IMFMediaEngineNotify)]
struct Notify(Arc<AtomicBool>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.0.store(true, Relaxed);
        }
        Ok(())
    }
}

pub struct Player {
    engine: IMFMediaEngineEx,
    context: ID3D11DeviceContext,
    target: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    failed: Arc<AtomicBool>,
    _manager: IMFDXGIDeviceManager,
}

impl Player {
    pub fn new() -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let (device, context) = d3d()?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.unwrap();
            manager.ResetDevice(&device, token)?;
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.unwrap();
            let failed = Arc::new(AtomicBool::new(false));
            let notify: IMFMediaEngineNotify = Notify(failed.clone()).into();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_ALL)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
            let texture = |staging: bool| -> Result<ID3D11Texture2D> {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: SIZE.0,
                    Height: SIZE.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
                    BindFlags: if staging { 0 } else { (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32 },
                    CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
                    ..Default::default()
                };
                let mut t = None;
                device.CreateTexture2D(&desc, None, Some(&mut t))?;
                Ok(t.unwrap())
            };
            Ok(Self { engine, context, target: texture(false)?, staging: texture(true)?, failed, _manager: manager })
        }
    }

    pub fn open(&self, path: &Path) {
        self.failed.store(false, Relaxed);
        unsafe {
            let _ = self.engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()));
            let _ = self.engine.Load();
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = self.engine.Pause();
            let _ = self.engine.SetSource(&BSTR::new());
            let _ = self.engine.Load();
        }
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }

    pub fn playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    pub fn play(&self, on: bool) {
        let _ = unsafe { if on { self.engine.Play() } else { self.engine.Pause() } };
    }

    pub fn time(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn length(&self) -> f64 {
        let d = unsafe { self.engine.GetDuration() };
        if d.is_finite() { d.max(0.0) } else { 0.0 }
    }

    pub fn seek(&self, time: f64) {
        let _ = unsafe { self.engine.SetCurrentTime(time.clamp(0.0, (self.length() - 0.05).max(0.0))) };
    }

    pub fn volume(&self, v: f64) {
        let _ = unsafe { self.engine.SetVolume(v.clamp(0.0, 1.0)) };
    }

    pub fn picture(&self, out: &mut Vec<u8>) -> bool {
        unsafe {
            if self.engine.GetReadyState() < 2 || self.engine.OnVideoStreamTick().is_err() {
                return false;
            }
            let (mut w, mut h) = (0, 0);
            let _ = self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
            if w == 0 || h == 0 {
                return false;
            }
            let scale = (SIZE.0 as f32 / w as f32).min(SIZE.1 as f32 / h as f32);
            let (sw, sh) = ((w as f32 * scale) as i32, (h as f32 * scale) as i32);
            let (x, y) = ((SIZE.0 as i32 - sw) / 2, (SIZE.1 as i32 - sh) / 2);
            let place = RECT { left: x, top: y, right: x + sw, bottom: y + sh };
            let black = MFARGB { rgbAlpha: 255, ..Default::default() };
            if self.engine.TransferVideoFrame(&self.target, None, &place, Some(&black)).is_err() {
                return false;
            }
            self.context.CopyResource(&self.staging, &self.target);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            if self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).is_err() {
                return false;
            }
            out.clear();
            for row in 0..SIZE.1 as usize {
                let line = std::slice::from_raw_parts((map.pData as *const u8).add(row * map.RowPitch as usize), SIZE.0 as usize * 4);
                out.extend(line.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]));
            }
            self.context.Unmap(&self.staging, 0);
            true
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = unsafe { self.engine.Shutdown() };
    }
}

pub fn thumbnail(path: &Path, size: (u32, u32)) -> Result<(Vec<u8>, f64)> {
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.unwrap();
        a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &a)?;
        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(video, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, crate::video::pack(size.0, size.1))?;
        reader.SetCurrentMediaType(video, None, &t)?;
        let length = length(&reader);
        crate::cut::go_to(&reader, (length * 0.6 * 1e7) as i64)?;
        for _ in 0..200 {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(video, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            let Some(s) = sample else {
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                continue;
            };
            let s: IMFSample = s;
            let buffer = s.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let raw = std::slice::from_raw_parts(data, len as usize);
            let out = raw.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect::<Vec<u8>>();
            buffer.Unlock()?;
            if out.len() == (size.0 * size.1 * 4) as usize {
                return Ok((out, length));
            }
            break;
        }
        Err(windows_core::Error::empty())
    }
}

pub fn length(reader: &IMFSourceReader) -> f64 {
    unsafe {
        reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .map(|v| v.Anonymous.Anonymous.Anonymous.uhVal as f64 / 1e7)
            .unwrap_or(0.0)
    }
}
