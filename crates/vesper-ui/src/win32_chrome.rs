use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    SendMessageW, WM_NCLBUTTONDOWN,
};

/// Edge/corner resize direction for frameless ("headless") window chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl ResizeEdge {
    fn to_win32_hittest(self) -> usize {
        match self {
            Self::North => HTTOP as usize,
            Self::South => HTBOTTOM as usize,
            Self::East => HTRIGHT as usize,
            Self::West => HTLEFT as usize,
            Self::NorthEast => HTTOPRIGHT as usize,
            Self::NorthWest => HTTOPLEFT as usize,
            Self::SouthEast => HTBOTTOMRIGHT as usize,
            Self::SouthWest => HTBOTTOMLEFT as usize,
        }
    }
}

/// Initiate native OS drag-resizing on a borderless Win32 window.
pub fn begin_edge_resize(handle: &impl HasWindowHandle, edge: ResizeEdge) {
    let Ok(wh) = handle.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(win32) = wh.as_raw() {
        let hwnd = HWND(win32.hwnd.get() as *mut _);
        unsafe {
            let _ = ReleaseCapture();
            let _ = SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                Some(WPARAM(edge.to_win32_hittest())),
                Some(LPARAM(0)),
            );
        }
    }
}
