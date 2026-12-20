use crate::command_icons::Symbol;
use std::{io, ptr, sync::Arc};

use accessibility_sys::*;
use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    dictionary::CFDictionary,
    string::CFString,
};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSRunningApplication, NSScreen, NSView, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

pub struct OutsideClickMonitor(Vec<objc2::rc::Retained<objc2::runtime::AnyObject>>);

impl Drop for OutsideClickMonitor {
    fn drop(&mut self) {
        for monitor in &self.0 {
            unsafe { objc2_app_kit::NSEvent::removeMonitor(monitor) };
        }
    }
}

pub fn observe_outside_clicks(
    window: &gpui::Window,
) -> io::Result<(
    OutsideClickMonitor,
    futures::channel::mpsc::UnboundedReceiver<()>,
)> {
    use objc2_app_kit::{NSEvent, NSEventMask};
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(io::Error::other("Turan’s native window is unavailable."));
    };
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let native = view
        .window()
        .ok_or_else(|| io::Error::other("No native window"))?;
    // Space changes can deactivate a panel without an outside click.
    native.setHidesOnDeactivate(false);
    let number = native.windowNumber();
    let (sender, receiver) = futures::channel::mpsc::unbounded();
    let mask =
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let external_sender = sender.clone();
    let global = block2::RcBlock::new(move |_: std::ptr::NonNull<NSEvent>| {
        let _ = external_sender.unbounded_send(());
    });
    let local = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
        if unsafe { event.as_ref() }.windowNumber() != number {
            let _ = sender.unbounded_send(());
        }
        event.as_ptr()
    });
    let mut monitors = Vec::new();
    if let Some(token) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global) {
        monitors.push(token);
    }
    if let Some(token) =
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) }
    {
        monitors.push(token);
    }
    if monitors.len() != 2 {
        drop(OutsideClickMonitor(monitors));
        return Err(io::Error::other("Couldn't monitor outside clicks."));
    }
    Ok((OutsideClickMonitor(monitors), receiver))
}

#[derive(Clone)]
pub struct WindowManagement {
    target: Option<i32>,
    screens: Arc<[Screen]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn from_screen(rect: NSRect, desktop_top: f64) -> Self {
        Self {
            x: rect.origin.x,
            y: desktop_top - rect.origin.y - rect.size.height,
            w: rect.size.width,
            h: rect.size.height,
        }
    }

    fn overlap(self, other: Self) -> f64 {
        let width = (self.x + self.w).min(other.x + other.w) - self.x.max(other.x);
        let height = (self.y + self.h).min(other.y + other.h) - self.y.max(other.y);
        width.max(0.) * height.max(0.)
    }

    fn center_distance(self, other: Self) -> f64 {
        (self.x + self.w / 2. - other.x - other.w / 2.)
            .hypot(self.y + self.h / 2. - other.y - other.h / 2.)
    }

    fn fit(self, bounds: Self) -> Self {
        let w = self.w.min(bounds.w);
        let h = self.h.min(bounds.h);
        Self {
            x: self.x.clamp(bounds.x, bounds.x + bounds.w - w),
            y: self.y.clamp(bounds.y, bounds.y + bounds.h - h),
            w,
            h,
        }
    }
}

struct Screen {
    name: String,
    frame: Rect,
    usable: Rect,
}

#[derive(Clone, Copy)]
enum Command {
    Tile(u8, u8, u8, u8, u8),
    Center,
    Width,
    Height,
    RelativeScreen(isize),
    Screen(usize),
}

use Command::*;
const COMMANDS: &[(&str, &str, Command)] = &[
    ("left-half", "Left Half", Tile(0, 0, 1, 2, 2)),
    ("right-half", "Right Half", Tile(1, 0, 1, 2, 2)),
    ("top-half", "Top Half", Tile(0, 0, 2, 1, 2)),
    ("bottom-half", "Bottom Half", Tile(0, 1, 2, 1, 2)),
    ("top-left-quarter", "Top Left Quarter", Tile(0, 0, 1, 1, 2)),
    (
        "top-right-quarter",
        "Top Right Quarter",
        Tile(1, 0, 1, 1, 2),
    ),
    (
        "bottom-left-quarter",
        "Bottom Left Quarter",
        Tile(0, 1, 1, 1, 2),
    ),
    (
        "bottom-right-quarter",
        "Bottom Right Quarter",
        Tile(1, 1, 1, 1, 2),
    ),
    ("left-third", "Left Third", Tile(0, 0, 1, 3, 3)),
    ("center-third", "Center Third", Tile(1, 0, 1, 3, 3)),
    ("right-third", "Right Third", Tile(2, 0, 1, 3, 3)),
    (
        "center-two-thirds",
        "Center Two Thirds",
        Tile(1, 0, 4, 6, 6),
    ),
    ("top-two-thirds", "Top Two Thirds", Tile(0, 0, 3, 2, 3)),
    ("bottom-third", "Bottom Third", Tile(0, 2, 3, 1, 3)),
    (
        "bottom-center-sixth",
        "Bottom Center Sixth",
        Tile(2, 3, 2, 3, 6),
    ),
    (
        "last-three-fourths",
        "Last Three Fourths",
        Tile(1, 0, 3, 4, 4),
    ),
    ("maximize", "Maximize", Tile(0, 0, 1, 1, 1)),
    ("maximize-width", "Maximize Width", Width),
    ("maximize-height", "Maximize Height", Height),
    ("center-window", "Center Window", Center),
    (
        "move-to-next-display",
        "Move to Next Display",
        RelativeScreen(1),
    ),
    (
        "move-to-previous-display",
        "Move to Previous Display",
        RelativeScreen(-1),
    ),
];

