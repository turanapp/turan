// CLGeocoder also supports macOS versions before MapKit's reverse-geocoding API.
#![allow(deprecated)]

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use block2::RcBlock;
use futures::channel::oneshot;
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained, runtime::ProtocolObject,
};
use objc2_core_location::{
    CLAuthorizationStatus, CLGeocoder, CLLocation, CLLocationManager, CLLocationManagerDelegate,
    CLPlacemark, kCLLocationAccuracyThreeKilometers,
};
use objc2_foundation::{
    NSArray, NSBundle, NSError, NSLocale, NSObject, NSObjectProtocol, NSString,
};

#[derive(Clone, Copy)]
pub enum Purpose {
    Currency,
    Weather,
}

pub enum Located {
    Currency(String),
    Weather { latitude: f64, longitude: f64 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Allowed,
    Ask,
    Unavailable,
}

type LocationResult = Result<Located, &'static str>;
type Reply = Rc<RefCell<Option<oneshot::Sender<LocationResult>>>>;
const DENIED: &str = "Allow Turan in System Settings → Privacy & Security → Location Services.";

struct LocationState {
    reply: Reply,
    requested: Cell<bool>,
    purpose: Purpose,
    geocoder: Option<Retained<CLGeocoder>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TuranLocationDelegate"]
    #[ivars = LocationState]
    struct LocationDelegate;

    unsafe impl NSObjectProtocol for LocationDelegate {}

    #[allow(non_snake_case)]
    unsafe impl CLLocationManagerDelegate for LocationDelegate {
        #[unsafe(method(locationManagerDidChangeAuthorization:))]
        fn locationManagerDidChangeAuthorization(&self, manager: &CLLocationManager) {
            self.request_if_authorized(manager);
        }

        #[unsafe(method(locationManager:didUpdateLocations:))]
        fn locationManager_didUpdateLocations(
            &self,
            _: &CLLocationManager,
            locations: &NSArray<CLLocation>,
        ) {
            let Some(location) = locations.lastObject() else {
                finish(
                    &self.ivars().reply,
                    Err("macOS couldn't determine your location."),
                );
                return;
            };
            let coordinate = unsafe { location.coordinate() };
            // The lookup needs country-level accuracy. Avoid sending the original coordinates.
            let coarse = |degrees: f64| (degrees * 50.).round() / 50.;
            let latitude = coarse(coordinate.latitude);
            let longitude = coarse(coordinate.longitude);
            if matches!(self.ivars().purpose, Purpose::Weather) {
                finish(
                    &self.ivars().reply,
                    Ok(Located::Weather {
                        latitude,
                        longitude,
                    }),
                );
                return;
            }
            let Some(geocoder) = &self.ivars().geocoder else {
                return;
            };
            let location = unsafe {
                CLLocation::initWithLatitude_longitude(CLLocation::alloc(), latitude, longitude)
            };
            let reply = self.ivars().reply.clone();
            let block = RcBlock::new(move |places: *mut NSArray<CLPlacemark>, _: *mut NSError| {
                // Core Location keeps the array alive for this callback and invokes it on the main thread.
                let country = unsafe {
                    places
                        .as_ref()
                        .and_then(|places| places.firstObject())
                        .and_then(|place| place.ISOcountryCode())
                };
                let code = country
                    .and_then(|code| currency_for_country(&code.to_string()))
                    .map(Located::Currency);
                finish(
                    &reply,
                    code.ok_or(
                        "Couldn't identify a currency for this location. Choose one manually.",
                    ),
                );
            });
            unsafe {
                geocoder
                    .reverseGeocodeLocation_completionHandler(&location, RcBlock::as_ptr(&block));
            }
        }

