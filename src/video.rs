use crate::ring::{Packet, SECOND, VideoRing};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication};
use windows::Win32::Graphics::Gdi::{ClientToScreen, HMONITOR, IntersectRect, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, HSTRING, Interface, PCSTR, Result, factory, s};

pub struct Options {
    pub height: u32,
    pub fps: u32,
    pub bits: u32,
    pub codec: String,
    pub mark: bool,
}

pub struct Target<'a> {
    pub ring: &'a Mutex<VideoRing>,
    pub kind: &'a Mutex<Option<MediaType>>,
    pub frames: &'a AtomicU32,
    pub dropped: &'a AtomicU32,
    pub stop: &'a AtomicBool,
}

#[derive(Clone)]
pub struct MediaType(pub IMFMediaType);
unsafe impl Send for MediaType {}

pub fn pack(a: u32, b: u32) -> u64 {
    (a as u64) << 32 | b as u64
}

pub(crate) struct Timer(HANDLE);

impl Timer {
    pub(crate) fn new() -> Result<Self> {
        unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).map(Self) }
    }
    pub(crate) fn until(&self, time: i64) {
        let wait = crate::now() - time;
        if wait < 0 {
            unsafe {
                if SetWaitableTimer(self.0, &wait, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.0, 1000);
                }
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn has(name: &str) -> bool {
    ApiInformation::IsPropertyPresent(&HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession"), &HSTRING::from(name)).unwrap_or(false)
}

struct Capture {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    size: SizeInt32,
    hwnd: HWND,
    _item: GraphicsCaptureItem,
}

impl Capture {
    fn new(d3d: &ID3D11Device, hwnd: HWND, fps: u32) -> Result<Self> {
        unsafe {
            let device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&d3d.cast::<IDXGIDevice>()?)?.cast()?;
            let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(hwnd)?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            session.SetIsCursorCaptureEnabled(true)?;
            if has("IsBorderRequired") {
                let _ = session.SetIsBorderRequired(false);
            }
            if has("MinUpdateInterval") {
                let _ = session.SetMinUpdateInterval(windows_time::TimeSpan { duration: SECOND / fps as i64 / 4 });
            }
            session.StartCapture()?;
            Ok(Self { pool, session, device, size, hwnd, _item: item })
        }
    }

    fn latest(&mut self) -> Result<Option<Direct3D11CaptureFrame>> {
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            last = Some(f);
        }
        let Some(frame) = last else { return Ok(None) };
        let size = frame.ContentSize()?;
        if size != self.size && size.Width > 0 && size.Height > 0 {
            drop(frame);
            self.size = size;
            self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            return Ok(None);
        }
        Ok(Some(frame))
    }

    fn client(&self) -> RECT {
        let full = RECT { left: 0, top: 0, right: self.size.Width, bottom: self.size.Height };
        unsafe {
            let (mut frame, mut inner, mut at) = (RECT::default(), RECT::default(), POINT::default());
            let ok = DwmGetWindowAttribute(self.hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut frame as *mut _ as *mut _, size_of::<RECT>() as u32).is_ok()
                && GetClientRect(self.hwnd, &mut inner).is_ok()
                && ClientToScreen(self.hwnd, &mut at).as_bool();
            let r = RECT { left: at.x - frame.left, top: at.y - frame.top, right: at.x - frame.left + inner.right, bottom: at.y - frame.top + inner.bottom };
            if ok && r.left >= 0 && r.top >= 0 && r.right <= full.right && r.bottom <= full.bottom && inner.right > 15 && inner.bottom > 15 { r } else { full }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

pub static SCREEN: AtomicBool = AtomicBool::new(false);

struct Screen {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    hwnd: HWND,
    monitor: HMONITOR,
    area: RECT,
    output: Option<IDXGIOutputDuplication>,
    again: i64,
    clear: i64,
    copy: Option<(ID3D11Texture2D, (i32, i32))>,
}

fn part(game: RECT, screen: RECT) -> Option<RECT> {
    let mut r = RECT::default();
    let hit = unsafe { IntersectRect(&mut r, &game, &screen) }.as_bool();
    (hit && r.right - r.left > 15 && r.bottom - r.top > 15).then(|| RECT { left: r.left - screen.left, top: r.top - screen.top, right: r.right - screen.left, bottom: r.bottom - screen.top })
}

fn covered(hwnd: HWND, game: RECT) -> bool {
    struct Search {
        game: HWND,
        area: RECT,
        found: bool,
    }
    unsafe extern "system" fn look(h: HWND, data: LPARAM) -> BOOL {
        unsafe {
            let search = &mut *(data.0 as *mut Search);
            if h == search.game {
                return false.into();
            }
            let style = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || style & WS_EX_TRANSPARENT.0 != 0 {
                return true.into();
            }
            let (mut cloaked, mut place, mut both, mut class) = (0u32, RECT::default(), RECT::default(), [0u16; 32]);
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            let n = GetClassNameW(h, &mut class) as usize;
            let bar = String::from_utf16_lossy(&class[..n]).ends_with("TrayWnd");
            search.found = cloaked == 0 && !bar && GetWindowRect(h, &mut place).is_ok() && IntersectRect(&mut both, &place, &search.area).as_bool();
            (!search.found).into()
        }
    }
    let mut search = Search { game: hwnd, area: game, found: false };
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&mut search as *mut _ as isize)) };
    search.found
}

impl Screen {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, hwnd: HWND) -> Result<Self> {
        let mut new = Self { device: device.clone(), context: context.clone(), hwnd, monitor: HMONITOR::default(), area: RECT::default(), output: None, again: 0, clear: 0, copy: None };
        new.open()?;
        SCREEN.store(true, Relaxed);
        Ok(new)
    }

    fn open(&mut self) -> Result<()> {
        unsafe {
            self.output = None;
            self.monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let adapter = self.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            for i in 0.. {
                let output = adapter.EnumOutputs(i)?;
                let desc = output.GetDesc()?;
                if desc.Monitor != self.monitor {
                    continue;
                }
                if desc.Rotation.0 > DXGI_MODE_ROTATION_IDENTITY.0 {
                    return Err(E_NOTIMPL.into());
                }
                self.output = Some(output.cast::<IDXGIOutput1>()?.DuplicateOutput(&self.device)?);
                self.area = desc.DesktopCoordinates;
                break;
            }
            Ok(())
        }
    }

    fn latest(&mut self) -> Result<Option<(ID3D11Texture2D, RECT)>> {
        unsafe {
            if !IsWindow(Some(self.hwnd)).as_bool() || IsIconic(self.hwnd).as_bool() {
                return Ok(None);
            }
            if self.output.is_none() || MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) != self.monitor {
                if crate::now() < self.again {
                    return Ok(None);
                }
                self.again = crate::now() + SECOND / 5;
                if let Err(e) = self.open() {
                    self.output = None;
                    return if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == E_ACCESSDENIED { Ok(None) } else { Err(e) };
                }
            }
            let output = self.output.clone().unwrap();
            let (mut info, mut found) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            if let Err(e) = output.AcquireNextFrame(0, &mut info, &mut found) {
                if e.code() != DXGI_ERROR_WAIT_TIMEOUT {
                    self.output = None;
                }
                return Ok(None);
            }
            let picture = self.copy_game(&info, &found.unwrap().cast()?);
            let _ = output.ReleaseFrame();
            picture
        }
    }

    fn copy_game(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO, source: &ID3D11Texture2D) -> Result<Option<(ID3D11Texture2D, RECT)>> {
        unsafe {
            let (mut inner, mut at) = (RECT::default(), POINT::default());
            if info.LastPresentTime == 0 || GetClientRect(self.hwnd, &mut inner).is_err() || !ClientToScreen(self.hwnd, &mut at).as_bool() {
                return Ok(None);
            }
            let game = RECT { left: at.x, top: at.y, right: at.x + inner.right, bottom: at.y + inner.bottom };
            let Some(cut) = part(game, self.area) else { return Ok(None) };
            if GetForegroundWindow() != self.hwnd && covered(self.hwnd, game) {
                self.clear = crate::now() + SECOND / 10;
            }
            if crate::now() < self.clear {
                return Ok(None);
            }
            let size = (cut.right - cut.left, cut.bottom - cut.top);
            if self.copy.as_ref().is_none_or(|c| c.1 != size) {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size.0 as u32,
                    Height: size.1 as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                };
                let mut t = None;
                self.device.CreateTexture2D(&desc, None, Some(&mut t))?;
                self.copy = t.map(|t| (t, size));
            }
            let copy = self.copy.as_ref().unwrap().0.clone();
            let piece = D3D11_BOX { left: cut.left as u32, top: cut.top as u32, front: 0, right: cut.right as u32, bottom: cut.bottom as u32, back: 1 };
            self.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, source, 0, Some(&piece));
            Ok(Some((copy, RECT { left: 0, top: 0, right: size.0, bottom: size.1 })))
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        SCREEN.store(false, Relaxed);
    }
}

