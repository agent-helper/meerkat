//! The language the system prefers, for `Language::Auto`. The desktop reads it itself, as
//! the Host does for its own texts: it localizes what the protocol carries as codes.

use meerkat_presentation::language::{Language, Locale};

/// The system's preferred language as Meerkat speaks it: Chinese for `zh…`, else English.
pub fn system_locale() -> Locale {
    Language::Auto.resolve(system_language().as_deref())
}

/// The first preferred language's tag, e.g. `zh-Hans-CN`.
#[cfg(target_os = "macos")]
fn system_language() -> Option<String> {
    objc2_foundation::NSLocale::preferredLanguages()
        .firstObject()
        .map(|tag| tag.to_string())
}

#[cfg(target_os = "windows")]
fn system_language() -> Option<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut count = 0;
    let mut length = 0;
    // SAFETY: A null buffer requests the required size; both output pointers are valid.
    let sized = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut length,
        )
    };
    if sized == 0 || length == 0 {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: The writable buffer has the length reported by Windows.
    let loaded = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if loaded == 0 {
        return None;
    }
    let end = buffer.iter().position(|&unit| unit == 0)?;
    Some(String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_language() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_language_resolves_as_automatic_does() {
        let language = system_language();
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            assert!(
                language.as_deref().is_some_and(|tag| !tag.is_empty()),
                "{language:?}"
            );
        }
        let locale = system_locale();
        assert_eq!(locale, Language::Auto.resolve(language.as_deref()));
        assert!(matches!(locale, Locale::Chinese | Locale::English));
    }
}
