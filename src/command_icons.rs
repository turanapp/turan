use std::borrow::Cow;

use gpui::{AssetSource, SharedString, Styled, Svg, px, rgb, svg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    App,
    Emoji,
    Performance,
    Terminal,
    Timer,
    Calendar,
    ChevronDown,
    ChevronRight,
    ArrowLeft,
    Copy,
    Plus,
    Agenda,
    Clipboard,
    Snippet,
    Link,
    Settings,
    Keyboard,
    Currency,
    Calculator,
    FileSearch,
    File,
    Folder,
    Lock,
    Moon,
    Trash,
    Stop,
    Center,
    Width,
    Height,
    Display,
    Tile(u8, u8, u8, u8, u8),
    Location,
    Sun,
    PartlyCloudy,
    Cloud,
    Fog,
    Rain,
    Snow,
    Thunder,
}

macro_rules! artwork {
    ($($symbol:ident => $drawing:literal),+ $(,)?) => {
        impl Symbol {
            pub(crate) fn path(self) -> SharedString {
                match self {
                    $(Self::$symbol => concat!("turan-icons/", stringify!($symbol), ".svg").into(),)+
                    Self::Tile(x, y, w, h, grid) => format!("turan-icons/tile/{x}-{y}-{w}-{h}-{grid}.svg").into(),
                }
            }
        }

        fn drawing(path: &str) -> Option<&'static str> {
            match path {
                $(concat!("turan-icons/", stringify!($symbol), ".svg") => Some($drawing),)+
                _ => None,
            }
        }
    };
}

artwork! {
    ArrowLeft => r#"<path d="m12 5-7 7 7 7M5 12h15"/>"#,
    Copy => r#"<rect x="8" y="8" width="12" height="13" rx="2"/><path d="M16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3"/>"#,
    Plus => r#"<path d="M12 5v14M5 12h14"/>"#,

    App => r#"<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>"#,
    Emoji => r#"<circle cx="12" cy="12" r="9"/><path d="M8 14a4.5 4.5 0 0 0 8 0m-8-5h.1m7.9 0h.1"/>"#,
    Performance => r#"<path d="M3 12h4l3-7 4 14 3-7h4"/>"#,
    Terminal => r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="m7 9 3 3-3 3m6 0h4"/>"#,
    ChevronDown => r#"<path d="m6 9 6 6 6-6"/>"#,
    ChevronRight => r#"<path d="m9 6 6 6-6 6"/>"#,
    Timer => r#"<circle cx="12" cy="13" r="8"/><path d="M12 13V9m-2-7h4m4 4 1.5-1.5"/>"#,
    Calendar => r#"<rect x="3" y="5" width="18" height="16" rx="3"/><path d="M7 3v4m10-4v4M3 10h18m-13 4h2m4 0h2m-8 3h2m4 0h2"/>"#,
    Agenda => r#"<rect x="3" y="5" width="18" height="16" rx="3"/><path d="M7 3v4m10-4v4M3 10h18m-13 4h8m-8 3h5"/>"#,
    Clipboard => r#"<path d="M8 5H6a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-2"/><rect x="8" y="2" width="8" height="5" rx="1.5"/><path d="M8 12h8m-8 4h6"/>"#,
    Snippet => r#"<path d="M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Zm8 0v5h5M8 12h7m-7 4h7"/>"#,
    Link => r#"<path d="M10.5 7.5l2.4-2.4a4.2 4.2 0 0 1 6 6l-2.4 2.4m-3-3  -3 3m3 3-2.4 2.4a4.2 4.2 0 0 1-6-6l2.4-2.4"/>"#,
    Settings => r#"<path d="M4 6h5m4 0h7M4 12h10m4 0h2M4 18h2m4 0h10"/><circle cx="11" cy="6" r="2"/><circle cx="16" cy="12" r="2"/><circle cx="8" cy="18" r="2"/>"#,
    Keyboard => r#"<rect x="2.5" y="5" width="19" height="14" rx="3"/><path d="M7 9h.1m4.9 0h.1m4.9 0h.1M7 13h.1m4.9 0h.1m4.9 0h.1M8 16h8"/>"#,
    Currency => r#"<path d="M3 7h17l-4-4m4 4-4 4M21 17H4l4-4m-4 4 4 4"/>"#,
    Calculator => r#"<rect x="5" y="2.5" width="14" height="19" rx="3"/><path d="M8 7h8M8 12h1m6 0h1m-8 5h1m6 0h1"/>"#,
    FileSearch => r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h4M14 3l5 5h-5V3"/><circle cx="15" cy="14" r="3.5"/><path d="m17.5 16.5 3 3"/>"#,
    File => r#"<path d="M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Zm8 0v5h5"/>"#,
    Folder => r#"<path d="M3 18V6a2 2 0 0 1 2-2h4l2 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>"#,
    Lock => r#"<rect x="4" y="10" width="16" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 8 0v3m-4 5v2"/>"#,
    Moon => r#"<path d="M20.5 14A8.7 8.7 0 0 1 10 3.5a9 9 0 1 0 10.5 10.5Z"/>"#,
    Trash => r#"<path d="M3 6h18m-16 0 1 13a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-13M9 6V3h6v3m-5 4v7m4-7v7"/>"#,
    Stop => r#"<path d="M8 3h8l5 5v8l-5 5H8l-5-5V8Z"/><path d="m9 9 6 6m0-6-6 6"/>"#,
    Center => r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><rect x="8" y="8" width="8" height="8" rx="1" fill="black" stroke="none"/>"#,
    Width => r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M6 12h12m-9-3-3 3 3 3m6-6 3 3-3 3"/>"#,
    Height => r#"<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M12 7v10m-3-7 3-3 3 3m-6 4 3 3 3-3"/>"#,
    Display => r#"<rect x="2.5" y="4" width="19" height="13" rx="2.5"/><path d="M12 17v4m-5 0h10"/>"#,
    Location => r#"<path d="M19 10c0 5-7 11-7 11S5 15 5 10a7 7 0 0 1 14 0Z"/><circle cx="12" cy="10" r="2.2"/>"#,
    Sun => r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19m0-14-1.5 1.5m-11 11L5 19"/>"#,
    PartlyCloudy => r#"<path d="M6 11a4 4 0 0 1 7-5M8 2v2M2 7h2m0-4 1 1m10-1-1 1M7 20h10a4 4 0 0 0 .6-8 5 5 0 0 0-9 1.5A3.3 3.3 0 1 0 7 20Z"/>"#,
    Cloud => r#"<path d="M7 19h10a4.5 4.5 0 0 0 .5-9A5.5 5.5 0 0 0 7 11a4 4 0 0 0 0 8Z"/>"#,
    Fog => r#"<path d="M6 12a4 4 0 0 1 2-3 5 5 0 0 1 9 0 4 4 0 0 1 3 3M3 15h18M5 19h13"/>"#,
    Rain => r#"<path d="M7 14h10a3.5 3.5 0 0 0 .5-7 5 5 0 0 0-9.5 0 3.5 3.5 0 1 0-1 7Zm2 3-2 3m6-3-2 3m6-3-2 3"/>"#,
    Snow => r#"<path d="M7 14h10a3.5 3.5 0 0 0 .5-7 5 5 0 0 0-9.5 0 3.5 3.5 0 1 0-1 7Zm1 4h.1m7.9 0h.1m-4.1 3h.1"/>"#,
    Thunder => r#"<path d="M7 14a3.5 3.5 0 1 1 1-7 5 5 0 0 1 9.5 0 3.5 3.5 0 0 1 .5 7m-5-3-4 6h5l-3 5"/>"#,
}

