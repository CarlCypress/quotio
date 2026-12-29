//! Desktop language selection. Localize presentation strings only, never provider IDs,
//! account names, source data, API keys or control values.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

#[cfg(windows)]
fn system_zh() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: no arguments or pointer accesses. The result is a Windows LANGID.
    matches!(
        unsafe { GetUserDefaultUILanguage() },
        0x0804 | 0x1004 | 0x0004
    )
}

#[cfg(not(windows))]
fn system_zh() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| {
            let tag = value.to_lowercase().replace('_', "-");
            tag.starts_with("zh-cn") || tag.starts_with("zh-sg") || tag.starts_with("zh-hans")
        })
}

static ZH: AtomicBool = AtomicBool::new(false);

pub fn set(language: Language) {
    let chinese = match language {
        Language::System => system_zh(),
        Language::English => false,
        Language::SimplifiedChinese => true,
    };
    ZH.store(chinese, Ordering::Relaxed);
    gpui_kit::component::set_locale(if chinese { "zh-CN" } else { "en" });
}

pub fn zh() -> bool {
    ZH.load(Ordering::Relaxed)
}

pub fn tr(en: &'static str, cn: &'static str) -> &'static str {
    if zh() { cn } else { en }
}

// Keep interpolation compile-checked in both languages.
macro_rules! tr_format {
    ($en:literal, $cn:literal $($args:tt)*) => {
        if $crate::i18n::zh() {
            format!($cn $($args)*)
        } else {
            format!($en $($args)*)
        }
    }
}
pub(crate) use tr_format;

pub fn metric_label(label: &str) -> &str {
    if !zh() {
        return label;
    }
    match label {
        "Session" => "会话",
        "Weekly" => "每周",
        "Weekly (all models)" => "每周（全部模型）",
        "Daily" => "每日",
        "Monthly" => "每月",
        "Extra Usage" | "Extra usage" => "额外用量",
        "Credits" => "点数",
        "Requests" => "请求次数",
        "Usage" => "用量",
        "Quota" => "额度",
        "Remaining" => "剩余",
        "Used" => "已用",
        "Total" => "总计",
        "5 hours" => "5 小时",
        "7 days" => "7 天",
        "All models" => "全部模型",
        "Gemini Models" => "Gemini 模型",
        "Third-party Models" => "第三方模型",
        "Gemini Weekly" => "Gemini 每周",
        "Gemini Session" => "Gemini 会话",
        _ => label,
    }
}

pub fn month_day(date: time::OffsetDateTime) -> String {
    if zh() {
        format!("{}月{}日", date.month() as u8, date.day())
    } else {
        format!("{} {}", &date.month().to_string()[..3], date.day())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_language_uses_system_and_manual_choice_round_trips() {
        let mut prefs: crate::prefs::Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.language, Language::System);
        for language in [Language::English, Language::SimplifiedChinese] {
            prefs.language = language;
            let encoded = serde_json::to_string(&prefs).unwrap();
            let restored: crate::prefs::Prefs = serde_json::from_str(&encoded).unwrap();
            assert_eq!(restored.language, language);
        }
    }
}
