use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    Auto,
    Chinese,
    English,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    Chinese,
    English,
}

impl Language {
    pub fn resolve(self, system: Option<&str>) -> Locale {
        match self {
            Self::Chinese => Locale::Chinese,
            Self::English => Locale::English,
            Self::Auto => {
                let primary = system
                    .unwrap_or_default()
                    .split(['-', '_', '.'])
                    .next()
                    .unwrap_or_default();
                if primary.eq_ignore_ascii_case("zh") {
                    Locale::Chinese
                } else {
                    Locale::English
                }
            }
        }
    }

    pub fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Auto => locale.text("Automatic (system)", "自动（跟随系统）"),
            Self::Chinese => "中文",
            Self::English => "English",
        }
    }
}

impl Locale {
    pub fn text(self, english: &'static str, chinese: &'static str) -> &'static str {
        match self {
            Self::Chinese => chinese,
            Self::English => english,
        }
    }
}