pub fn frontmost_pid() -> Option<i32> {
    let pid = NSWorkspace::sharedWorkspace()
        .frontmostApplication()?
        .processIdentifier();
    (pid > 0 && pid as u32 != std::process::id()).then_some(pid)
}

pub fn center_launcher(window: &gpui::Window) -> io::Result<()> {
    let main = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("Turan’s window is unavailable."))?;
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err(io::Error::other("Turan’s native window is unavailable."));
    };
    // GPUI's AppKit handle borrows the NSView from this live window.
    let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let native = view
        .window()
        .ok_or_else(|| io::Error::other("Turan’s native window is unavailable."))?;
    let screen = native
        .screen()
        .or_else(|| NSScreen::mainScreen(main))
        .ok_or_else(|| io::Error::other("No display is available."))?;
    native.setFrameOrigin(centered_origin(native.frame().size, screen.visibleFrame()));
    Ok(())
}

fn centered_origin(size: NSSize, visible: NSRect) -> NSPoint {
    NSPoint::new(
        (visible.origin.x + (visible.size.width - size.width) / 2.).round(),
        (visible.origin.y + (visible.size.height - size.height) / 2.).round(),
    )
}

impl WindowManagement {
    pub fn capture(target: Option<i32>) -> Self {
        let mut screens = Vec::new();
        if let Some(main_thread) = MainThreadMarker::new() {
            let all = NSScreen::screens(main_thread);
            if all.count() > 0 {
                // AppKit's origin is bottom-left. AX uses the primary display's top-left.
                let primary = all.objectAtIndex(0).frame();
                let desktop_top = primary.origin.y + primary.size.height;
                screens.extend(all.iter().filter_map(|screen| {
                    let usable = Rect::from_screen(screen.visibleFrame(), desktop_top);
                    (usable.w > 0. && usable.h > 0.).then(|| Screen {
                        name: screen.localizedName().to_string(),
                        frame: Rect::from_screen(screen.frame(), desktop_top),
                        usable,
                    })
                }));
                screens.sort_by(|left, right| {
                    left.frame
                        .x
                        .total_cmp(&right.frame.x)
                        .then_with(|| left.frame.y.total_cmp(&right.frame.y))
                });
            }
        }
        Self {
            target,
            screens: screens.into(),
        }
    }

    fn push_command(
        &self,
        title: &str,
        command: Command,
        query: &str,
        group_query: bool,
        results: &mut Vec<SearchResult>,
    ) {
        let score = if group_query && query.is_empty() {
            250
        } else {
            let Some(score) = title_score(&title.to_lowercase(), query) else {
                return;
            };
            score
        };
        let manager = self.clone();
        results.push(SearchResult {
            title: title.into(),
            subtitle: "Window Management".into(),
            icon: None,
            symbol: match command {
                Tile(x, y, w, h, grid) => Symbol::Tile(x, y, w, h, grid),
                Center => Symbol::Center,
                Width => Symbol::Width,
                Height => Symbol::Height,
                RelativeScreen(_) | Screen(_) => Symbol::Display,
            },
            kind: "Command",
            score,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::Run(Arc::new(move || manager.run(command))),
        });
    }

    pub fn shortcut_commands(&self) -> Vec<(String, String)> {
        let mut commands: Vec<_> = COMMANDS
            .iter()
            .map(|(id, title, _)| (format!("window:{id}"), (*title).into()))
            .collect();
        if self.screens.len() > 1 {
            commands.extend(self.screens.iter().enumerate().map(|(index, screen)| {
                (
                    format!("display:{index}"),
                    format!("Move to Display {} · {}", index + 1, screen.name),
                )
            }));
        }
        commands
    }

