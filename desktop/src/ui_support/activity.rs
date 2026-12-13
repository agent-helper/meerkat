use super::progress::plural;
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{ActivityKind, ActivityStep as Step, FileChangeKind as Change};
pub(crate) fn summary<'s>(steps: impl IntoIterator<Item = &'s Step>, locale: Locale) -> String {
    let mut files: Vec<(&str, Change)> = Vec::new();
    let mut reads = std::collections::HashSet::new();
    let (mut commands, mut agents) = (0, 0);
    for step in steps {
        match &step.kind {
            ActivityKind::File(file) => match files.iter_mut().find(|(path, _)| *path == file.path)
            {
                // A file edited after its creation is still a created one.
                Some((_, change)) => {
                    if !(*change == Change::Create && file.change == Change::Edit) {
                        *change = file.change;
                    }
                }
                None => files.push((&file.path, file.change)),
            },
            ActivityKind::Command(_) => commands += 1,
            ActivityKind::Subagent(_) => agents += 1,
            ActivityKind::Tool(tool) if tool.name == "read_file" && !tool.input.is_empty() => {
                reads.insert(tool.input.as_str());
            }
            ActivityKind::Tool(_) | ActivityKind::Unknown => {}
        }
    }
    let count = |change| files.iter().filter(|(_, c)| *c == change).count();
    let mut parts = Vec::new();
    let mut file_part = |n: usize, english: &str, chinese: &str| {
        if n > 0 {
            parts.push(match locale {
                Locale::Chinese => format!("{chinese} {n} 个文件"),
                Locale::English => format!("{english} {n} {}", plural(n, "file")),
            });
        }
    };
    file_part(reads.len(), "Read", "已读取");
    file_part(count(Change::Create), "Created", "已创建");
    file_part(count(Change::Edit), "Edited", "已编辑");
    file_part(count(Change::Delete), "Deleted", "已删除");
    if commands > 0 {
        parts.push(match locale {
            Locale::Chinese => format!("运行了 {commands} 条命令"),
            Locale::English => format!("Ran {commands} {}", plural(commands, "command")),
        });
    }
    if agents > 0 {
        parts.push(match locale {
            Locale::Chinese => format!("运行了 {agents} 个后台 Agent"),
            Locale::English => format!("Ran {agents} background {}", plural(agents, "agent")),
        });
    }
    parts.join(locale.text(", ", "，"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_protocol::view::{
        ActivityView as Activity, CommandActivity, DiffHunk, FileChange,
        SubagentDetails as Subagent, SubagentState,
    };
    fn step(kind: ActivityKind) -> Step {
        Step {
            summary: String::new(),
            kind,
        }
    }

    fn file(path: &str, change: Change, added: u64, removed: u64) -> Step {
        let mut lines: Vec<String> = (0..added).map(|n| format!("+new {n}")).collect();
        lines.extend((0..removed).map(|n| format!("-old {n}")));
        step(ActivityKind::File(FileChange {
            path: path.into(),
            from: None,
            change,
            added,
            removed,
            hunks: vec![DiffHunk {
                old_start: 1,
                new_start: 1,
                lines,
            }],
            truncated: false,
        }))
    }

    fn command(text: &str, failed: bool) -> Step {
        step(ActivityKind::Command(CommandActivity {
            command: text.into(),
            description: None,
            failed,
        }))
    }

    fn agent() -> Step {
        step(ActivityKind::Subagent(Subagent {
            tool_use_id: "toolu_1".into(),
            agent_id: None,
            title: Some("t".into()),
            agent_type: None,
            background: Some(true),
            status: SubagentState::Running,
            started_at_ms: None,
            duration_ms: None,
            total_tokens: None,
            tool_count: None,
            summary: None,
        }))
    }
    #[test]
    fn reads_and_commands_have_distinct_counts() {
        let read = step(ActivityKind::Tool(meerkat_protocol::view::ToolCall {
            id: "history-step-1".into(),
            native_id: None,
            native_turn_id: None,
            name: "read_file".into(),
            input: "README.md".into(),
            output: None,
            state: meerkat_protocol::view::ToolState::Completed,
            output_truncated: false,
            output_cursor: None,
        }));
        assert_eq!(
            summary([&read, &read, &command("pwd", false)], Locale::Chinese),
            "已读取 1 个文件，运行了 1 条命令"
        );
    }

    #[test]
    fn summaries_count_each_file_once_in_the_phones_order() {
        let activity = Activity {
            after: 1,
            steps: vec![
                file("/p/a", Change::Edit, 2, 1),
                file("/p/b", Change::Create, 3, 0),
                file("/p/b", Change::Edit, 1, 1),
                file("/p/c", Change::Delete, 0, 4),
                command("ls", false),
                command("pwd", false),
                agent(),
            ],
        };
        assert_eq!(
            summary(&activity.steps, Locale::Chinese),
            "已创建 1 个文件，已编辑 1 个文件，已删除 1 个文件，运行了 2 条命令，运行了 1 个后台 Agent"
        );
        assert_eq!(
            summary(&activity.steps, Locale::English),
            "Created 1 file, Edited 1 file, Deleted 1 file, Ran 2 commands, Ran 1 background agent"
        );
        let commands_only = Activity {
            after: 1,
            steps: vec![command("ls", false)],
        };
        assert_eq!(
            summary(&commands_only.steps, Locale::English),
            "Ran 1 command"
        );
    }
}
