// Interface language: Russian or English. Chosen in the tray menu (config key
// `lang`); until then it follows the system language.

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    Ru,
    En,
}

/// Language by its tag (`ru`, `ru-RU`, `en-US`…): Russian for `ru`, English for everything else.
fn from_tag(tag: &str) -> Lang {
    let tag = tag.trim().to_ascii_lowercase();
    if tag == "ru" || tag.starts_with("ru-") || tag.starts_with("ru_") { Lang::Ru } else { Lang::En }
}

#[cfg(windows)]
fn system() -> Lang {
    // the low 10 bits of a language id are the primary language; 0x19 is Russian
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    if id & 0x3ff == 0x19 { Lang::Ru } else { Lang::En }
}

#[cfg(target_os = "macos")]
fn system() -> Lang {
    // the first of the languages the user has ordered in System Settings
    #[allow(unused_unsafe)]
    let first = unsafe { objc2_foundation::NSLocale::preferredLanguages() }.firstObject();
    first.map_or(Lang::En, |tag| from_tag(&tag.to_string()))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system() -> Lang {
    std::env::var("LANG").map_or(Lang::En, |tag| from_tag(&tag))
}

/// The language of this process. It is read once: after a switch in the menu the tray restarts itself.
pub fn current() -> Lang {
    // tests compare against Russian strings, whatever the system language is
    if cfg!(test) {
        return Lang::Ru;
    }
    static LANG: OnceLock<Lang> = OnceLock::new();
    // SHOT_TEST_LANG overrides the language for a self-test
    let chosen = || std::env::var("SHOT_TEST_LANG").ok().or_else(crate::config::lang);
    *LANG.get_or_init(|| chosen().map_or_else(system, |tag| from_tag(&tag)))
}

fn pick<T>(lang: Lang, ru: T, en: T) -> T {
    match lang {
        Lang::Ru => ru,
        Lang::En => en,
    }
}

/// The string for the current language.
pub fn t(ru: &'static str, en: &'static str) -> &'static str {
    pick(current(), ru, en)
}

/// Saves the other language as the chosen one; it takes effect in processes started afterwards.
pub fn switch() {
    crate::config::set_lang(pick(current(), "en", "ru"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_tag_is_russian_only_for_ru() {
        assert_eq!(from_tag("ru"), Lang::Ru);
        assert_eq!(from_tag("ru-RU"), Lang::Ru);
        assert_eq!(from_tag("ru_RU.UTF-8"), Lang::Ru);
        assert_eq!(from_tag(" RU \n"), Lang::Ru);
        assert_eq!(from_tag("en-US"), Lang::En);
        assert_eq!(from_tag("rus"), Lang::En);
        assert_eq!(from_tag("de"), Lang::En);
        assert_eq!(from_tag(""), Lang::En);
    }

    #[test]
    fn pick_takes_the_string_of_the_language() {
        assert_eq!(pick(Lang::Ru, "да", "yes"), "да");
        assert_eq!(pick(Lang::En, "да", "yes"), "yes");
    }
}