enum Source {
    Window(Capture),
    Screen(Screen),
}

impl Source {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, hwnd: HWND, fps: u32) -> Result<Self> {
        if !has("IsBorderRequired") || std::env::var_os("KECKSREPLAY_SCREEN").is_some() {
            match Screen::new(device, context, hwnd) {
                Ok(s) => {
                    crate::log("Aufnahme über den Bildschirm, ohne gelben Rand");
                    return Ok(Self::Screen(s));
                }
                Err(e) => crate::log(&format!("Bildschirmaufnahme geht nicht, Fensteraufnahme mit Rand: {e}")),
            }
        }
        Capture::new(device, hwnd, fps).map(Self::Window)
    }

    fn latest(&mut self) -> Result<Option<(ID3D11Texture2D, RECT, Option<Direct3D11CaptureFrame>)>> {
        match self {
            Self::Screen(s) => Ok(s.latest()?.map(|(t, cut)| (t, cut, None))),
            Self::Window(c) => {
                let Some(frame) = c.latest()? else { return Ok(None) };
                let texture = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
                Ok(Some((texture, c.client(), Some(frame))))
            }
        }
    }
}

const SHADER: &str = "
Texture2D sheet; SamplerState soft;
struct Corner { float4 at : SV_Position; float2 uv : TEXCOORD; };
Corner corner(uint i : SV_VertexID) { Corner c; c.uv = float2(i & 1, i >> 1); c.at = float4(c.uv.x * 2 - 1, 1 - c.uv.y * 2, 0, 1); return c; }
float4 luma(Corner c) : SV_Target { float4 p = sheet.Sample(soft, c.uv); return float4((dot(p.rgb, float3(.2126, .7152, .0722)) * 219 + p.a * 16) / 255, 0, 0, p.a); }
float4 chroma(Corner c) : SV_Target { float a = sheet.Sample(soft, c.uv).a; return float4(a * 128 / 255, a * 128 / 255, 0, a); }
";