    pub fn run_shortcut(&self, id: &str) -> io::Result<()> {
        let command = if let Some(id) = id.strip_prefix("window:") {
            COMMANDS
                .iter()
                .find(|(key, _, _)| *key == id)
                .map(|(_, _, command)| *command)
        } else {
            id.strip_prefix("display:")
                .and_then(|index| index.parse().ok())
                .map(Screen)
        };
        let command =
            command.ok_or_else(|| io::Error::other("The window command is unavailable."))?;
        self.run(command)
    }

    fn run(&self, command: Command) -> io::Result<()> {
        require_accessibility()?;
        let pid = self.target.ok_or_else(|| {
            io::Error::other("Focus another application’s window before using this command.")
        })?;
        let running = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .ok_or_else(|| io::Error::other("The target application is no longer running."))?;
        let application_owner = unsafe {
            let raw = AXUIElementCreateApplication(pid);
            if raw.is_null() {
                return Err(io::Error::other("The target application is unavailable."));
            }
            CFType::wrap_under_create_rule(raw.cast())
        };
        let application = application_owner.as_CFTypeRef() as AXUIElementRef;
        // Limit synchronous calls into an unresponsive application.
        unsafe { AXUIElementSetMessagingTimeout(application, 0.75) };
        let window = attribute(application, kAXFocusedWindowAttribute)
            .or_else(|_| attribute(application, kAXMainWindowAttribute))
            .map_err(|_| io::Error::other("The target application has no focused window."))?;
        if window.type_of() != unsafe { AXUIElementGetTypeID() } {
            return Err(io::Error::other(
                "The target application has no focused window.",
            ));
        }
        let element = window.as_CFTypeRef() as AXUIElementRef;
        if attribute(element, "AXFullScreen")
            .ok()
            .and_then(|value| value.downcast::<CFBoolean>())
            .is_some_and(bool::from)
        {
            return Err(io::Error::other(
                "Exit full screen before arranging this window.",
            ));
        }

        let original = window_frame(element)?;
        let (destination, cross_display) = destination(command, original, &self.screens)?;
        apply_frame(element, original, destination, cross_display)?;
        let _ = running.activateWithOptions(NSApplicationActivationOptions::empty());
        Ok(())
    }
}

impl SearchProvider for WindowManagement {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        if query.chars().count() < 2 {
            return;
        }
        let group_query = "window management".starts_with(&query);
        let filter = query
            .strip_prefix("window management ")
            .or_else(|| query.strip_prefix("window "))
            .unwrap_or(if group_query { "" } else { &query });
        let grouped = group_query || filter != query;
        let own_window_score = if grouped && filter.is_empty() {
            Some(250)
        } else {
            title_score("center turan", filter).or_else(|| title_score("ortala", filter))
        };
        if let Some(score) = own_window_score {
            results.push(SearchResult {
                title: "Center Turan".into(),
                subtitle: "Center the launcher on its current display".into(),
                icon: None,
                symbol: Symbol::Center,
                kind: "Command",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::CenterTuran,
            });
        }
        for &(_, title, command) in COMMANDS {
            self.push_command(title, command, filter, grouped, results);
        }
        if self.screens.len() > 1 {
            for (index, screen) in self.screens.iter().enumerate() {
                let title = format!("Move to Display {} · {}", index + 1, screen.name);
                self.push_command(&title, Screen(index), filter, grouped, results);
            }
        }
    }
}

