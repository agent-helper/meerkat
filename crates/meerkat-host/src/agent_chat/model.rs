//! Which of an Agent's models a conversation runs.
use crate::{domain::ModelOption, language::Locale};

/// Claude's option for the session's default model, which its settings decide.
pub const DEFAULT: &str = "default";

/// The option a session reporting `reported` runs: `applied` while it still runs that
/// (Claude's `default` and `opus` may both stand for the model reported), else the option
/// of that id, else a named one resolving to it, else the default.
pub fn current<'a>(
    options: &'a [ModelOption],
    reported: &str,
    applied: Option<&str>,
) -> Option<&'a ModelOption> {
    let runs = |o: &&ModelOption| o.runs(reported);
    options
        .iter()
        .filter(runs)
        .find(|o| Some(o.id.as_str()) == applied)
        .or_else(|| options.iter().find(|o| o.id == reported))
        .or_else(|| options.iter().filter(runs).find(|o| o.id != DEFAULT))
        .or_else(|| options.iter().find(runs))
}

/// Why a model chosen did not take: the Agent refused it, as its SDK says.
pub fn error_text(error: &str, locale: Locale) -> String {
    format!(
        "{} {error}",
        locale.text("Could not switch the model:", "未能切换模型：")
    )
}

/// Why a reasoning effort chosen did not take, as the Agent or its SDK says.
pub fn effort_error_text(error: &str, locale: Locale) -> String {
    format!(
        "{} {error}",
        locale.text(
            "Could not switch the reasoning effort:",
            "未能切换推理强度："
        )
    )
}

/// What a reasoning effort level is called; one not known here keeps the Agent's name.
pub fn effort_name(level: &str, locale: Locale) -> &str {
    match level {
        "low" => locale.text("Low", "低"),
        "medium" => locale.text("Medium", "中"),
        "high" => locale.text("High", "高"),
        "xhigh" => locale.text("Extra high", "超高"),
        "max" => locale.text("Max", "最高"),
        "ultra" => locale.text("Ultra", "极限"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn option(id: &str, resolved: Option<&str>) -> ModelOption {
        ModelOption {
            id: id.into(),
            name: id.to_uppercase(),
            resolved: resolved.map(String::from),
            ..Default::default()
        }
    }
    #[test]
    fn the_applied_option_wins_then_the_exact_id_then_a_named_alias() {
        let options = [
            option("default", Some("claude-opus-1")),
            option("opus", Some("claude-opus-1")),
            option("sonnet", Some("claude-sonnet-1")),
            option("claude-sonnet-1", None),
        ];
        let id = |reported, applied| current(&options, reported, applied).map(|o| o.id.as_str());
        assert_eq!(
            id("claude-opus-1", None),
            Some("opus"),
            "named over default"
        );
        assert_eq!(id("claude-opus-1", Some("default")), Some("default"));
        assert_eq!(
            id("claude-sonnet-1", None),
            Some("claude-sonnet-1"),
            "exact"
        );
        assert_eq!(id("claude-sonnet-1", Some("sonnet")), Some("sonnet"));
        // Applied, but the session runs something else now.
        assert_eq!(id("claude-sonnet-1", Some("opus")), Some("claude-sonnet-1"));
        assert_eq!(id("claude-unknown", None), None);
        let only_default = [option("default", Some("claude-opus-1"))];
        assert_eq!(
            current(&only_default, "claude-opus-1", None).map(|o| o.id.as_str()),
            Some("default")
        );
    }
}