struct Mark {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    sheet: ID3D11ShaderResourceView,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    corner: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    size: (i32, i32),
}

fn compile(entry: PCSTR, model: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let mut code = None;
        D3DCompile(SHADER.as_ptr() as *const _, SHADER.len(), None, None, None, entry, model, 0, 0, &mut code, None)?;
        let code: ID3DBlob = code.unwrap();
        Ok(std::slice::from_raw_parts(code.GetBufferPointer() as *const u8, code.GetBufferSize()).to_vec())
    }
}

impl Mark {
    fn new(d3d: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/zeichen.png")).map_err(|_| windows_core::Error::empty())?;
        let pixels: Vec<u8> = icon.rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]].map(|v| (v as u32 * p[3] as u32 / 255) as u8).into_iter().chain([p[3]])).collect();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: icon.width,
            Height: icon.height,
            MipLevels: 0,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            ..Default::default()
        };
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let sampler = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: D3D11_FLOAT32_MAX,
            ..Default::default()
        };
        unsafe {
            let (mut texture, mut sheet, mut mix, mut soft) = (None, None, None, None);
            d3d.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.unwrap();
            context.UpdateSubresource(&texture, 0, None, pixels.as_ptr() as *const _, icon.width * 4, 0);
            d3d.CreateShaderResourceView(&texture, None, Some(&mut sheet))?;
            let sheet = sheet.unwrap();
            context.GenerateMips(&sheet);
            d3d.CreateBlendState(&blend, Some(&mut mix))?;
            d3d.CreateSamplerState(&sampler, Some(&mut soft))?;
            let (mut corner, mut luma, mut chroma) = (None, None, None);
            d3d.CreateVertexShader(&compile(s!("corner"), s!("vs_4_0"))?, None, Some(&mut corner))?;
            d3d.CreatePixelShader(&compile(s!("luma"), s!("ps_4_0"))?, None, Some(&mut luma))?;
            d3d.CreatePixelShader(&compile(s!("chroma"), s!("ps_4_0"))?, None, Some(&mut chroma))?;
            Ok(Self {
                d3d: d3d.clone(),
                context: context.clone(),
                sheet,
                sampler: soft.unwrap(),
                blend: mix.unwrap(),
                corner: corner.unwrap(),
                luma: luma.unwrap(),
                chroma: chroma.unwrap(),
                size: (icon.width as i32, icon.height as i32),
            })
        }
    }

    fn draw(&self, picture: &ID3D11Texture2D, wide: i32, at: (i32, i32)) -> Result<()> {
        let high = wide * self.size.1 / self.size.0;
        let c = &self.context;
        unsafe {
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            c.VSSetShader(&self.corner, None);
            c.PSSetShaderResources(0, Some(&[Some(self.sheet.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.OMSetBlendState(&self.blend, None, u32::MAX);
            for (format, shader, part) in [(DXGI_FORMAT_R8_UNORM, &self.luma, 1.0), (DXGI_FORMAT_R8G8_UNORM, &self.chroma, 2.0)] {
                let desc = D3D11_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
                let mut view = None;
                self.d3d.CreateRenderTargetView(picture, Some(&desc), Some(&mut view))?;
                c.OMSetRenderTargets(Some(&[view]), None);
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: (at.0 - wide) as f32 / part, TopLeftY: at.1 as f32 / part, Width: wide as f32 / part, Height: high as f32 / part, MinDepth: 0.0, MaxDepth: 1.0 }]));
                c.PSSetShader(shader, None);
                c.Draw(4, 0);
            }
            c.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

pub struct Converter {
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    list: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    textures: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
    size: (i32, i32),
    mark: Option<Mark>,
}

impl Converter {
    pub fn new(d3d: &ID3D11Device, context: &ID3D11DeviceContext, size: (u32, u32), fps: u32, studio: bool) -> Result<Self> {
        unsafe {
            let video: ID3D11VideoDevice = d3d.cast()?;
            let context: ID3D11VideoContext1 = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: size.0,
                InputHeight: size.1,
                OutputFrameRate: rate,
                OutputWidth: size.0,
                OutputHeight: size.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let list = video.CreateVideoProcessorEnumerator(&desc)?;
            let processor = video.CreateVideoProcessor(&list, 0)?;
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, if studio { DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709 } else { DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 });
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let texture = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
                ..Default::default()
            };
            let mut textures = Vec::new();
            for _ in 0..8 {
                let (mut t, mut view) = (None, None);
                d3d.CreateTexture2D(&texture, None, Some(&mut t))?;
                let t: ID3D11Texture2D = t.unwrap();
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
                video.CreateVideoProcessorOutputView(&t, &list, &desc, Some(&mut view))?;
                textures.push((t, view.unwrap()));
            }
            Ok(Self { video, context, list, processor, textures, next: 0, size: (size.0 as i32, size.1 as i32), mark: None })
        }
    }

    pub fn with_mark(mut self, d3d: &ID3D11Device, context: &ID3D11DeviceContext, wanted: bool) -> Self {
        if wanted {
            self.mark = Mark::new(d3d, context).inspect_err(|e| crate::log(&format!("Wasserzeichen: {e}"))).ok();
        }
        self
    }

    pub fn convert(&mut self, source: &ID3D11Texture2D, slice: u32, cut: RECT) -> Result<ID3D11Texture2D> {
        unsafe {
            let mut desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            desc.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice };
            let mut input = None;
            self.video.CreateVideoProcessorInputView(source, &self.list, &desc, Some(&mut input))?;
            self.next = (self.next + 1) % self.textures.len();
            let (texture, view) = &self.textures[self.next];
            let place = fit((cut.right - cut.left, cut.bottom - cut.top), self.size);
            self.context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&cut));
            self.context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&place));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(input), ..Default::default() };
            let done = self.context.VideoProcessorBlt(&self.processor, view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            if let Some(m) = &self.mark {
                let (w, h) = (place.right - place.left, place.bottom - place.top);
                m.draw(texture, w / 10, (place.right - w / 100, place.top + h / 60))?;
            }
            done.map(|_| texture.clone())
        }
    }
}

