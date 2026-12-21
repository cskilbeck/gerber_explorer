use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocaleInfo {
    pub code: &'static str,
    pub native_name: &'static str,
}

pub const SUPPORTED_LOCALES: &[LocaleInfo] = &[
    LocaleInfo { code: "en", native_name: "English" },
    LocaleInfo { code: "fr", native_name: "Français" },
    LocaleInfo { code: "de", native_name: "Deutsch" },
    LocaleInfo { code: "es", native_name: "Español" },
    LocaleInfo { code: "nl", native_name: "Nederlands" },
    LocaleInfo { code: "ru", native_name: "Русский" },
    LocaleInfo { code: "zh-CN", native_name: "简体中文" },
    LocaleInfo { code: "ja", native_name: "日本語" },
    LocaleInfo { code: "ko", native_name: "한국어" },
];

pub fn embedded_catalog_json(code: &str) -> Option<&'static str> {
    match code {
        "en" => Some(include_str!("../../../../gerber_viewer/assets/i18n/en.json")),
        "fr" => Some(include_str!("../../../../gerber_viewer/assets/i18n/fr.json")),
        "de" => Some(include_str!("../../../../gerber_viewer/assets/i18n/de.json")),
        "es" => Some(include_str!("../../../../gerber_viewer/assets/i18n/es.json")),
        "nl" => Some(include_str!("../../../../gerber_viewer/assets/i18n/nl.json")),
        "ru" => Some(include_str!("../../../../gerber_viewer/assets/i18n/ru.json")),
        "zh-CN" => Some(include_str!("../../../../gerber_viewer/assets/i18n/zh-CN.json")),
        "ja" => Some(include_str!("../../../../gerber_viewer/assets/i18n/ja.json")),
        "ko" => Some(include_str!("../../../../gerber_viewer/assets/i18n/ko.json")),
        _ => None,
    }
}

fn match_supported_tag(tag: &str) -> Option<&'static str> {
    let norm = tag.trim().replace('_', "-").to_ascii_lowercase();
    if norm.is_empty() {
        return None;
    }
    for loc in SUPPORTED_LOCALES {
        if loc.code.to_ascii_lowercase() == norm {
            return Some(loc.code);
        }
    }
    let primary = norm.split('-').next().unwrap_or("");
    if primary == "zh" {
        return Some("zh-CN");
    }
    for loc in SUPPORTED_LOCALES {
        let loc_primary = loc.code.split('-').next().unwrap_or("").to_ascii_lowercase();
        if loc_primary == primary {
            return Some(loc.code);
        }
    }
    None
}

pub fn resolve_locale(language_setting: &str) -> &'static str {
    let trimmed = language_setting.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("system") {
        return match_supported_tag(trimmed).unwrap_or("en");
    }
    for tag in sys_locale::get_locales() {
        if let Some(matched) = match_supported_tag(&tag) {
            return matched;
        }
    }
    if let Some(tag) = sys_locale::get_locale()
        && let Some(matched) = match_supported_tag(&tag)
    {
        return matched;
    }
    "en"
}

pub fn plural_category(locale: &str, n: usize) -> &'static str {
    match locale {
        "zh-CN" | "ja" | "ko" => "other",
        "ru" => {
            let mod10 = n % 10;
            let mod100 = n % 100;
            if mod10 == 1 && mod100 != 11 {
                "one"
            } else if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
                "few"
            } else {
                "other"
            }
        }
        "fr" => {
            if n == 0 || n == 1 {
                "one"
            } else {
                "other"
            }
        }
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum FmtArg<'a> {
    Str(&'a str),
    Int(i64),
    Usize(usize),
    Float(f64),
}

impl<'a> From<&'a str> for FmtArg<'a> {
    fn from(v: &'a str) -> Self {
        Self::Str(v)
    }
}

impl<'a> From<&'a String> for FmtArg<'a> {
    fn from(v: &'a String) -> Self {
        Self::Str(v.as_str())
    }
}

impl From<i32> for FmtArg<'_> {
    fn from(v: i32) -> Self {
        Self::Int(v as i64)
    }
}

impl From<usize> for FmtArg<'_> {
    fn from(v: usize) -> Self {
        Self::Usize(v)
    }
}

impl From<f64> for FmtArg<'_> {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl FmtArg<'_> {
    fn format_with(&self, spec: &str) -> String {
        match *self {
            Self::Str(s) => s.to_string(),
            Self::Int(v) => format_int(v as i128, spec),
            Self::Usize(v) => format_int(v as i128, spec),
            Self::Float(v) => format_float(v, spec),
        }
    }
}