fn destination(command: Command, window: Rect, screens: &[Screen]) -> io::Result<(Rect, bool)> {
    let (index, current) = screens
        .iter()
        .enumerate()
        .max_by(|(_, left), (_, right)| {
            window
                .overlap(left.frame)
                .total_cmp(&window.overlap(right.frame))
                .then_with(|| {
                    window
                        .center_distance(right.frame)
                        .total_cmp(&window.center_distance(left.frame))
                })
        })
        .ok_or_else(|| io::Error::other("No display is available."))?;
    let area = current.usable;
    let position = match command {
        Tile(x, y, width, height, grid) => {
            let edge_x = |offset| (area.x + area.w * f64::from(offset) / f64::from(grid)).round();
            let edge_y = |offset| (area.y + area.h * f64::from(offset) / f64::from(grid)).round();
            Rect {
                x: edge_x(x),
                y: edge_y(y),
                w: edge_x(x + width) - edge_x(x),
                h: edge_y(y + height) - edge_y(y),
            }
        }
        Center => {
            let window = window.fit(area);
            Rect {
                x: (area.x + (area.w - window.w) / 2.).round(),
                y: (area.y + (area.h - window.h) / 2.).round(),
                ..window
            }
        }
        Width => Rect {
            x: area.x,
            w: area.w,
            ..window
        }
        .fit(area),
        Height => Rect {
            y: area.y,
            h: area.h,
            ..window
        }
        .fit(area),
        RelativeScreen(_) | Screen(_) => {
            if screens.len() < 2 {
                return Err(io::Error::other(
                    "Connect a second display to move windows between displays.",
                ));
            }
            let target = match command {
                RelativeScreen(direction) => {
                    (index as isize + direction).rem_euclid(screens.len() as isize) as usize
                }
                Screen(index) => index,
                _ => unreachable!(),
            };
            let target_area = screens
                .get(target)
                .ok_or_else(|| io::Error::other("The display is no longer available."))?
                .usable;
            let fit = window.fit(area);
            let relative = |offset: f64, space: f64| if space > 0. { offset / space } else { 0.5 };
            let w = window.w.min(target_area.w);
            let h = window.h.min(target_area.h);
            return Ok((
                Rect {
                    x: (target_area.x
                        + relative(fit.x - area.x, area.w - fit.w) * (target_area.w - w))
                        .round(),
                    y: (target_area.y
                        + relative(fit.y - area.y, area.h - fit.h) * (target_area.h - h))
                        .round(),
                    w,
                    h,
                },
                target != index,
            ));
        }
    };
    Ok((position, false))
}

pub(crate) fn require_accessibility() -> io::Result<()> {
    if unsafe { AXIsProcessTrusted() } {
        return Ok(());
    }
    let prompt = unsafe { CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt) };
    let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
    if unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) } {
        Ok(())
    } else {
        Err(io::Error::other(
            "Allow Turan in System Settings → Privacy & Security → Accessibility.",
        ))
    }
}

fn attribute(element: AXUIElementRef, key: &str) -> io::Result<CFType> {
    let key = CFString::new(key);
    let mut raw = ptr::null();
    let status =
        unsafe { AXUIElementCopyAttributeValue(element, key.as_concrete_TypeRef(), &mut raw) };
    if status == kAXErrorSuccess && !raw.is_null() {
        Ok(unsafe { CFType::wrap_under_create_rule(raw) })
    } else {
        Err(io::Error::other(format!(
            "Couldn't read a window attribute (AX {status})."
        )))
    }
}

fn window_frame(element: AXUIElementRef) -> io::Result<Rect> {
    let position = attribute(element, kAXPositionAttribute)?;
    let size = attribute(element, kAXSizeAttribute)?;
    let mut point = NSPoint::new(0., 0.);
    let mut dimensions = NSSize::new(0., 0.);
    // AXValue's type tags ensure the output pointers match the expected geometry.
    let valid = unsafe {
        position.type_of() == AXValueGetTypeID()
            && size.type_of() == AXValueGetTypeID()
            && AXValueGetValue(
                position.as_CFTypeRef() as _,
                kAXValueTypeCGPoint,
                ptr::from_mut(&mut point).cast(),
            )
            && AXValueGetValue(
                size.as_CFTypeRef() as _,
                kAXValueTypeCGSize,
                ptr::from_mut(&mut dimensions).cast(),
            )
    };
    if !valid
        || ![point.x, point.y, dimensions.width, dimensions.height]
            .iter()
            .all(|value| value.is_finite())
        || dimensions.width <= 0.
        || dimensions.height <= 0.
    {
        return Err(io::Error::other(
            "The app did not report a usable window size and position.",
        ));
    }
    Ok(Rect {
        x: point.x,
        y: point.y,
        w: dimensions.width,
        h: dimensions.height,
    })
}

fn require_settable(element: AXUIElementRef, key: &str, message: &'static str) -> io::Result<()> {
    let mut settable = 0;
    let key = CFString::new(key);
    let status = unsafe {
        AXUIElementIsAttributeSettable(element, key.as_concrete_TypeRef(), &mut settable)
    };
    if status == kAXErrorSuccess && settable != 0 {
        Ok(())
    } else {
        Err(io::Error::other(message))
    }
}

fn set_geometry(
    element: AXUIElementRef,
    key: &str,
    value: *const std::ffi::c_void,
    kind: AXValueType,
) -> io::Result<()> {
    let key = CFString::new(key);
    let raw = unsafe { AXValueCreate(kind, value) };
    if raw.is_null() {
        return Err(io::Error::other(
            "Couldn't create a window position or size.",
        ));
    }
    let owned = unsafe { CFType::wrap_under_create_rule(raw.cast()) };
    let status = unsafe {
        AXUIElementSetAttributeValue(element, key.as_concrete_TypeRef(), owned.as_CFTypeRef())
    };
    if status == kAXErrorSuccess {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "The app rejected the window change (AX {status})."
        )))
    }
}