fn fit(from: (i32, i32), to: (i32, i32)) -> RECT {
    let scale = (to.0 as f64 / from.0 as f64).min(to.1 as f64 / from.1 as f64);
    let near = |v: f64, max: i32| if max as f64 - v < 4.0 { max } else { v.round() as i32 & !1 };
    let (w, h) = (near(from.0 as f64 * scale, to.0), near(from.1 as f64 * scale, to.1));
    let (x, y) = ((to.0 - w) / 2 & !1, (to.1 - h) / 2 & !1);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub struct Encoder {
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    wanted: u32,
    times: VecDeque<i64>,
    _manager: IMFDXGIDeviceManager,
}

impl Encoder {
    pub fn new(d3d: &ID3D11Device, size: (u32, u32), o: &Options) -> Result<Self> {
        let order = match o.codec.as_str() {
            "av1" => [MFVideoFormat_AV1, MFVideoFormat_HEVC, MFVideoFormat_H264],
            "h264" => [MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_AV1],
            _ => [MFVideoFormat_HEVC, MFVideoFormat_H264, MFVideoFormat_AV1],
        };
        let mut last = windows_core::Error::empty();
        for format in order {
            for transform in find(format).unwrap_or_default() {
                match Self::setup(transform, d3d, size, o, format) {
                    Ok(e) => return Ok(e),
                    Err(e) => last = e,
                }
            }
        }
        Err(last)
    }

    fn setup(transform: IMFTransform, d3d: &ID3D11Device, size: (u32, u32), o: &Options, format: windows_core::GUID) -> Result<Self> {
        unsafe {
            transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(d3d, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let codec: ICodecAPI = transform.cast()?;
            let set = |key: &windows_core::GUID, v: u32| {
                if let Err(e) = codec.SetValue(key, &VARIANT::from(v)) {
                    crate::log(&format!("Encoder: {key:?} = {v} geht nicht ({e})"));
                }
            };
            let bits = o.bits;
            let base = |sub: windows_core::GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pack(size.0, size.1))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pack(o.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let out = base(format)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bits)?;
            if format == MFVideoFormat_H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            transform.SetOutputType(0, &out, 0)?;
            transform.SetInputType(0, &base(MFVideoFormat_NV12)?, 0)?;
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
            set(&CODECAPI_AVEncCommonMeanBitRate, bits);
            set(&CODECAPI_AVEncCommonMaxBitRate, bits / 2 * 3);
            set(&CODECAPI_AVEncMPVGOPSize, o.fps);
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self { events: transform.cast()?, transform, wanted: 0, times: VecDeque::new(), _manager: manager })
        }
    }

    pub fn poll(&mut self, target: &Target) -> Result<()> {
        unsafe {
            while let Ok(event) = self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                let kind = event.GetType()?;
                if kind == METransformNeedInput.0 as u32 {
                    self.wanted += 1;
                } else if kind == METransformHaveOutput.0 as u32 {
                    self.take(target)?;
                }
            }
            Ok(())
        }
    }

    fn take(&mut self, target: &Target) -> Result<()> {
        unsafe {
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0;
            let done = self.transform.ProcessOutput(0, &mut out, &mut status);
            let sample = ManuallyDrop::take(&mut out[0].pSample);
            drop(ManuallyDrop::take(&mut out[0].pEvents));
            if let Err(e) = done {
                if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    return self.transform.SetOutputType(0, &self.transform.GetOutputAvailableType(0, 0)?, 0);
                }
                return Err(e);
            }
            let Some(sample) = sample else { return Ok(()) };
            let time = self.times.pop_front().unwrap_or(sample.GetSampleTime()?);
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let bytes: std::sync::Arc<[u8]> = std::slice::from_raw_parts(data, len as usize).into();
            buffer.Unlock()?;
            if target.kind.lock().unwrap().is_none() {
                *target.kind.lock().unwrap() = Some(MediaType(self.transform.GetOutputCurrentType(0)?));
            }
            target.ring.lock().unwrap().push(Packet { time, key, data: bytes });
            target.frames.fetch_add(1, Relaxed);
            Ok(())
        }
    }

    pub fn feed(&mut self, texture: &ID3D11Texture2D, time: i64, length: i64) -> Result<bool> {
        if self.wanted == 0 {
            return Ok(false);
        }
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(length)?;
            self.transform.ProcessInput(0, &sample, 0)?;
            self.times.push_back(time);
            self.wanted -= 1;
            Ok(true)
        }
    }
}

