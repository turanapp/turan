use gpui::{App, Global, Window};
use gpui_component::{Theme, ThemeMode};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};
use objc2_foundation::{NSArray, NSString, NSUserDefaults};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Dark,
    Light,
}

impl Global for Appearance {}

impl Appearance {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn select(self, cx: &mut App) {
        if self == *cx.global::<Self>() {
            return;
        }

        let value = NSString::from_str(self.label());
        // NSString is a property-list value supported by NSUserDefaults.
        unsafe {
            NSUserDefaults::standardUserDefaults()
                .setObject_forKey(Some(&value), &preference_key());
        }
        self.apply(cx);
        cx.refresh_windows();
    }

    fn apply(self, cx: &mut App) {
        cx.set_global(self);
        let native = unsafe {
            match self {
                Self::System => None,
                Self::Dark => NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua),
                Self::Light => NSAppearance::appearanceNamed(NSAppearanceNameAqua),
            }
        };
        application().setAppearance(native.as_deref());
        match self {
            Self::System => sync_system(cx),
            Self::Dark => Theme::change(ThemeMode::Dark, None, cx),
            Self::Light => Theme::change(ThemeMode::Light, None, cx),
        }
    }
}

fn preference_key() -> objc2::rc::Retained<NSString> {
    NSString::from_str("TuranAppearance")
}

fn application() -> objc2::rc::Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("GPUI runs on the main thread"))
}

pub fn init(cx: &mut App) {
    let value = NSUserDefaults::standardUserDefaults().stringForKey(&preference_key());
    let appearance = match value.as_deref().map(ToString::to_string).as_deref() {
        Some("Dark") => Appearance::Dark,
        Some("Light") => Appearance::Light,
        _ => Appearance::default(),
    };
    appearance.apply(cx);
}

pub fn observe(window: &Window, cx: &mut App) {
    sync_system(cx);
    window
        .observe_window_appearance(|_, cx| sync_system(cx))
        .detach();
}

fn sync_system(cx: &mut App) {
    if *cx.global::<Appearance>() != Appearance::System {
        return;
    }

    let dark = unsafe {
        let names = NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]);
        application()
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&names)
            .is_some_and(|name| &*name == NSAppearanceNameDarkAqua)
    };
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
        cx.refresh_windows();
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub border: u32,
    pub background: u32,
    pub sidebar: u32,
    pub card: u32,
    pub raised: u32,
    pub inset: u32,
    pub selected: u32,
    pub hover: u32,
    pub selection_border: u32,
    pub button: u32,
    pub button_hover: u32,
    pub success: u32,
    pub error: u32,
    pub danger_background: u32,
    pub track: u32,
    pub cpu: u32,
    pub memory: u32,
    pub disk: u32,
}

impl Palette {
    pub fn current(cx: &App) -> Self {
        if Theme::global(cx).is_dark() {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }

    const DARK: Self = Self {
        text: 0xe9edf7,
        muted: 0x9da8be,
        accent: 0xb4baff,
        border: 0x292e3b,
        background: 0x151923,
        sidebar: 0x12151d,
        card: 0x1b202b,
        raised: 0x1d2230,
        inset: 0x10141d,
        selected: 0x242c44,
        hover: 0x1e2331,
        selection_border: 0x404a70,
        button: 0x383f68,
        button_hover: 0x444e80,
        success: 0x9edbbb,
        error: 0xffabab,
        danger_background: 0x692e3b,
        track: 0x30384b,
        cpu: 0xabb6ff,
        memory: 0x8fe6c2,
        disk: 0xa9d5ff,
    };

    const LIGHT: Self = Self {
        text: 0x202637,
        muted: 0x536079,
        accent: 0x38449c,
        border: 0xd5dbe7,
        background: 0xf7f8fc,
        sidebar: 0xedf0f7,
        card: 0xffffff,
        raised: 0xeef1f8,
        inset: 0xeceff6,
        selected: 0xdce4fc,
        hover: 0xe8edf8,
        selection_border: 0xa8b8e5,
        button: 0xdce3f9,
        button_hover: 0xcdd8f4,
        success: 0x216346,
        error: 0xa22536,
        danger_background: 0xf9dce1,
        track: 0xdce2ef,
        cpu: 0x5668bc,
        memory: 0x237c60,
        disk: 0x2863a3,
    };
}
