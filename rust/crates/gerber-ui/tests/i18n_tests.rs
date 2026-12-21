use std::collections::{BTreeSet, HashMap};

use gerber_ui::i18n::{
    FmtArg, I18n, SUPPORTED_LOCALES, embedded_catalog_json, format_template, plural_category,
    resolve_locale,
};

fn parse_placeholders(s: &str) -> Result<BTreeSet<usize>, String> {
    let mut indices = BTreeSet::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                i += 2;
                continue;
            }
            let Some(rel_end) = s[i + 1..].find('}') else {
                return Err(format!("unclosed '{{' in {s:?}"));
            };
            let end = i + 1 + rel_end;
            let inner = &s[i + 1..end];
            let idx_str = inner.split(':').next().unwrap_or("");
            let idx = idx_str
                .parse::<usize>()
                .map_err(|_| format!("invalid placeholder index {idx_str:?} in {s:?}"))?;
            indices.insert(idx);
            i = end + 1;
        } else if bytes[i] == b'}' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                i += 2;
                continue;
            }
            return Err(format!("stray '}}' in {s:?}"));
        } else {
            i += 1;
        }
    }
    Ok(indices)
}

fn load_catalog(code: &str) -> (HashMap<String, String>, String, String) {
    let raw = embedded_catalog_json(code).expect("embedded catalog exists");
    let v: serde_json::Value = serde_json::from_str(raw).expect("valid json");
    let obj = v.as_object().expect("json object");
    let meta = obj.get("_meta").and_then(|m| m.as_object()).expect("_meta");
    let locale = meta
        .get("locale")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let native_name = meta
        .get("native_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let mut map = HashMap::new();
    for (k, val) in obj {
        if k.starts_with('_') {
            continue;
        }
        let s = val
            .as_str()
            .unwrap_or_else(|| panic!("{code}: key '{k}' is not a string"));
        map.insert(k.clone(), s.to_string());
    }
    (map, locale, native_name)
}

#[test]
fn all_embedded_i18n_catalogs_are_valid_and_complete() {
    let (en_entries, en_locale, en_name) = load_catalog("en");
    assert_eq!(en_locale, "en");
    assert!(!en_name.is_empty());
    assert!(!en_entries.is_empty());

    for loc in SUPPORTED_LOCALES {
        let code = loc.code;
        let (entries, meta_locale, meta_name) = load_catalog(code);
        assert_eq!(meta_locale, code, "{code}: _meta.locale mismatch");
        assert!(!meta_name.is_empty(), "{code}: _meta.native_name missing");

        for (key, en_val) in &en_entries {
            let val = entries
                .get(key)
                .unwrap_or_else(|| panic!("{code}: missing key '{key}'"));
            assert!(!val.is_empty(), "{code}: empty translation for '{key}'");

            let en_ph = parse_placeholders(en_val).expect("en placeholder valid");
            let tr_ph = parse_placeholders(val).unwrap_or_else(|e| panic!("{code} '{key}': {e}"));
            assert_eq!(en_ph, tr_ph, "{code}: placeholder mismatch for '{key}'");
        }

        for (key, val) in &entries {
            if en_entries.contains_key(key) {
                continue;
            }
            if let Some(prefix) = key.strip_suffix(".few") {
                let companion = format!("{prefix}.other");
                assert!(
                    en_entries.contains_key(&companion),
                    "{code}: orphan plural key '{key}'"
                );
                let en_ph = parse_placeholders(&en_entries[&companion]).unwrap();
                let tr_ph = parse_placeholders(val).unwrap();
                assert_eq!(en_ph, tr_ph, "{code}: placeholder mismatch for '{key}'");
            } else {
                panic!("{code}: unknown/orphan key '{key}'");
            }
        }

        // Smoke-test formatting
        let mut i18n = I18n::new(code);
        assert_eq!(i18n.current_locale(), code);
        assert!(!i18n.tr_plural("layers.count", 0).is_empty());
        assert!(!i18n.tr_plural("layers.count", 1).is_empty());
        assert!(!i18n.tr_plural("layers.count", 3).is_empty());
        assert!(!i18n.tr_plural("layers.count", 5).is_empty());

        let dist = i18n.tr_fmt("info.dist", &[FmtArg::Float(12.3456), FmtArg::Str("mm")]);
        assert!(dist.contains("12.3456"));
        assert!(dist.contains("mm"));

        let angles = format_template(
            i18n.tr("info.entity.angles_fmt"),
            &[
                FmtArg::Float(12.34),
                FmtArg::Float(90.0),
                FmtArg::Float(77.66),
            ],
        );
        assert!(angles.contains("12.3"));
        assert!(angles.contains("90.0"));

        i18n.set_locale("en");
    }
}

#[test]
fn locale_resolution_and_cldr_plural_rules() {
    assert_eq!(resolve_locale("ja"), "ja");
    assert_eq!(resolve_locale("zh_CN"), "zh-CN");
    assert_eq!(resolve_locale("zh-TW"), "zh-CN");
    assert_eq!(resolve_locale("fr-CA"), "fr");
    assert_eq!(resolve_locale("xx-INVALID"), "en");

    assert_eq!(plural_category("en", 0), "other");
    assert_eq!(plural_category("en", 1), "one");
    assert_eq!(plural_category("en", 2), "other");
    assert_eq!(plural_category("fr", 0), "one");
    assert_eq!(plural_category("fr", 1), "one");
    assert_eq!(plural_category("fr", 2), "other");
    assert_eq!(plural_category("ru", 1), "one");
    assert_eq!(plural_category("ru", 2), "few");
    assert_eq!(plural_category("ru", 4), "few");
    assert_eq!(plural_category("ru", 5), "other");
    assert_eq!(plural_category("ru", 11), "other");
    assert_eq!(plural_category("ru", 12), "other");
    assert_eq!(plural_category("ru", 21), "one");
    assert_eq!(plural_category("ru", 22), "few");
    assert_eq!(plural_category("ja", 1), "other");
}

#[test]
fn cjk_fallbacks_loaded_even_in_english_locale() {
    let fallbacks = gerber_ui::icons::load_cjk_fallbacks_for_locale("en");
    #[cfg(windows)]
    {
        assert!(
            fallbacks.len() >= 2,
            "expected SC/JP/KR CJK fallback fonts to load on Windows even in English locale, got {}",
            fallbacks.len()
        );
    }
    let _ = fallbacks;
}

#[test]
fn dock_layout_save_and_restore_round_trip() {
    use craft_behavior::Axis;
    use craft_behavior::dock::{
        Column, DockEdge, Group, Layout, Node, SplitSize, Workspace as DockWorkspace,
    };
    use gerber_ui::dock::{
        GerberPanelId, default_dock_layout, layout_path_for_settings, load_dock_layout,
        save_dock_layout,
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "gerber_viewer_layout_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let settings_path = tmp_dir.join("settings.json");
    let layout_path = layout_path_for_settings(&settings_path);
    assert_eq!(layout_path, tmp_dir.join("layout.json"));

    // Missing file returns default layout
    assert_eq!(load_dock_layout(&layout_path), default_dock_layout());

    // Custom layout (widened left dock, Info docked on left below Layers) round-trips cleanly
    let custom_left = Column::new(vec![
        Group::new(vec![GerberPanelId::Layers], 0),
        Group::new(vec![GerberPanelId::Info], 0),
    ])
    .with_width(380.0);
    let custom_root = Node::split(
        Axis::X,
        SplitSize::Ratio(0.5),
        Node::dock(DockEdge::Start, vec![custom_left]),
        Node::tabs(vec![GerberPanelId::Viewport], 0),
    );
    let custom = DockWorkspace::new(Layout::new(Some(custom_root), Vec::new()));

    save_dock_layout(&layout_path, &custom);
    assert!(layout_path.is_file(), "layout.json should be written");
    let loaded = load_dock_layout(&layout_path);
    assert_eq!(loaded, custom, "custom dock layout must round-trip cleanly");

    // Corrupt JSON gracefully falls back to default layout
    std::fs::write(&layout_path, "{ not valid json").unwrap();
    assert_eq!(load_dock_layout(&layout_path), default_dock_layout());

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn all_ui_svg_icons_exist_in_craft_catalog() {
    use craft_behavior::IconId;
    use craft_ui::primitives::has_icon;
    use gerber_ui::icons::*;

    for name in [
        ICON_ADD,
        ICON_CLEAR,
        ICON_OPEN,
        ICON_CLOSE,
        ICON_WIREFRAME,
        ICON_SETTINGS,
        ICON_FLIP_X,
        ICON_FLIP_Y,
        ICON_EYE,
        ICON_EYE_OFF,
        ICON_FIT,
        ICON_OUTLINE,
        ICON_INVERT,
        ICON_CUBE,
        ICON_EXPORT,
    ] {
        assert!(
            has_icon(&IconId::new(name)),
            "built-in craft-ui icon '{name}' missing from catalog"
        );
    }
}
