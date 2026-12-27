use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::DROPFILES;
use windows_core::Result;

pub fn copy(path: &Path) -> Result<()> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let head = size_of::<DROPFILES>();
    unsafe {
        let mut tries = 0;
        while let Err(e) = OpenClipboard(None) {
            tries += 1;
            if tries == 15 {
                return Err(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let put = || -> Result<()> {
            let memory = GlobalAlloc(GMEM_MOVEABLE, head + name.len() * 2)?;
            let to = GlobalLock(memory) as *mut u8;
            (to as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() });
            std::ptr::copy_nonoverlapping(name.as_ptr() as *const u8, to.add(head), name.len() * 2);
            let _ = GlobalUnlock(memory);
            EmptyClipboard()?;
            SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(memory.0))).map(|_| ()).inspect_err(|_| {
                let _ = GlobalFree(Some(memory));
            })
        };
        let done = put();
        let _ = CloseClipboard();
        done
    }
}
