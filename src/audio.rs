use crate::ring::AudioRing;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, mpsc};
use std::time::Instant;
use windows::Win32::Foundation::{CloseHandle, HANDLE, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows_core::{GUID, HSTRING, IUnknown, Interface, Ref, Result, implement};

const NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

pub enum Source {
    Process(u32),
    Microphone(String),
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(mpsc::Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn format() -> WAVEFORMATEX {
    WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 }
}

unsafe fn process_client(pid: u32) -> Result<IAudioClient> {
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, ..Default::default() };
        params.Anonymous.ProcessLoopbackParams =
            AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE };
        let mut var = std::mem::ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: &mut params as *mut _ as *mut u8 };
        let (tx, rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*var), &handler)?;
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
        let mut hr = windows_core::HRESULT(0);
        let mut unknown: Option<IUnknown> = None;
        op.GetActivateResult(&mut hr, &mut unknown)?;
        hr.ok()?;
        unknown.ok_or_else(windows_core::Error::empty)?.cast()
    }
}

unsafe fn devices() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

unsafe fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let id = device.GetId()?;
        let text = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

unsafe fn microphone(wish: &str) -> Result<IMMDevice> {
    unsafe {
        let all = devices()?;
        if !wish.is_empty()
            && let Ok(d) = all.GetDevice(&HSTRING::from(wish))
            && d.GetState() == Ok(DEVICE_STATE_ACTIVE)
        {
            return Ok(d);
        }
        all.GetDefaultAudioEndpoint(eCapture, eConsole)
    }
}

pub fn microphones() -> Result<Vec<(String, String)>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all = devices()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut list = Vec::new();
        for i in 0..all.GetCount()? {
            let named = |device: IMMDevice| Ok((device_id(&device)?, device.OpenPropertyStore(STGM_READ)?.GetValue(&NAME)?.to_string()));
            list.extend(all.Item(i).and_then(named));
        }
        Ok(list)
    }
}

pub fn speakers() -> Result<Vec<String>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all = devices()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut list = Vec::new();
        for i in 0..all.GetCount()? {
            let Ok(sessions) = all.Item(i).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)).and_then(|m| m.GetSessionEnumerator()) else { continue };
            for k in 0..sessions.GetCount().unwrap_or(0) {
                let pid = sessions.GetSession(k).and_then(|s| s.cast::<IAudioSessionControl2>()).and_then(|s| s.GetProcessId()).unwrap_or(0);
                if let Some(path) = crate::games::process_path(pid).filter(|_| pid != 0) {
                    list.push(crate::games::file_name(&path));
                }
            }
        }
        list.sort();
        list.dedup();
        Ok(list)
    }
}

pub fn record(source: Source, ring: &Mutex<AudioRing>, peak: &AtomicU32, stop: &dyn Fn() -> bool, heard: &dyn Fn(i64, f32)) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let mut current = String::new();
        let (client, flags) = match &source {
            Source::Process(pid) => (process_client(*pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK),
            Source::Microphone(wish) => {
                let device = microphone(wish)?;
                current = device_id(&device)?;
                (device.Activate::<IAudioClient>(CLSCTX_ALL, None)?, 0)
            }
        };
        let flags = flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format(), None)?;
        let event: HANDLE = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let process = match source {
            Source::Process(pid) => OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok(),
            Source::Microphone(_) => None,
        };
        let mut looked = Instant::now();
        let mut over = || match &source {
            Source::Process(_) => process.is_some_and(|p| WaitForSingleObject(p, 0) == WAIT_OBJECT_0),
            Source::Microphone(wish) if looked.elapsed().as_secs() >= 2 => {
                looked = Instant::now();
                microphone(wish).and_then(|d| device_id(&d)).map_or(true, |id| id != current)
            }
            Source::Microphone(_) => false,
        };
        let result = pump(&capture, event, ring, peak, stop, &mut over, heard);
        if let Some(p) = process {
            let _ = CloseHandle(p);
        }
        let _ = client.Stop();
        let _ = CloseHandle(event);
        peak.store(0, Relaxed);
        result
    }
}

unsafe fn pump(capture: &IAudioCaptureClient, event: HANDLE, ring: &Mutex<AudioRing>, peak: &AtomicU32, stop: &dyn Fn() -> bool, over: &mut dyn FnMut() -> bool, heard: &dyn Fn(i64, f32)) -> Result<()> {
    unsafe {
        while !stop() && !over() {
            WaitForSingleObject(event, 200);
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                let time = if qpc > 0 && flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 { qpc as i64 } else { crate::now() - frames as i64 * 10_000_000 / 48_000 };
                if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    ring.lock().unwrap().push(time, &vec![[0, 0]; frames as usize]);
                } else {
                    let s = std::slice::from_raw_parts(data as *const [i16; 2], frames as usize);
                    let top = s.iter().map(|v| v[0].unsigned_abs().max(v[1].unsigned_abs())).max().unwrap_or(0);
                    peak.fetch_max(top as u32, Relaxed);
                    let power: f32 = s.iter().map(|v| (v[0] as f32 / 32768.0).powi(2)).sum::<f32>() / frames.max(1) as f32;
                    heard(time, power.sqrt());
                    ring.lock().unwrap().push(time, s);
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}
