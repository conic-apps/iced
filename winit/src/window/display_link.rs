#![allow(unsafe_code)]

use std::cell::Cell;
use std::sync::{Arc, Weak};

use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::NSView;
use objc2_foundation::{
    NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes,
};
use objc2_quartz_core::CADisplayLink;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Keep the display link alive for ~250ms at 120Hz after the last requested
/// frame so ProMotion does not ramp down between rapid pointer/trackpad bursts.
const IDLE_GRACE_TICKS: u8 = 30;

struct TargetIvars {
    window: Weak<winit::window::Window>,
    needed: Cell<bool>,
    idle_ticks: Cell<u8>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct DisplayLinkTarget;

    unsafe impl NSObjectProtocol for DisplayLinkTarget {}

    impl DisplayLinkTarget {
        #[unsafe(method(tick:))]
        fn tick(&self, display_link: &CADisplayLink) {
            let Some(window) = self.ivars().window.upgrade() else {
                display_link.invalidate();
                return;
            };

            if self.ivars().needed.replace(false) {
                self.ivars().idle_ticks.set(0);
                window.request_redraw();
            } else {
                let idle = self.ivars().idle_ticks.get().saturating_add(1);
                self.ivars().idle_ticks.set(idle);
                if idle >= IDLE_GRACE_TICKS {
                    display_link.setPaused(true);
                }
            }
        }
    }
);

impl DisplayLinkTarget {
    fn new(
        mtm: MainThreadMarker,
        window: Weak<winit::window::Window>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars {
            window,
            needed: Cell::new(false),
            idle_ticks: Cell::new(0),
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// Paces continuous redraws against the window's screen refresh via
/// `CADisplayLink` on macOS 14+, keeping ProMotion displays at their full
/// refresh rate without blocking the main thread in `nextDrawable`.
pub(crate) struct DisplayLink {
    target: Retained<DisplayLinkTarget>,
    link: Retained<CADisplayLink>,
}

impl DisplayLink {
    pub(crate) fn try_new(window: &Arc<winit::window::Window>) -> Option<Self> {
        // `-[NSView displayLinkWithTarget:selector:]` was added in macOS 14.0.
        if !AnyClass::get(c"NSView")?
            .responds_to(sel!(displayLinkWithTarget:selector:))
        {
            return None;
        }

        let mtm = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };

        let ns_view: &NSView =
            unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let target = DisplayLinkTarget::new(mtm, Arc::downgrade(window));
        let link = unsafe {
            ns_view.displayLinkWithTarget_selector(&target, sel!(tick:))
        };

        unsafe {
            link.addToRunLoop_forMode(
                &NSRunLoop::mainRunLoop(),
                NSRunLoopCommonModes,
            );
        }
        link.setPaused(true);

        Some(Self { target, link })
    }

    /// Requests a redraw on the next display refresh vblank.
    pub(crate) fn request_next_frame(&self) {
        self.target.ivars().needed.set(true);
        self.target.ivars().idle_ticks.set(0);
        if self.link.isPaused() {
            self.link.setPaused(false);
        }
    }

    /// Clears a queued vblank redraw once the window has already been redrawn
    /// synchronously (for example by AppKit's `drawRect:` during a live resize).
    pub(crate) fn clear_pending(&self) {
        self.target.ivars().needed.set(false);
    }
}

impl Drop for DisplayLink {
    fn drop(&mut self) {
        self.link.invalidate();
    }
}