impl Symbol {
    pub fn glyph(self, size: f32, dark: bool) -> Svg {
        svg()
            .path(self.path())
            .size(px(size))
            .flex_none()
            .text_color(rgb(self.palette(dark).1))
    }

    pub fn palette(self, dark: bool) -> (u32, u32) {
        let (dark_colors, light_colors) = match self {
            Self::Calendar | Self::Agenda | Self::Stop | Self::Trash => {
                ((0x4a293d, 0xffa9be), (0xf8e0e9, 0x923457))
            }
            Self::Clipboard | Self::Snippet | Self::Settings | Self::Keyboard => {
                ((0x393353, 0xd6c3ff), (0xeee5fa, 0x64428f))
            }
            Self::Link | Self::Currency | Self::Calculator => {
                ((0x20453e, 0x8fe6c2), (0xdaf1e7, 0x23654e))
            }
            Self::Emoji | Self::Location | Self::Sun | Self::PartlyCloudy | Self::Thunder => {
                ((0x493b25, 0xffd193), (0xf8ebd6, 0x805011))
            }
            Self::App | Self::Lock | Self::Moon => ((0x343d54, 0xc1c9ed), (0xe5e9f5, 0x4b587d)),
            _ => ((0x273c58, 0xa9d5ff), (0xdfeefa, 0x265c91)),
        };
        if dark { dark_colors } else { light_colors }
    }
}

pub struct CommandAssets;

impl AssetSource for CommandAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let tile;
        let shapes = if let Some(shapes) = drawing(path) {
            shapes
        } else if let Some(coords) = path
            .strip_prefix("turan-icons/tile/")
            .and_then(|path| path.strip_suffix(".svg"))
        {
            let coords: Vec<_> = coords
                .split('-')
                .map(str::parse::<u8>)
                .collect::<Result<_, _>>()?;
            let &[x, y, width, height, grid] = coords.as_slice() else {
                return Ok(None);
            };
            if grid == 0 {
                return Ok(None);
            }
            let unit = 14. / f32::from(grid);
            let x = 5. + f32::from(x) * unit;
            let y = 5. + f32::from(y) * unit;
            let width = f32::from(width) * unit;
            let height = f32::from(height) * unit;
            tile = format!(
                r#"<rect x="3" y="3" width="18" height="18" rx="2.5"/><rect x="{x}" y="{y}" width="{width}" height="{height}" rx="0.8" fill="black" stroke="none"/>"#
            );
            &tile
        } else {
            return Ok(None);
        };
        Ok(Some(Cow::Owned(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{shapes}</g></svg>"#
        ).into_bytes())))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
