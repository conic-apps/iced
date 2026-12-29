#![allow(unsafe_code)]

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSView, NSWindowDidEndLiveResizeNotification,
    NSWindowWillStartLiveResizeNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct ObserverIvars {
    active: Cell<bool>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = ObserverIvars]
    struct LiveResizeTarget;

    unsafe impl NSObjectProtocol for LiveResizeTarget {}

    impl LiveResizeTarget {
        #[unsafe(method(willStartLiveResize:))]
        fn will_start_live_resize(&self, _notification: &NSNotification) {
            self.ivars().active.set(true);
        }

        #[unsafe(method(didEndLiveResize:))]
        fn did_end_live_resize(&self, _notification: &NSNotification) {
            self.ivars().active.set(false);
        }
    }
);

impl LiveResizeTarget {
    fn new(mtm: MainThreadMarker, active: bool) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ObserverIvars {
            active: Cell::new(active),
        });
        unsafe { msg_send![super(this), init] }
    }
}

/// Tracks AppKit's exact interactive live-resize bracket for a single
/// `NSWindow` via `NSWindowWillStartLiveResizeNotification` and
/// `NSWindowDidEndLiveResizeNotification`.
///
/// Unlike heuristics based on `Resized` / `Moved` events and quiet timers,
/// these notifications fire before the first size step of a border drag, stay
/// active if the user pauses mid-drag, never fire on pure window moves, and
/// end immediately on mouse release.
pub(crate) struct LiveResizeObserver {
    target: Retained<LiveResizeTarget>,
}

impl LiveResizeObserver {
    pub(crate) fn try_new(window: &winit::window::Window) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };

        let ns_view: &NSView =
            unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let ns_window = ns_view.window()?;
        let target = LiveResizeTarget::new(mtm, ns_window.inLiveResize());

        let center = NSNotificationCenter::defaultCenter();
        let window_obj: &AnyObject = &ns_window;

        unsafe {
            center.addObserver_selector_name_object(
                &target,
                sel!(willStartLiveResize:),
                Some(NSWindowWillStartLiveResizeNotification),
                Some(window_obj),
            );
            center.addObserver_selector_name_object(
                &target,
                sel!(didEndLiveResize:),
                Some(NSWindowDidEndLiveResizeNotification),
                Some(window_obj),
            );
        }

        Some(Self { target })
    }

    pub(crate) fn is_active(&self) -> bool {
        self.target.ivars().active.get()
    }
}

impl Drop for LiveResizeObserver {
    fn drop(&mut self) {
        let center = NSNotificationCenter::defaultCenter();
        unsafe {
            center.removeObserver(&self.target);
        }
    }
}
