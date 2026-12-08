//! Where the window's frame is on the desktop, and putting the next window
//! there, on Windows, which tells where the monitors are.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
    },
    System::Threading::{AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{
            BringWindowToTop, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
            GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindow,
            IsWindowVisible, IsZoomed, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongPtrW,
            SetWindowPos, ShowWindow, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
};

/// The foreground window captured right before unlocking the overlay, restored
/// on re-lock so focus returns cleanly to the game or application behind it.
static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);
/// The overlay's own HWND while open, so foreground capture never records it.
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// How much of the frame's top must show on a monitor to keep the window
/// where it was: about the title bar, by which it's moved.
const TITLE_BAR: i32 = 32;

/// What a monitor says of itself: its whole rectangle, and the work area
/// the taskbar leaves.
fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a MONITORINFO with its size set, as the call asks.
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info)
}

/// The window's frame, in the desktop's pixels.
fn frame(window: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    // SAFETY: only writes the rectangle passed.
    (unsafe { GetWindowRect(window, &mut frame) } != 0).then_some(frame)
}

/// The frame's top left corner while the window is neither maximized,
/// minimized, when Windows puts it far off screen, nor full screen, when
/// it covers its monitor.
pub fn read(window: HWND) -> Option<[i32; 2]> {
    // SAFETY: these only read the window's state; the handle is the
    // window's, alive while the window's thread runs this.
    if unsafe { IsIconic(window) != 0 || IsZoomed(window) != 0 } {
        return None;
    }
    let frame = frame(window)?;
    // SAFETY: as above.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let covers = monitor_info(monitor).is_some_and(|info| {
        let whole = info.rcMonitor;
        (frame.left, frame.top, frame.right, frame.bottom)
            == (whole.left, whole.top, whole.right, whole.bottom)
    });
    (!covers).then_some([frame.left, frame.top])
}

/// Puts a window not yet shown at `at`, unless its title bar would show on
/// no monitor there, as after one was unplugged: it stays where Windows
/// made it then. Either way it's shrunk to the work area of the monitor
/// it's on if it no longer fits there.
pub fn put(window: HWND, at: [i32; 2]) {
    let Some(made) = frame(window) else {
        return;
    };
    let (width, height) = (made.right - made.left, made.bottom - made.top);
    let rect = |height: i32| RECT {
        left: at[0],
        top: at[1],
        right: at[0].saturating_add(width),
        bottom: at[1].saturating_add(height),
    };
    // SAFETY: these only read the rectangle passed and the window's place.
    let (monitor, [x, y]) = unsafe {
        if MonitorFromRect(&rect(TITLE_BAR), MONITOR_DEFAULTTONULL).is_null() {
            (
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                [made.left, made.top],
            )
        } else {
            (MonitorFromRect(&rect(height), MONITOR_DEFAULTTONEAREST), at)
        }
    };
    let (width, height) = monitor_info(monitor).map_or((width, height), |info| {
        let work = info.rcWork;
        (
            width.min(work.right - work.left),
            height.min(work.bottom - work.top),
        )
    });
    // SAFETY: moves and sizes the window whose handle this is, from its
    // own thread.
    unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Returns the physical rectangle and DPI scale of the monitor where the
/// active foreground window (or mouse cursor) currently resides.
pub fn active_monitor() -> Option<yapfast_iced::MonitorRect> {
    // SAFETY: read-only Win32 queries for foreground window, cursor position,
    // monitor bounds, and effective DPI.
    unsafe {
        let mut cursor = POINT::default();
        let has_cursor = GetCursorPos(&mut cursor) != 0;
        let overlay = OVERLAY_HWND.load(Ordering::Relaxed) as HWND;
        let fg = GetForegroundWindow();
        let use_fg =
            !fg.is_null() && fg != overlay && IsWindowVisible(fg) != 0 && IsIconic(fg) == 0 && {
                let mut pid = 0u32;
                GetWindowThreadProcessId(fg, &mut pid);
                pid != GetCurrentProcessId()
            };
        let monitor = if use_fg {
            MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
        } else if has_cursor {
            MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST)
        };
        let info = monitor_info(monitor)?;
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        let scale = if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
            && dpi_x > 0
        {
            dpi_x as f32 / 96.0
        } else {
            1.0
        };
        let r = info.rcMonitor;
        Some(yapfast_iced::MonitorRect {
            x: r.left,
            y: r.top,
            width: (r.right - r.left).max(320),
            height: (r.bottom - r.top).max(240),
            scale,
        })
    }
}

/// Records the currently focused window before unlocking or opening the
/// overlay so re-locking returns input focus to it.
pub fn capture_overlay_foreground() {
    // SAFETY: GetForegroundWindow only reads the current foreground HWND.
    let fg = unsafe { GetForegroundWindow() };
    let overlay = OVERLAY_HWND.load(Ordering::Relaxed) as HWND;
    if !fg.is_null() && fg != overlay {
        PREV_FOREGROUND.store(fg as isize, Ordering::Relaxed);
    }
}

/// Restores focus to the window that was active before the overlay unlocked.
pub fn restore_overlay_foreground() {
    let prev = PREV_FOREGROUND.swap(0, Ordering::Relaxed) as HWND;
    if prev.is_null() {
        return;
    }
    // SAFETY: validates the HWND with IsWindow before attempting to restore focus.
    unsafe {
        if IsWindow(prev) != 0 {
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_null() {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            } else {
                0
            };
            let prev_tid = GetWindowThreadProcessId(prev, std::ptr::null_mut());
            let attached_fg =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            let attached_prev = prev_tid != 0
                && prev_tid != cur_tid
                && prev_tid != fg_tid
                && AttachThreadInput(cur_tid, prev_tid, 1) != 0;
            let _ = SetForegroundWindow(prev);
            if attached_prev {
                let _ = AttachThreadInput(cur_tid, prev_tid, 0);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, 0);
            }
        }
    }
}

/// Applies out-of-process Win32 overlay styles, Z-order, optional monitor
/// bounds, and focus transitions for locked (click-through HUD) vs unlocked
/// (interactive edit mode).
pub fn configure_overlay_window(hwnd: HWND, locked: bool, rect: Option<[i32; 4]>) {
    OVERLAY_HWND.store(hwnd as isize, Ordering::Relaxed);
    // SAFETY: `hwnd` belongs to our live iced overlay window on its thread.
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex |= WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW;
        ex &= !WS_EX_APPWINDOW;
        if locked {
            ex |= WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
        } else {
            ex &= !(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE);
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);

        let (x, y, w, h, geom_flags) = match rect {
            Some([x, y, w, h]) => (x, y, w, h, 0),
            None => (0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE),
        };
        if locked {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                geom_flags | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            restore_overlay_foreground();
        } else {
            let fg = GetForegroundWindow();
            if !fg.is_null() && fg != hwnd && PREV_FOREGROUND.load(Ordering::Relaxed) == 0 {
                PREV_FOREGROUND.store(fg as isize, Ordering::Relaxed);
            }
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                geom_flags | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            ShowWindow(hwnd, SW_SHOW);
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_null() && fg != hwnd {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            } else {
                0
            };
            let attached =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(fg_tid, cur_tid, 1) != 0;
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            if attached {
                let _ = AttachThreadInput(fg_tid, cur_tid, 0);
            }
        }
    }
}
