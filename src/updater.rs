#[cfg(not(feature = "sparkle"))]
use gpui::App;

#[cfg(feature = "sparkle")]
mod sparkle {
    use gpui::{App, Global};
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_foundation::{NSBundle, NSString};

    struct Updater(Retained<AnyObject>);
    impl Global for Updater {}

    pub fn init(cx: &mut App) -> bool {
        if cfg!(debug_assertions) {
            return false;
        }
        match load() {
            Ok(Some(controller)) => {
                cx.set_global(Updater(controller));
                true
            }
            Ok(None) => false,
            Err(error) => {
                eprintln!("Couldn't start Sparkle: {error}");
                false
            }
        }
    }

    fn load() -> Result<Option<Retained<AnyObject>>, String> {
        let app = NSBundle::mainBundle();
        if ["SUFeedURL", "SUPublicEDKey"].iter().any(|key| {
            app.objectForInfoDictionaryKey(&NSString::from_str(key))
                .is_none()
        }) {
            return Ok(None);
        }

        let frameworks = app
            .privateFrameworksPath()
            .ok_or("Frameworks directory not found.")?;
        let path = format!("{frameworks}/Sparkle.framework");
        let framework = NSBundle::bundleWithPath(&NSString::from_str(&path))
            .ok_or("Sparkle.framework not found.")?;
        // This is the bundled, Developer ID-signed framework, loaded on the main thread.
        unsafe { framework.loadAndReturnError() }
            .map_err(|error| error.localizedDescription().to_string())?;
        let class = AnyClass::get(c"SPUStandardUpdaterController")
            .ok_or("Sparkle updater class not found.")?;
        let controller: Option<Retained<AnyObject>> = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![
                allocated,
                initWithStartingUpdater: Bool::YES,
                updaterDelegate: None::<&AnyObject>,
                userDriverDelegate: None::<&AnyObject>
            ]
        };
        controller
            .map(Some)
            .ok_or_else(|| "Sparkle updater initialization failed.".into())
    }

    pub fn check_for_updates(cx: &mut App) {
        let Some(state) = cx.try_global::<Updater>() else {
            return;
        };
        let controller = state.0.clone();
        cx.activate(true);
        unsafe {
            let _: () = msg_send![&*controller, checkForUpdates: None::<&AnyObject>];
        }
    }
}

#[cfg(feature = "sparkle")]
pub use sparkle::{check_for_updates, init};

#[cfg(not(feature = "sparkle"))]
pub fn init(_: &mut App) -> bool {
    false
}

#[cfg(not(feature = "sparkle"))]
pub fn check_for_updates(_: &mut App) {}
