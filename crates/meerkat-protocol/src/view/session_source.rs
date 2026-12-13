use super::{ProtocolError, validate_text};
use crate::v1 as pb;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionSource {
    Meerkat,
    ClaudeOfficial,
    ClaudeThirdParty,
    CodexOfficial,
    CodexThirdParty,
    AntigravityOfficial,
    AntigravityThirdParty,
}

impl SessionSource {
    pub fn category(self) -> SessionSourceCategory {
        match self {
            Self::Meerkat => SessionSourceCategory::Meerkat,
            Self::ClaudeOfficial | Self::CodexOfficial | Self::AntigravityOfficial => {
                SessionSourceCategory::Official
            }
            Self::ClaudeThirdParty | Self::CodexThirdParty | Self::AntigravityThirdParty => {
                SessionSourceCategory::ThirdParty
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionSourceCategory {
    Meerkat,
    Official,
    ThirdParty,
}

impl TryFrom<i32> for SessionSourceCategory {
    type Error = ProtocolError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match pb::SessionSourceCategory::try_from(value) {
            Ok(pb::SessionSourceCategory::Meerkat) => Ok(Self::Meerkat),
            Ok(pb::SessionSourceCategory::Official) => Ok(Self::Official),
            Ok(pb::SessionSourceCategory::ThirdParty) => Ok(Self::ThirdParty),
            _ => Err(ProtocolError::InvalidField("source_category")),
        }
    }
}

impl From<SessionSourceCategory> for i32 {
    fn from(value: SessionSourceCategory) -> Self {
        (match value {
            SessionSourceCategory::Meerkat => pb::SessionSourceCategory::Meerkat,
            SessionSourceCategory::Official => pb::SessionSourceCategory::Official,
            SessionSourceCategory::ThirdParty => pb::SessionSourceCategory::ThirdParty,
        }) as i32
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionSourceInfo {
    pub category: SessionSourceCategory,
    /// Raw value recorded by the provider (e.g. Codex `originator`, Claude `entrypoint`),
    /// empty when absent in legacy transcripts.
    pub raw_value: String,
    /// Human-readable display label shown in client UI.
    pub display_name: String,
}

impl TryFrom<pb::SessionSourceInfo> for SessionSourceInfo {
    type Error = ProtocolError;

    fn try_from(v: pb::SessionSourceInfo) -> Result<Self, Self::Error> {
        if v.raw_value.len() > 128 || v.raw_value.chars().any(char::is_control) {
            return Err(ProtocolError::InvalidField("source_raw_value"));
        }
        validate_text(&v.display_name, "source_display_name", 128)?;
        Ok(Self {
            category: SessionSourceCategory::try_from(v.category)?,
            raw_value: v.raw_value,
            display_name: v.display_name,
        })
    }
}

impl From<SessionSourceInfo> for pb::SessionSourceInfo {
    fn from(v: SessionSourceInfo) -> Self {
        Self {
            category: v.category.into(),
            raw_value: v.raw_value,
            display_name: v.display_name,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SessionSourceFilter {
    pub hide_claude_official: bool,
    pub hide_claude_third_party: bool,
    pub hide_codex_official: bool,
    pub hide_codex_third_party: bool,
    pub hide_antigravity_official: bool,
    pub hide_antigravity_third_party: bool,
}

impl SessionSourceFilter {
    pub fn includes(self, source: SessionSource) -> bool {
        match source {
            SessionSource::Meerkat => true,
            SessionSource::ClaudeOfficial => !self.hide_claude_official,
            SessionSource::ClaudeThirdParty => !self.hide_claude_third_party,
            SessionSource::CodexOfficial => !self.hide_codex_official,
            SessionSource::CodexThirdParty => !self.hide_codex_third_party,
            SessionSource::AntigravityOfficial => !self.hide_antigravity_official,
            SessionSource::AntigravityThirdParty => !self.hide_antigravity_third_party,
        }
    }

    pub fn to_wire(self) -> Option<pb::SessionSourceFilter> {
        (self != Self::default()).then_some(pb::SessionSourceFilter {
            hide_claude_official: self.hide_claude_official,
            hide_claude_third_party: self.hide_claude_third_party,
            hide_codex_official: self.hide_codex_official,
            hide_codex_third_party: self.hide_codex_third_party,
            hide_antigravity_official: self.hide_antigravity_official,
            hide_antigravity_third_party: self.hide_antigravity_third_party,
        })
    }

    pub fn from_wire(filter: Option<pb::SessionSourceFilter>) -> Self {
        let filter = filter.unwrap_or_default();
        Self {
            hide_claude_official: filter.hide_claude_official,
            hide_claude_third_party: filter.hide_claude_third_party,
            hide_codex_official: filter.hide_codex_official,
            hide_codex_third_party: filter.hide_codex_third_party,
            hide_antigravity_official: filter.hide_antigravity_official,
            hide_antigravity_third_party: filter.hide_antigravity_third_party,
        }
    }
}
