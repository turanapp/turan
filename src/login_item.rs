use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSError};

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    NeedsApproval,
    Unavailable(&'static str),
}

fn service() -> Result<Retained<AnyObject>, &'static str> {
    let class = AnyClass::get(c"SMAppService").ok_or("Requires macOS 13 or later.")?;
    if !NSBundle::mainBundle()
        .bundlePath()
        .to_string()
        .ends_with(".app")
    {
        return Err("Launch Turan as a macOS app to use this setting.");
    }
    // SMAppService's class is available on macOS 13+, and objc2 retains the service object.
    let service: Option<Retained<AnyObject>> = unsafe { msg_send![class, mainAppService] };
    service.ok_or("macOS couldn’t find the Turan login item.")
}

pub fn status() -> Status {
    let service = match service() {
        Ok(service) => service,
        Err(message) => return Status::Unavailable(message),
    };
    let status: isize = unsafe { msg_send![&*service, status] };
    status_from_raw(status)
}

fn status_from_raw(status: isize) -> Status {
    match status {
        // SMAppService can report NotFound for an app that has never registered.
        0 | 3 => Status::Off,
        1 => Status::On,
        2 => Status::NeedsApproval,
        _ => Status::Unavailable("macOS couldn’t find the Turan login item."),
    }
}

pub fn set_enabled(enabled: bool) -> Result<(), String> {
    let service = service().map_err(str::to_owned)?;
    let mut error: Option<Retained<NSError>> = None;
    let success: Bool = unsafe {
        if enabled {
            msg_send![&*service, registerAndReturnError: &mut error]
        } else {
            msg_send![&*service, unregisterAndReturnError: &mut error]
        }
    };
    if success.as_bool() {
        Ok(())
    } else {
        Err(error
            .map(|error| error.localizedDescription().to_string())
            .unwrap_or_else(|| "macOS couldn’t update the login item.".into()))
    }
}

pub fn open_system_settings() {
    if let Some(class) = AnyClass::get(c"SMAppService") {
        let _: () = unsafe { msg_send![class, openSystemSettingsLoginItems] };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unregistered_development_bundle_can_enable_login_item() {
        assert!(matches!(status_from_raw(0), Status::Off));
        assert!(matches!(status_from_raw(3), Status::Off));
        assert!(matches!(status_from_raw(1), Status::On));
        assert!(matches!(status_from_raw(2), Status::NeedsApproval));
    }
}