fn format_int(v: i128, spec: &str) -> String {
    if let Ok(width) = spec.trim().parse::<usize>() {
        return format!("{v:>width$}");
    }
    v.to_string()
}

fn format_float(v: f64, spec: &str) -> String {
    let s = spec.trim();
    if s == "g" || s == "G" {
        return format_general_f64(v);
    }
    if let Some(rest) = s.strip_prefix('.')
        && let Some(prec_str) = rest.strip_suffix('f')
        && let Ok(prec) = prec_str.parse::<usize>()
    {
        return format!("{v:.prec$}");
    }
    format_general_f64(v)
}

/// Mimics C++ `{:g}` (6 significant digits, trimming trailing fractional zeros).
pub fn format_general_f64(v: f64) -> String {
    if !v.is_finite() {
        return format!("{v}");
    }
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    if !(1e-4..1e6).contains(&abs) {
        return format!("{v:.5e}");
    }
    let digits = (abs.log10().floor() as i32).max(-4);
    let frac = (5 - digits).max(0) as usize;
    let s = format!("{v:.frac$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Positional formatter supporting `{0}`, `{0:.4f}`, `{0:.1f}`, `{0:g}`, `{0:5}`, `{{`, `}}`.
pub fn format_template(template: &str, args: &[FmtArg<'_>]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                out.push('{');
                i += 2;
                continue;
            }
            if let Some(rel_end) = template[i + 1..].find('}') {
                let end = i + 1 + rel_end;
                let inner = &template[i + 1..end];
                let (idx_str, spec) = match inner.split_once(':') {
                    Some((a, b)) => (a, b),
                    None => (inner, ""),
                };
                if let Ok(idx) = idx_str.parse::<usize>()
                    && let Some(arg) = args.get(idx)
                {
                    out.push_str(&arg.format_with(spec));
                } else {
                    out.push_str(&template[i..=end]);
                }
                i = end + 1;
                continue;
            }
        } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
            out.push('}');
            i += 2;
            continue;
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub struct I18n {
    english: HashMap<String, String>,
    active: HashMap<String, String>,
    current_locale: &'static str,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new("system")
    }
}

impl I18n {
    pub fn new(language_setting: &str) -> Self {
        let mut english = HashMap::new();
        load_catalog_into("en", &mut english);
        let mut me = Self {
            english,
            active: HashMap::new(),
            current_locale: "",
        };
        me.set_locale(language_setting);
        me
    }

    pub fn set_locale(&mut self, language_setting: &str) -> bool {
        let resolved = resolve_locale(language_setting);
        if resolved == self.current_locale && !self.active.is_empty() {
            return false;
        }
        self.active = self.english.clone();
        if resolved != "en" {
            load_catalog_into(resolved, &mut self.active);
        }
        self.current_locale = resolved;
        log::info!("Active locale: {}", self.current_locale);
        true
    }

    pub fn current_locale(&self) -> &'static str {
        self.current_locale
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(v) = self.active.get(key) {
            return v.as_str();
        }
        if let Some(v) = self.english.get(key) {
            return v.as_str();
        }
        key
    }

    pub fn tr_owned(&self, key: &str) -> String {
        self.tr(key).to_owned()
    }

    pub fn tr_fmt(&self, key: &str, args: &[FmtArg<'_>]) -> String {
        format_template(self.tr(key), args)
    }

    pub fn tr_plural(&self, base_key: &str, count: usize) -> String {
        let cat = plural_category(self.current_locale, count);
        let specific = format!("{base_key}.{cat}");
        let tmpl = self
            .active
            .get(&specific)
            .or_else(|| self.active.get(&format!("{base_key}.other")))
            .map(|s| s.as_str())
            .unwrap_or(base_key);
        format_template(tmpl, &[FmtArg::Usize(count)])
    }
}

fn load_catalog_into(code: &str, dst: &mut HashMap<String, String>) {
    let Some(raw) = embedded_catalog_json(code) else {
        log::warn!("Embedded localization catalog not found: {code}");
        return;
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(raw) else {
        log::warn!("Failed to parse localization catalog: {code}");
        return;
    };
    for (k, v) in map {
        if k.starts_with('_') {
            continue;
        }
        if let Some(s) = v.as_str() {
            dst.insert(k, s.to_string());
        }
    }
}