impl Encoder {
    pub fn drain(&mut self, target: &Target, count: u32) -> Result<()> {
        let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) };
        for _ in 0..2000 {
            self.poll(target)?;
            if target.frames.load(Relaxed) >= count {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(())
    }
}

pub struct Tall {
    base: Converter,
    small: (ID3D11Texture2D, ID3D11VideoProcessorOutputView),
    size: (i32, i32),
}

impl Tall {
    pub fn new(d3d: &ID3D11Device, context: &ID3D11DeviceContext, size: (i32, i32), mark: bool) -> Result<Self> {
        unsafe {
            let base = Converter::new(d3d, context, (1080, 1920), 60, true)?.with_mark(d3d, context, mark);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: 36,
                Height: 64,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let (mut t, mut view) = (None, None);
            d3d.CreateTexture2D(&desc, None, Some(&mut t))?;
            let t: ID3D11Texture2D = t.unwrap();
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
            base.video.CreateVideoProcessorOutputView(&t, &base.list, &desc, Some(&mut view))?;
            for i in 0..2 {
                base.context.VideoProcessorSetStreamAutoProcessingMode(&base.processor, i, false);
            }
            Ok(Self { base, small: (t, view.unwrap()), size })
        }
    }

    pub fn compose(&mut self, source: &ID3D11Texture2D, slice: u32) -> Result<ID3D11Texture2D> {
        unsafe {
            let b = &mut self.base;
            let input = |texture: &ID3D11Texture2D, slice: u32| -> Result<Option<ID3D11VideoProcessorInputView>> {
                let mut desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
                desc.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice };
                let mut view = None;
                b.video.CreateVideoProcessorInputView(texture, &b.list, &desc, Some(&mut view))?;
                Ok(view)
            };
            let middle = |ratio: f32| {
                let (w, h) = self.size;
                let cw = ((h as f32 * ratio) as i32 & !1).min(w);
                RECT { left: (w - cw) / 2 & !1, top: 0, right: ((w - cw) / 2 & !1) + cw, bottom: h }
            };
            let studio = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;
            let full = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
            let set = |stream: u32, space, cut: RECT, place: RECT| {
                b.context.VideoProcessorSetStreamColorSpace1(&b.processor, stream, space);
                b.context.VideoProcessorSetStreamSourceRect(&b.processor, stream, true, Some(&cut));
                b.context.VideoProcessorSetStreamDestRect(&b.processor, stream, true, Some(&place));
            };
            let stream = |view| D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(view), ..Default::default() };
            let tiny = RECT { left: 0, top: 0, right: 36, bottom: 64 };
            set(0, studio, middle(9.0 / 16.0), tiny);
            b.context.VideoProcessorSetOutputColorSpace1(&b.processor, full);
            let mut one = [stream(input(source, slice)?)];
            let first = b.context.VideoProcessorBlt(&b.processor, &self.small.1, 0, &one);
            ManuallyDrop::drop(&mut one[0].pInputSurface);
            first?;
            set(0, full, tiny, RECT { left: 0, top: 0, right: 1080, bottom: 1920 });
            set(1, studio, middle(4.0 / 3.0), RECT { left: 0, top: 555, right: 1080, bottom: 1365 });
            b.context.VideoProcessorSetOutputColorSpace1(&b.processor, studio);
            b.next = (b.next + 1) % b.textures.len();
            let (texture, view) = &b.textures[b.next];
            let mut two = [stream(input(&self.small.0, 0)?), stream(input(source, slice)?)];
            let second = b.context.VideoProcessorBlt(&b.processor, view, 0, &two);
            two.iter_mut().for_each(|s| ManuallyDrop::drop(&mut s.pInputSurface));
            if let Some(m) = &b.mark {
                m.draw(texture, 280, (1050, 1390))?;
            }
            second.map(|_| texture.clone())
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = MFShutdownObject(&self.transform);
        }
    }
}

