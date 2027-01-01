//! Keeps Windows from drawing its own title bar on the window, which has none.

use eframe::egui::{Rect, pos2};

// Only the root window is subclassed on this UI thread. Keep native hit testing
// independent of egui locks, including during a synchronous Windows move loop.
thread_local! {
    static CAPTION: std::cell::Cell<[Rect; 2]> = const { std::cell::Cell::new([Rect::NOTHING; 2]) };
}

pub fn clear_caption() {
    CAPTION.set([Rect::NOTHING; 2]);
}

pub fn set_caption(area: Rect, menus: Rect, controls_left: f32, scale: f32) {
    let pixels = |rect: Rect| Rect::from_min_max(rect.min * scale, rect.max * scale);
    CAPTION.set([
        pixels(area.with_max_x(menus.left())),
        pixels(area.with_min_x(menus.right()).with_max_x(controls_left)),
    ]);
}

#[cfg(windows)]
fn caption_hit(window: windows_sys::Win32::Foundation::HWND, packed: isize) -> bool {
    use windows_sys::Win32::Foundation::POINT;
    // Windows packs signed screen coordinates, including on monitors above or left of the primary.
    let mut point = POINT {
        x: packed as i16 as i32,
        y: (packed >> 16) as i16 as i32,
    };
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    // SAFETY: the subclass receives a live HWND and point is writable for the call.
    if unsafe { ScreenToClient(window, &mut point) } == 0 {
        return false;
    }
    let pos = pos2(point.x as f32, point.y as f32);
    CAPTION.get().iter().any(|rect| rect.contains(pos))
}

#[cfg(not(windows))]
pub fn keep_frameless(_: &eframe::CreationContext<'_>) {}

#[cfg(windows)]
pub fn keep_frameless(creation: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    let Ok(RawWindowHandle::Win32(window)) = creation.window_handle().map(|handle| handle.as_raw())
    else {
        return;
    };
    // SAFETY: the window belongs to this thread, and `frameless` needs no data of its own.
    unsafe { SetWindowSubclass(window.hwnd.get() as _, Some(frameless), 1, 0) };
}

/// Answers the messages that make Windows paint a classic title bar. That one would show wherever
/// the picture doesn't cover the window, as in full screen entered from a maximized window.
#[cfg(windows)]
unsafe extern "system" fn frameless(
    window: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    _: usize,
    _: usize,
) -> isize {
    use windows_sys::Win32::UI::{Shell::DefSubclassProc, WindowsAndMessaging as win};
    // Two messages without a public name, sent when the visual style redraws a title bar.
    const DRAW_CAPTION: u32 = 0xae;
    const DRAW_FRAME: u32 = 0xaf;
    // SAFETY: the values come from Windows and are passed on to the next handler.
    let next = |lparam| unsafe { DefSubclassProc(window, message, wparam, lparam) };
    match message {
        // Let Windows capture the initiating mouse, pen or touch contact before
        // the next video frame. Do not replace resize borders or system controls.
        win::WM_NCHITTEST => {
            let hit = next(lparam);
            if hit == win::HTCLIENT as isize && caption_hit(window, lparam) {
                win::HTCAPTION as isize
            } else {
                hit
            }
        }
        // -1 changes the state, which the focus depends on, without painting.
        win::WM_NCACTIVATE => next(-1),
        win::WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => 0,
        win::WM_NCCALCSIZE if wparam != 0 => {
            // SAFETY: only reads the style of this window.
            let style = unsafe { win::GetWindowLongPtrW(window, win::GWL_STYLE) } as u32;
            if style & win::WS_CAPTION == 0 {
                // Full screen: the picture covers everything, also the place of the taskbar,
                // which would stay free for a window that was maximized before. All but one line:
                // drivers show a window that fills the screen on their own, past the desktop,
                // and the picture then flashes black while a video plays.
                // SAFETY: with a wparam, Windows passes these parameters to be changed.
                unsafe { (*(lparam as *mut win::NCCALCSIZE_PARAMS)).rgrc[0].bottom -= 1 };
                0
            } else {
                next(lparam)
            }
        }
        _ => next(lparam),
    }
}

/// Let what is behind the windows of the program show through.
#[cfg(windows)]
pub fn opacity(frame: &eframe::Frame, percent: u8) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*};
    let Ok(RawWindowHandle::Win32(handle)) = frame.window_handle().map(|h| h.as_raw()) else {
        return false;
    };
    let main = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    if !set_opacity(main, percent) {
        return false;
    }
    /// The detached panels belong to the main window.
    unsafe extern "system" fn panel(
        window: windows_sys::Win32::Foundation::HWND,
        about: isize,
    ) -> i32 {
        // SAFETY: `about` is the pair below, which outlives the enumeration.
        let (main, percent) =
            unsafe { *(about as *const (windows_sys::Win32::Foundation::HWND, u8)) };
        // SAFETY: only asks about a window of this thread.
        if window != main && unsafe { GetWindow(window, GW_OWNER) } == main {
            set_opacity(window, percent);
        }
        1
    }
    let about = (main, percent);
    // SAFETY: the callback is only called during this call.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(panel), &raw const about as isize);
    }
    true
}

#[cfg(windows)]
fn set_opacity(window: windows_sys::Win32::Foundation::HWND, percent: u8) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as win;
    let layered = win::WS_EX_LAYERED as isize;
    let alpha = ((u16::from(percent.clamp(30, 100)) * 255 + 50) / 100) as u8;
    // SAFETY: a live top-level window of the calling thread, whose attributes are changed.
    unsafe {
        let style = win::GetWindowLongPtrW(window, win::GWL_EXSTYLE);
        let on = style & layered != 0;
        if percent >= 100 {
            if on {
                win::SetWindowLongPtrW(window, win::GWL_EXSTYLE, style & !layered);
            }
            return true;
        }
        let (mut now, mut flags) = (0, 0);
        if on
            && win::GetLayeredWindowAttributes(window, std::ptr::null_mut(), &mut now, &mut flags)
                != 0
            && flags & win::LWA_ALPHA != 0
            && now == alpha
        {
            return true;
        }
        win::SetWindowLongPtrW(window, win::GWL_EXSTYLE, style | layered);
        if win::SetLayeredWindowAttributes(window, 0, alpha, win::LWA_ALPHA) == 0 {
            win::SetWindowLongPtrW(window, win::GWL_EXSTYLE, style);
            return false;
        }
    }
    true
}