fn apply_frame(
    element: AXUIElementRef,
    original: Rect,
    desired: Rect,
    cross_display: bool,
) -> io::Result<()> {
    let move_window = (desired.x, desired.y) != (original.x, original.y);
    let resize = (desired.w, desired.h) != (original.w, original.h);
    if move_window {
        require_settable(element, kAXPositionAttribute, "This window can't be moved.")?;
    }
    if resize {
        require_settable(element, kAXSizeAttribute, "This window can't be resized.")?;
    }
    let position = |rect: Rect| {
        set_geometry(
            element,
            kAXPositionAttribute,
            ptr::from_ref(&NSPoint::new(rect.x, rect.y)).cast(),
            kAXValueTypeCGPoint,
        )
    };
    let size = |rect: Rect| {
        set_geometry(
            element,
            kAXSizeAttribute,
            ptr::from_ref(&NSSize::new(rect.w, rect.h)).cast(),
            kAXValueTypeCGSize,
        )
    };
    let result = (|| {
        if cross_display && move_window {
            position(desired)?;
        }
        if resize {
            size(desired)?;
        }
        if move_window {
            position(desired)?;
        }
        Ok(())
    })();
    if result.is_err() {
        if cross_display && move_window {
            let _ = position(original);
        }
        if resize {
            let _ = size(original);
        }
        if move_window {
            let _ = position(original);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, frame: Rect, usable: Rect) -> Screen {
        Screen {
            name: name.into(),
            frame,
            usable,
        }
    }

    #[test]
    fn centers_turan_on_an_offset_display_in_appkit_coordinates() {
        let display = NSRect::new(NSPoint::new(-1440., 25.), NSSize::new(1440., 875.));
        let center = centered_origin(NSSize::new(660., 459.), display);
        assert_eq!(center, NSPoint::new(-1050., 233.));
    }

    #[test]
    fn tiles_inside_the_visible_display_and_distributes_odd_pixels() {
        let frame = Rect {
            x: -901.,
            y: -600.,
            w: 901.,
            h: 600.,
        };
        let usable = Rect {
            y: -574.,
            h: 550.,
            ..frame
        };
        let displays = [screen("External", frame, usable)];
        let window = Rect {
            x: -820.,
            y: -460.,
            w: 500.,
            h: 300.,
        };
        let (left, _) = destination(Tile(0, 0, 1, 2, 2), window, &displays).unwrap();
        let (right, _) = destination(Tile(1, 0, 1, 2, 2), window, &displays).unwrap();
        assert_eq!(left.x, usable.x);
        assert_eq!(left.x + left.w, right.x);
        assert_eq!(right.x + right.w, 0.);
        assert_eq!((right.y, right.h), (usable.y, usable.h));
    }

    #[test]
    fn moves_to_a_smaller_display_and_wraps_spatial_order() {
        let left = Rect {
            x: -700.,
            y: -240.,
            w: 700.,
            h: 500.,
        };
        let right = Rect {
            x: 0.,
            y: 0.,
            w: 1440.,
            h: 900.,
        };
        let displays = [screen("Left", left, left), screen("Right", right, right)];
        let window = Rect {
            x: 120.,
            y: 180.,
            w: 900.,
            h: 650.,
        };
        let (moved, changed) = destination(RelativeScreen(1), window, &displays).unwrap();
        assert!(changed);
        assert_eq!(moved, left);
        assert!(destination(RelativeScreen(-1), window, &displays[..1]).is_err());
    }

    #[test]
    fn searches_layouts_and_named_displays() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 600.,
        };
        let manager = WindowManagement {
            target: None,
            screens: vec![
                screen("Built-in", rect, rect),
                screen("External", rect, rect),
            ]
            .into(),
        };
        let providers: Vec<Box<dyn SearchProvider>> = vec![Box::new(manager)];
        assert!(crate::search::search(&providers, "").is_empty());
        let center = crate::search::search(&providers, "center turan");
        assert!(matches!(center[0].action, ResultAction::CenterTuran));
        let commands = crate::search::search(&providers, "window");
        assert!(commands.iter().any(|result| result.title == "Right Half"));
        assert_eq!(
            crate::search::search(&providers, "left half")[0].title,
            "Left Half"
        );
        assert_eq!(
            crate::search::search(&providers, "window external")[0].title,
            "Move to Display 2 · External"
        );
    }
}
