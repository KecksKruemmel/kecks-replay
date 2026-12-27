use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{Interface, w};

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn main() -> windows_core::Result<()> {
    let a: Vec<i32> = std::env::args().skip(1).filter_map(|v| v.parse().ok()).collect();
    let (x, y, wide, high, secs, sync) = (a[0], a[1], a[2], a[3], a[4], a[5]);
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("KecksTestbild"), ..Default::default() };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(WS_EX_NOACTIVATE, w!("KecksTestbild"), w!("Kecks Testbild"), WS_POPUP, x, y, wide, high, None, None, None, None)?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        println!("{} {}", hwnd.0 as isize, std::process::id());
        let desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC { Width: wide as u32, Height: high as u32, Format: DXGI_FORMAT_B8G8R8A8_UNORM, ..Default::default() },
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let (mut chain, mut device, mut context) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&desc), Some(&mut chain), Some(&mut device), None, Some(&mut context))?;
        let (chain, device, context) = (chain.unwrap(), device.unwrap(), context.unwrap().cast::<ID3D11DeviceContext1>()?);
        let begin = std::time::Instant::now();
        let mut n = 0u32;
        while begin.elapsed().as_secs_f32() < secs as f32 {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            let back: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut view = None;
            device.CreateRenderTargetView(&back, None, Some(&mut view))?;
            let view: ID3D11RenderTargetView = view.unwrap();
            context.ClearRenderTargetView(&view, &[0.1, 0.05, 0.15, 1.0]);
            for bit in 0..16 {
                let on = n >> bit & 1 == 1;
                let c = if on { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] };
                let s = wide / 16;
                context.ClearView(&view, &c, Some(&[RECT { left: bit * s, top: high / 2, right: (bit + 1) * s, bottom: high / 2 + s }]));
            }
            let px = (n as i32 * 7) % wide;
            context.ClearView(&view, &[1.0, 0.7, 0.4, 1.0], Some(&[RECT { left: px, top: high / 8, right: (px + 60).min(wide), bottom: high / 4 }]));
            chain.Present(sync as u32, DXGI_PRESENT(0)).ok()?;
            n += 1;
        }
        eprintln!("{} Bilder je s", (n as f32 / begin.elapsed().as_secs_f32()).round());
    }
    Ok(())
}
