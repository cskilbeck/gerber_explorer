#[cfg(windows)]
use std::path::Path;

use craft_behavior::IconId;
use craft_theme::InterfaceFont;
use craft_ui::fonts::{I18nScripts, UiFonts};
#[cfg(not(target_arch = "wasm32"))]
use craft_ui::fonts::{FontRef, SEMIBOLD};
use craft_ui::primitives::IconSpec;
use egui::{Context, FontData};

// Built-in thin-stroke SVG icon IDs from `craft-ui`'s icon catalog (same vector icon set as PhotoCraft).
pub const ICON_ADD: &str = "plus";
pub const ICON_CLEAR: &str = "trash";
pub const ICON_OPEN: &str = "folder_open";
pub const ICON_CLOSE: &str = "close";
pub const ICON_WIREFRAME: &str = "grid";
pub const ICON_SETTINGS: &str = "settings";
pub const ICON_FLIP_X: &str = "flip_horizontal";
pub const ICON_FLIP_Y: &str = "flip_vertical";
pub const ICON_EYE: &str = "eye_outline";
pub const ICON_EYE_OFF: &str = "eye_off";
pub const ICON_FIT: &str = "corners_out";
pub const ICON_OUTLINE: &str = "bounding_box";
pub const ICON_INVERT: &str = "contrast";
pub const ICON_CUBE: &str = "cube";
pub const ICON_EXPORT: &str = "export";

pub fn svg_icon(name: &'static str) -> IconSpec<'static> {
    IconSpec::svg(IconId::new(name))
}

/// Builds the `craft-ui` font stack using the suite's crisp `Inter-Regular` / `Inter-SemiBold`
/// interface typography (`InterfaceFont::Suite`, matching PhotoCraft / SolidCraft).
pub fn build_ui_fonts(locale: &str) -> UiFonts<'static> {
    UiFonts::new(&I18nScripts)
        .interface_font(InterfaceFont::Suite)
        .ui_language(locale)
}

/// Installs the `craft-ui` font stack with:
/// 1. Suite `Inter-Regular` / `Inter-SemiBold` interface typography (`11.5–12 pt` Compact scale),
/// 2. Locale-prioritized system fallbacks covering ALL CJK scripts (SC, JP, KR) so native
///    language names (`简体中文`, `日本語`, `한국어`) and CJK filenames always render in any UI locale.
pub fn install_app_fonts(ctx: &Context, locale: &str) {
    #[allow(unused_mut)]
    let mut stack = build_ui_fonts(locale).stack();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let prop = FontRef::proportional();
        let semibold = FontRef::named(SEMIBOLD);

        for (name, data) in load_cjk_fallbacks_for_locale(locale) {
            let idx = stack.chain(&prop).len();
            stack.insert(&prop, idx, &name, data.clone());
            let sb_idx = stack.chain(&semibold).len();
            stack.insert(&semibold, sb_idx, &name, data);
        }
    }

    stack.install(ctx);
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum CjkScript {
    Sc,
    Jp,
    Kr,
}

#[cfg(not(target_arch = "wasm32"))]
impl CjkScript {
    fn tag(self) -> &'static str {
        match self {
            Self::Sc => "sc",
            Self::Jp => "jp",
            Self::Kr => "kr",
        }
    }

    fn fontdb_families(self) -> &'static [&'static str] {
        match self {
            Self::Sc => &[
                "Microsoft YaHei UI",
                "Microsoft YaHei",
                "SimSun",
                "PingFang SC",
                "Noto Sans CJK SC",
                "Noto Sans SC",
            ],
            Self::Jp => &[
                "Yu Gothic UI",
                "Yu Gothic",
                "Meiryo UI",
                "Meiryo",
                "Hiragino Sans",
                "Noto Sans CJK JP",
                "Noto Sans JP",
            ],
            Self::Kr => &[
                "Malgun Gothic",
                "Apple SD Gothic Neo",
                "Noto Sans CJK KR",
                "Noto Sans KR",
                "NanumGothic",
            ],
        }
    }

    #[cfg(windows)]
    fn windows_files(self) -> &'static [(&'static str, u32)] {
        match self {
            Self::Sc => &[("msyh.ttc", 1), ("msyh.ttc", 0), ("simsun.ttc", 0)],
            Self::Jp => &[("YuGothM.ttc", 1), ("YuGothR.ttc", 1), ("meiryo.ttc", 0)],
            Self::Kr => &[("malgun.ttf", 0)],
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn load_cjk_fallbacks_for_locale(_locale: &str) -> Vec<(String, FontData)> {
    Vec::new()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_cjk_fallbacks_for_locale(locale: &str) -> Vec<(String, FontData)> {
    let order = if locale.starts_with("ja") {
        [CjkScript::Jp, CjkScript::Sc, CjkScript::Kr]
    } else if locale.starts_with("ko") {
        [CjkScript::Kr, CjkScript::Sc, CjkScript::Jp]
    } else {
        // zh-CN and all Latin/Cyrillic locales: SC -> JP -> KR
        [CjkScript::Sc, CjkScript::Jp, CjkScript::Kr]
    };

    let mut db = fontdb::Database::new();
    db.load_system_fonts();

    let mut out = Vec::new();
    for script in order {
        if let Some(data) = find_script_font(&db, script) {
            out.push((format!("cjk_fallback_{}", script.tag()), data));
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn find_script_font(db: &fontdb::Database, script: CjkScript) -> Option<FontData> {
    for family in script.fontdb_families() {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: fontdb::Weight::NORMAL,
            ..Default::default()
        };
        if let Some(id) = db.query(&query) {
            let mut found = None;
            db.with_face_data(id, |data, face_index| {
                let mut fd = FontData::from_owned(data.to_vec());
                fd.index = face_index;
                found = Some(fd);
            });
            if found.is_some() {
                return found;
            }
        }
    }

    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let fonts_dir = windir.join("Fonts");
        for &(filename, face_index) in script.windows_files() {
            let p = fonts_dir.join(filename);
            if Path::new(&p).is_file()
                && let Ok(bytes) = std::fs::read(&p)
            {
                let mut fd = FontData::from_owned(bytes);
                fd.index = face_index;
                return Some(fd);
            }
        }
    }

    None
}