        #[unsafe(method(locationManager:didFailWithError:))]
        fn locationManager_didFailWithError(&self, manager: &CLLocationManager, _: &NSError) {
            let status = unsafe { manager.authorizationStatus() };
            let message = if matches!(
                status,
                CLAuthorizationStatus::Denied | CLAuthorizationStatus::Restricted
            ) {
                DENIED
            } else {
                "macOS couldn't determine your location. Try again or choose a currency manually."
            };
            finish(&self.ivars().reply, Err(message));
        }
    }
);

impl LocationDelegate {
    fn request_if_authorized(&self, manager: &CLLocationManager) {
        match unsafe { manager.authorizationStatus() } {
            CLAuthorizationStatus::AuthorizedAlways
            | CLAuthorizationStatus::AuthorizedWhenInUse => {
                if !self.ivars().requested.replace(true) {
                    unsafe { manager.requestLocation() };
                }
            }
            CLAuthorizationStatus::Denied | CLAuthorizationStatus::Restricted => {
                finish(&self.ivars().reply, Err(DENIED));
            }
            _ => {}
        }
    }
}

fn finish(reply: &Reply, result: LocationResult) {
    if let Some(sender) = reply.borrow_mut().take() {
        let _ = sender.send(result);
    }
}

pub struct LocationRequest {
    manager: Retained<CLLocationManager>,
    delegate: Retained<LocationDelegate>,
}

impl LocationRequest {
    pub fn access() -> Access {
        if !has_location_metadata() || MainThreadMarker::new().is_none() {
            return Access::Unavailable;
        }
        let manager = unsafe { CLLocationManager::new() };
        match unsafe { manager.authorizationStatus() } {
            CLAuthorizationStatus::AuthorizedAlways
            | CLAuthorizationStatus::AuthorizedWhenInUse => Access::Allowed,
            CLAuthorizationStatus::NotDetermined => Access::Ask,
            _ => Access::Unavailable,
        }
    }

    pub fn start(
        purpose: Purpose,
        ask: bool,
    ) -> Result<(Self, oneshot::Receiver<LocationResult>), &'static str> {
        let main =
            MainThreadMarker::new().ok_or("Location is only available in an open Turan window.")?;
        if !has_location_metadata() {
            return Err("Launch Turan with cargo run to enable macOS location access.");
        }
        let (sender, receiver) = oneshot::channel();
        let delegate = LocationDelegate::alloc(main).set_ivars(LocationState {
            reply: Rc::new(RefCell::new(Some(sender))),
            requested: Cell::new(false),
            purpose,
            geocoder: matches!(purpose, Purpose::Currency).then(|| unsafe { CLGeocoder::new() }),
        });
        let delegate: Retained<LocationDelegate> = unsafe { msg_send![super(delegate), init] };
        let manager = unsafe { CLLocationManager::new() };
        // The request owns the delegate for as long as Core Location can call it.
        unsafe {
            manager.setDesiredAccuracy(kCLLocationAccuracyThreeKilometers);
            manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            if manager.authorizationStatus() == CLAuthorizationStatus::NotDetermined {
                if ask {
                    manager.requestWhenInUseAuthorization();
                } else {
                    finish(&delegate.ivars().reply, Err(DENIED));
                }
            } else {
                delegate.request_if_authorized(&manager);
            }
        }
        Ok((Self { manager, delegate }, receiver))
    }
}

impl Drop for LocationRequest {
    fn drop(&mut self) {
        self.delegate.ivars().reply.borrow_mut().take();
        unsafe {
            self.manager.setDelegate(None);
            self.manager.stopUpdatingLocation();
            if let Some(geocoder) = &self.delegate.ivars().geocoder {
                geocoder.cancelGeocode();
            }
        }
    }
}

fn has_location_metadata() -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("NSLocationUsageDescription"))
        .is_some()
}

fn currency_for_country(country: &str) -> Option<String> {
    if country.len() != 2 || !country.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return None;
    }
    let identifier = NSString::from_str(&format!("en_{}", country.to_ascii_uppercase()));
    NSLocale::localeWithLocaleIdentifier(&identifier)
        .currencyCode()
        .map(|code| code.to_string())
        .filter(|code| code.len() == 3 && code != "XXX")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_currency_from_country_independently_of_system_region() {
        assert_eq!(currency_for_country("TR").as_deref(), Some("TRY"));
        assert_eq!(currency_for_country("de").as_deref(), Some("EUR"));
        assert_eq!(currency_for_country("US").as_deref(), Some("USD"));
        assert_eq!(currency_for_country("not a country"), None);
    }
}
