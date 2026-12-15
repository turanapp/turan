use std::{io, time::Duration};

use core_graphics::{
    event::{CGEvent, CGEventFlags},
    event_source::{CGEventSource, CGEventSourceStateID},
};
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

pub struct ClipboardPaste {
    target: Retained<NSRunningApplication>,
    down: CGEvent,
    up: CGEvent,
}

impl ClipboardPaste {
    pub fn prepare(pid: Option<i32>) -> io::Result<Self> {
        crate::window_management::require_accessibility()?;
        let target = pid
            .and_then(NSRunningApplication::runningApplicationWithProcessIdentifier)
            .filter(|app| !app.isTerminated())
            .ok_or_else(|| {
                io::Error::other("Copied. No previous application is available to paste into.")
            })?;
        let event = |pressed| {
            let source = CGEventSource::new(CGEventSourceStateID::Private)
                .map_err(|_| io::Error::other("Couldn't prepare paste."))?;
            // macOS virtual key code for V, independent of the active layout.
            let event = CGEvent::new_keyboard_event(source, 9, pressed)
                .map_err(|_| io::Error::other("Couldn't prepare paste."))?;
            event.set_flags(CGEventFlags::CGEventFlagCommand);
            Ok::<_, io::Error>(event)
        };
        Ok(Self {
            target,
            down: event(true)?,
            up: event(false)?,
        })
    }

    pub fn start(self, cx: &mut gpui::App) {
        // This task belongs to the app: closing the launcher must not cancel it.
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let activated = cx
                .update(|_| {
                    self.target
                        .activateWithOptions(NSApplicationActivationOptions::empty())
                })
                .unwrap_or(false);
            if !activated {
                eprintln!("Copied, but couldn't restore the paste target.");
                return;
            }
            for _ in 0..10 {
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
                let pasted = cx
                    .update(|_| {
                        let pid = self.target.processIdentifier();
                        if !self.target.isTerminated()
                            && crate::window_management::frontmost_pid() == Some(pid)
                        {
                            self.down.post_to_pid(pid);
                            self.up.post_to_pid(pid);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if pasted {
                    return;
                }
            }
            eprintln!(
                "Copied, but the previous application did not regain focus; paste was skipped."
            );
        })
        .detach();
    }
}
