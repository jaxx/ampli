//! The pointer as the system sees it now, for moving windows.
//!
//! A window's own cursor events give positions relative to the window as it was when the event
//! was made. After the app was held up (a modal dialog open on its thread), a backlog of them
//! arrives at once; dragging by them would move the windows a step further for each, far off
//! the screen. Where the system can be asked directly, drags use its answer instead.

use winit::dpi::PhysicalPosition;

/// The pointer on the screen, in physical pixels; `None` where the system can't tell.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn position() -> Option<PhysicalPosition<f64>> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: `point` is a valid place for the answer.
    let ok = unsafe { GetCursorPos(&mut point) } != 0;
    ok.then(|| PhysicalPosition::new(f64::from(point.x), f64::from(point.y)))
}

#[cfg(not(windows))]
pub fn position() -> Option<PhysicalPosition<f64>> {
    None
}

/// Whether the left (primary) button is held down now; `None` where the system can't tell.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn left_button_down() -> Option<bool> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: plain queries without pointers.
    let state = unsafe {
        // This asks for physical buttons: with the buttons swapped, the primary one is the right.
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(button))
    };
    Some(state < 0)
}

#[cfg(not(windows))]
pub fn left_button_down() -> Option<bool> {
    None
}
