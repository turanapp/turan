use std::io;

use gpui::{Window, WindowBackgroundAppearance};
use objc2::{
    MainThreadMarker, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Add the system material behind GPUI's transparent renderer. Resolve the
/// class at runtime so older macOS versions retain GPUI's native blur.
pub fn install(window: &Window) -> io::Result<()> {
    let _main = MainThreadMarker::new().ok_or_else(|| io::Error::other("Not on main thread"))?;
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Ok(());
    };
    // The platform handle borrows this NSView from the live GPUI window.
    let renderer = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let content =
        unsafe { renderer.superview() }.ok_or_else(|| io::Error::other("No content view"))?;
    content.setWantsLayer(true);
    let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&content, layer] };
    if let Some(layer) = layer {
        unsafe {
            let _: () = msg_send![&layer, setCornerRadius: 22.0_f64];
            let _: () = msg_send![&layer, setMasksToBounds: true];
        }
    }
    let Some(class) = AnyClass::get(c"NSGlassEffectView") else {
        return Ok(());
    };
    let frame = content.bounds();
    let glass: Retained<NSView> = unsafe {
        let allocated: objc2::rc::Allocated<NSView> = msg_send![class, alloc];
        msg_send![allocated, initWithFrame: frame]
    };
    glass.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    // Regular material keeps text readable over both light and dark desktops.
    unsafe {
        let _: () = msg_send![&glass, setStyle: 0_isize];
        let _: () = msg_send![&glass, setCornerRadius: 22.0_f64];
        let _: () =
            msg_send![&content, addSubview: &*glass, positioned: -1_isize, relativeTo: renderer];
        // AppKit manages the content's placement and contrast within the glass.
        // The renderer itself stays alive, preserving GPUI's native handle.
        let _: () = msg_send![&glass, setContentView: renderer];
    }
    // The superview retains the glass. Remove GPUI's fallback blur to avoid
    // stacking two native materials over the same backdrop.
    window.set_background_appearance(WindowBackgroundAppearance::Transparent);
    Ok(())
}
