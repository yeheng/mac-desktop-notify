use super::*;
use windows_sys::Win32::{
    Foundation::GlobalFree,
    Graphics::Gdi::*,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::Input::KeyboardAndMouse::EnableWindow,
};

const CF_UNICODETEXT: u32 = 13;

pub(super) fn hwnd_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

pub(super) fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        SetWindowTextW(hwnd, wide(text).as_ptr());
    }
}

pub(super) fn enable(hwnd: HWND, on: bool) {
    unsafe {
        EnableWindow(hwnd, i32::from(on));
    }
}

pub(super) fn show(hwnd: HWND, on: bool) {
    unsafe {
        ShowWindow(hwnd, if on { SW_SHOW } else { SW_HIDE });
    }
}

pub(super) fn send(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, w, l) }
}

pub(super) fn control_ex(
    parent: HWND,
    class: &str,
    id: i32,
    text: &str,
    style: u32,
    ex_style: u32,
    rect: (i32, i32, i32, i32),
) -> HWND {
    unsafe {
        let hwnd = CreateWindowExW(
            ex_style,
            wide(class).as_ptr(),
            wide(text).as_ptr(),
            WS_CHILD | style,
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            parent,
            id as _,
            GetModuleHandleW(null()),
            null(),
        );
        SendMessageW(hwnd, WM_SETFONT, GetStockObject(DEFAULT_GUI_FONT) as _, 1);
        hwnd
    }
}

pub(super) fn control(
    parent: HWND,
    class: &str,
    id: i32,
    text: &str,
    style: u32,
    rect: (i32, i32, i32, i32),
) -> HWND {
    let ex = if matches!(class, "EDIT" | "LISTBOX") {
        WS_EX_CLIENTEDGE
    } else {
        0
    };
    control_ex(parent, class, id, text, style, ex, rect)
}

pub(super) fn clipboard(text: &str) {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return;
        }
        EmptyClipboard();
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let handle = GlobalAlloc(GMEM_MOVEABLE, units.len() * size_of::<u16>());
        if !handle.is_null() {
            let ptr = GlobalLock(handle) as *mut u16;
            if ptr.is_null() {
                GlobalFree(handle);
            } else {
                std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
                GlobalUnlock(handle);
                if SetClipboardData(CF_UNICODETEXT, handle).is_null() {
                    GlobalFree(handle);
                }
            }
        }
        CloseClipboard();
    }
}

/// COLORREF is 0x00bbggrr.
pub(super) const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub(super) fn fill(hdc: HDC, rect: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, rect, brush);
        DeleteObject(brush);
    }
}

pub(super) fn draw_text(
    hdc: HDC,
    text: &str,
    rect: &mut RECT,
    font: HFONT,
    color: u32,
    flags: u32,
) {
    unsafe {
        SelectObject(hdc, font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, color);
        DrawTextW(hdc, wide(text).as_ptr(), -1, rect, flags);
    }
}

/// A copy of the stock GUI font with the requested height/weight. Caller owns it.
pub(super) fn make_font(height: i32, weight: i32) -> HFONT {
    unsafe {
        let mut lf: LOGFONTW = std::mem::zeroed();
        GetObjectW(
            GetStockObject(DEFAULT_GUI_FONT),
            size_of::<LOGFONTW>() as i32,
            (&mut lf as *mut LOGFONTW).cast(),
        );
        if height != 0 {
            lf.lfHeight = height;
        }
        lf.lfWeight = weight;
        CreateFontIndirectW(&lf)
    }
}

pub(super) fn bold_font() -> HFONT {
    make_font(0, 700)
}

pub(super) fn sys_color(which: i32) -> u32 {
    unsafe { GetSysColor(which) }
}
