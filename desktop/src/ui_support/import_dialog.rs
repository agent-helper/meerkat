use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{ProjectImportJob, ProjectImportOutcome, Provider};
pub(crate) fn result_lines(
    job: &ProjectImportJob,
    locale: Locale,
) -> Vec<(&'static str, String, bool)> {
    let mut lines: Vec<_> = job
        .outcomes
        .iter()
        .map(|outcome| result_line(outcome, locale))
        .collect();
    if let Some(error) = &job.persistence_error {
        lines.push((
            locale.text("Could not save projects", "项目列表未能保存"),
            error.message.clone(),
            true,
        ));
    }
    lines
}

fn result_line(outcome: &ProjectImportOutcome, locale: Locale) -> (&'static str, String, bool) {
    let source = match outcome.provider {
        Provider::Claude => "Claude",
        Provider::Codex => "Codex",
        Provider::Antigravity => "Antigravity",
    };
    let detail = match &outcome.result {
        Ok(counts) => {
            // What was left out, by why; a reason that left none out is not told.
            let parts = [
                (counts.added, locale.text("imported {n}", "已导入 {n} 个")),
                (
                    counts.already_listed,
                    locale.text("{n} already listed", "{n} 个已在列表中"),
                ),
                (
                    counts.unavailable,
                    locale.text(
                        "{n} missing or not usable as projects",
                        "{n} 个目录不存在或不能作为项目",
                    ),
                ),
            ];
            let told: Vec<String> = parts
                .into_iter()
                .enumerate()
                .filter(|&(i, (n, _))| i == 0 || n > 0)
                .map(|(_, (n, text))| text.replace("{n}", &n.to_string()))
                .collect();
            told.join(locale.text(", ", "，"))
        }
        Err(error) => error.message.clone(),
    };
    (source, detail, outcome.result.is_err())
}