fn find(format: windows_core::GUID) -> Result<Vec<IMFTransform>> {
    unsafe {
        let kind = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: format };
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&kind), &mut list, &mut count)?;
        let mut found = Vec::new();
        for i in 0..count as usize {
            if let Some(a) = std::ptr::read(list.add(i)) {
                if let Ok(t) = a.ActivateObject::<IMFTransform>() {
                    found.push(t);
                }
            }
        }
        CoTaskMemFree(Some(list as _));
        Ok(found)
    }
}

pub fn d3d() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context): (ID3D11Device, ID3D11DeviceContext) = (device.unwrap(), context.unwrap());
        let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok((device, context))
    }
}

pub fn output_size(source: (i32, i32), height: u32) -> (u32, u32) {
    let (w, h) = (source.0.max(16) as f64, source.1.max(16) as f64);
    let scale = (height as f64 / h).min(1.0);
    let even = |v: f64| ((v * scale / 2.0).round() as u32 * 2).max(16);
    (even(w), even(h))
}

pub struct Raw {
    pub size: (u32, u32),
    pub data: Vec<u8>,
}

pub struct Photo<'a> {
    pub wanted: &'a AtomicBool,
    pub done: &'a dyn Fn(Raw),
}

fn grab(device: &ID3D11Device, context: &ID3D11DeviceContext, source: &ID3D11Texture2D, cut: RECT) -> Result<Raw> {
    unsafe {
        let size = ((cut.right - cut.left) as u32, (cut.bottom - cut.top) as u32);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut t = None;
        device.CreateTexture2D(&desc, None, Some(&mut t))?;
        let t: ID3D11Texture2D = t.unwrap();
        let part = D3D11_BOX { left: cut.left as u32, top: cut.top as u32, front: 0, right: cut.right as u32, bottom: cut.bottom as u32, back: 1 };
        context.CopySubresourceRegion(&t, 0, 0, 0, 0, source, 0, Some(&part));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let row = size.0 as usize * 4;
        let mut data = Vec::with_capacity(row * size.1 as usize);
        for y in 0..size.1 as usize {
            data.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), row));
        }
        context.Unmap(&t, 0);
        Ok(Raw { size, data })
    }
}

