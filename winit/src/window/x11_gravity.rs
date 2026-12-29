#![allow(unsafe_code)]

use crate::runtime::window::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use x11_dl::xlib;

/// Configures `bit_gravity = NorthWestGravity` on an X11 window so the X
/// server keeps existing window pixels anchored at the top-left corner while a
/// resize frame is being rendered, instead of discarding them (`ForgetGravity`)
/// and flashing the background between `ConfigureNotify` and Vulkan present.
pub(crate) fn set_north_west_gravity(window: &winit::window::Window) {
    let Ok(win_handle) = window.window_handle() else {
        return;
    };
    let Ok(disp_handle) = window.display_handle() else {
        return;
    };

    let (RawWindowHandle::Xlib(xlib_window), RawDisplayHandle::Xlib(xlib_disp)) =
        (win_handle.as_raw(), disp_handle.as_raw())
    else {
        return;
    };

    let Some(display) = xlib_disp.display else {
        return;
    };

    let Ok(xlib) = xlib::Xlib::open() else {
        return;
    };

    unsafe {
        let mut attrs: xlib::XSetWindowAttributes = std::mem::zeroed();
        attrs.bit_gravity = xlib::NorthWestGravity;

        let _ = (xlib.XChangeWindowAttributes)(
            display.as_ptr().cast(),
            xlib_window.window,
            xlib::CWBitGravity,
            &mut attrs,
        );
        let _ = (xlib.XFlush)(display.as_ptr().cast());
    }
}
