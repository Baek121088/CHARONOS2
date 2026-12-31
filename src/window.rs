//! Keeps Windows from drawing its own title bar on the window, which has none.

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
        // -1 changes the state, which the focus depends on, without painting.
        win::WM_NCACTIVATE => next(-1),
        win::WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => 0,
        win::WM_NCCALCSIZE if wparam != 0 => {
            // SAFETY: only reads the style of this window.
            let style = unsafe { win::GetWindowLongPtrW(window, win::GWL_STYLE) } as u32;
            if style & win::WS_CAPTION == 0 {
                // Full screen: the picture covers everything, also the place of the taskbar,
                // which would stay free for a window that was maximized before.
                0
            } else {
                next(lparam)
            }
        }
        _ => next(lparam),
    }
}