pub fn record(hwnd: isize, screen: (i32, i32), o: &Options, target: &Target, photo: &Photo) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        let hwnd = HWND(hwnd as *mut _);
        let (device, context) = d3d()?;
        let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(5);
        let size = output_size(screen, o.height);
        let mut capture = Source::new(&device, &context, hwnd, o.fps)?;
        let mut converter = Converter::new(&device, &context, size, o.fps, false)?.with_mark(&device, &context, o.mark);
        let mut encoder = Encoder::new(&device, size, o)?;
        let timer = Timer::new()?;
        let step = SECOND / o.fps as i64;
        let (mut tick, mut picture, mut fresh) = (crate::now(), None, crate::now());
        while !target.stop.load(Relaxed) && IsWindow(Some(hwnd)).as_bool() {
            tick += step;
            let behind = crate::now() - tick;
            if behind > step * 4 {
                tick += behind / step * step;
            }
            timer.until(tick);
            if let Some((texture, client, _frame)) = capture.latest()? {
                if photo.wanted.swap(false, Relaxed) {
                    match grab(&device, &context, &texture, client) {
                        Ok(p) => (photo.done)(p),
                        Err(e) => crate::log(&format!("Foto: {e}")),
                    }
                }
                picture = Some(converter.convert(&texture, 0, client)?);
                fresh = tick;
            }
            encoder.poll(target)?;
            if let Some(p) = &picture
                && tick - fresh < SECOND
                && !encoder.feed(p, tick, step)?
            {
                target.dropped.fetch_add(1, Relaxed);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "braucht eine Grafikkarte"]
    fn mark_lies_on_the_picture() {
        let (device, context) = d3d().unwrap();
        let size = (2560u32, 1440u32);
        let grey = vec![110u8; (size.0 * size.1 * 4) as usize];
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: grey.as_ptr() as *const _, SysMemPitch: size.0 * 4, ..Default::default() };
        let all = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
        let mut luma = |wanted: bool| unsafe {
            desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0);
            let (mut source, mut copy) = (None, None);
            device.CreateTexture2D(&desc, Some(&data), Some(&mut source)).unwrap();
            let done = Converter::new(&device, &context, size, 60, false).unwrap().with_mark(&device, &context, wanted).convert(source.as_ref().unwrap(), 0, all).unwrap();
            (desc.Format, desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (DXGI_FORMAT_NV12, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            context.CopyResource(&copy, &done);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let y: Vec<u8> = (0..size.1 as usize).flat_map(|row| std::slice::from_raw_parts((map.pData as *const u8).add(row * map.RowPitch as usize), size.0 as usize).to_vec()).collect();
            context.Unmap(&copy, 0);
            y
        };
        let (plain, marked) = (luma(false), luma(true));
        if let Some(out) = std::env::var_os("KECKSREPLAY_ZEICHEN") {
            std::fs::write(out, &marked).unwrap();
        }
        let corner = |i: usize| i % 2560 > 2560 * 7 / 8 && i / 2560 < 90;
        assert!(plain.iter().zip(&marked).enumerate().all(|(i, (a, b))| corner(i) || a.abs_diff(*b) < 3));
        let (low, high) = marked.iter().enumerate().filter(|(i, _)| corner(*i)).fold((255, 0), |(l, h), (_, v)| (l.min(*v), h.max(*v)));
        assert!(low < plain[0] - 8 && high > plain[0] + 40 && high < 215, "{low} {} {high}", plain[0]);
    }

    #[test]
    fn cuts_the_game_out_of_the_screen() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let left = rect(-1920, 0, 0, 1080);
        assert_eq!(part(rect(-1920, 0, 0, 1080), left), Some(rect(0, 0, 1920, 1080)));
        assert_eq!(part(rect(-2000, 100, -1000, 800), left), Some(rect(0, 100, 920, 800)));
        assert_eq!(part(rect(0, 0, 1920, 1080), left), None);
        assert_eq!(part(rect(-10, 0, 1920, 1080), left), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(output_size((2560, 1440), 1080), (1920, 1080));
        assert_eq!(output_size((1920, 1080), 1440), (1920, 1080));
        assert_eq!(output_size((3440, 1440), 1080), (2580, 1080));
        let r = fit((1280, 960), (1920, 1080));
        assert_eq!((r.left, r.top, r.right, r.bottom), (240, 0, 1680, 1080));
        let r = fit((854, 480), (1920, 1080));
        assert_eq!((r.left, r.right, r.bottom), (0, 1920, 1080));
    }
}
