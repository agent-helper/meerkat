//! Read the CLI's summary index for discovery and its ordered trajectory steps on demand.
use super::{
    Answer, Body, Listing, Message, Origin, Provider, Question, Role, Session, Transcript,
    activity, plan, subagents,
};
use prost::Message as _;
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::HashSet,
    path::Path,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

pub(crate) const INDEX: &str = "conversation_summaries.db";

fn open(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("Cannot open agy history at {}: {e}", path.display()))
}

fn workspace_path(uri: &str) -> Option<std::path::PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

/// Project import reads the full workspace index independently of the capped session list.
pub(crate) fn project_roots(root: &Path) -> Result<Vec<String>, String> {
    #[derive(serde::Deserialize)]
    struct Settings {
        #[serde(default, rename = "trustedWorkspaces")]
        workspaces: Vec<std::path::PathBuf>,
    }

    let mut paths = std::collections::BTreeSet::new();
    let settings = root.join("settings.json");
    match std::fs::read(&settings) {
        Ok(bytes) => {
            let settings: Settings = serde_json::from_slice(&bytes)
                .map_err(|e| format!("Invalid {}: {e}", settings.display()))?;
            paths.extend(settings.workspaces.into_iter().filter(|p| p.is_absolute()));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Cannot read {}: {e}", settings.display())),
    }

    let index = root.join(INDEX);
    if index.try_exists().map_err(|e| e.to_string())? {
        let db = open(&index)?;
        let mut query = db
            .prepare("SELECT DISTINCT workspace_uris FROM conversation_summaries")
            .map_err(|e| format!("Cannot list agy workspaces: {e}"))?;
        let rows = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let raw = row.map_err(|e| e.to_string())?;
            let uris = serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default();
            paths.extend(uris.iter().filter_map(|uri| workspace_path(uri)));
        }
    }
    Ok(paths
        .into_iter()
        .filter_map(|p| p.into_os_string().into_string().ok())
        .collect())
}

pub(crate) fn list(host: &Path, cli: Option<&Path>) -> Result<Listing, String> {
    let mut listing = super::list(Provider::Antigravity, host)?;
    let Some(root) = cli else { return Ok(listing) };
    match native_sessions(root) {
        Ok((sessions, running, modes)) => {
            listing.agy_running = Some(running);
            listing.agy_modes = modes;
            // ACP sessions can occur in both stores. Prefer the Host's richer transcript.
            let owned: HashSet<_> = listing.sessions.iter().map(|s| s.id.clone()).collect();
            listing
                .sessions
                .extend(sessions.into_iter().filter(|s| !owned.contains(&s.id)));
            listing
                .sessions
                .sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
            listing.sessions.truncate(super::MAX_SESSIONS);
            listing.gone_dirs = super::gone_dirs(&listing.sessions);
        }
        Err(error) => {
            listing.warning = Some(match listing.warning {
                Some(previous) => format!("{previous}\n{error}"),
                None => error,
            });
        }
    }
    Ok(listing)
}

type Running = std::collections::BTreeSet<String>;

type Modes = std::collections::HashMap<String, String>;

fn native_sessions(root: &Path) -> Result<(Vec<Session>, Running, Modes), String> {
    let index = root.join(INDEX);
    if !index.try_exists().map_err(|e| e.to_string())? {
        return Ok(Default::default());
    }
    let db = open(&index)?;
    let columns = db
        .prepare("PRAGMA table_info(conversation_summaries)")
        .and_then(|mut query| {
            query
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<HashSet<_>>>()
        })
        .map_err(|error| error.to_string())?;
    let busy = match (
        columns.contains("status"),
        columns.contains("not_fully_idle"),
    ) {
        (true, true) => "status = 'CASCADE_RUN_STATUS_RUNNING' OR not_fully_idle",
        (true, false) => "status = 'CASCADE_RUN_STATUS_RUNNING'",
        _ => "0",
    };
    let alive = if columns.contains("killed") {
        "NOT killed"
    } else {
        "1"
    };
    // A parent may be idle while delegated trajectories are still working.
    let parents = if columns.contains("parent_conversation_id") {
        "UNION SELECT s.parent_conversation_id FROM conversation_summaries s
         JOIN working w ON w.id = s.conversation_id WHERE s.parent_conversation_id != ''"
    } else {
        ""
    };
    let active = format!("({alive} AND conversation_id IN (SELECT id FROM working))");
    let reported = if columns.contains("raw_summary") {
        "raw_summary"
    } else {
        "NULL"
    };
    let mut query = db
        .prepare(&format!(
            "WITH RECURSIVE working(id) AS (SELECT conversation_id FROM conversation_summaries WHERE ({busy}) AND {alive} {parents})
             SELECT conversation_id, COALESCE(NULLIF(title, ''), NULLIF(preview, ''), conversation_id),
                    workspace_uris, unixepoch(last_modified_time), {active}, {reported}
             FROM conversation_summaries
             WHERE nesting_depth = 0 AND (step_count > 0 OR ({active}))
             ORDER BY last_modified_time DESC, conversation_id
             LIMIT ?1"),
        )
        .map_err(|e| format!("Cannot list agy history: {e}"))?;
    let rows = query
        .query_map([super::MAX_SESSIONS as u32], |row| {
            let id: String = row.get(0)?;
            let uris: String = row.get(2)?;
            let cwd = serde_json::from_str::<Vec<String>>(&uris)
                .unwrap_or_default()
                .into_iter()
                .find_map(|uri| workspace_path(&uri))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let updated = row.get::<_, Option<i64>>(3)?.unwrap_or_default().max(0) as u64;
            Ok((
                id,
                row.get::<_, String>(1)?,
                cwd,
                updated,
                row.get::<_, bool>(4)?,
                row.get_ref(5)?.as_blob().ok().and_then(summary_mode),
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut sessions = Vec::new();
    let mut running = Running::new();
    let mut modes = Modes::new();
    let mut launches = None;
    let configured = settings_mode(&root.join("settings.json"));
    for row in rows {
        let (id, title, cwd, updated, active, reported) = row.map_err(|e| e.to_string())?;
        if !crate::remote::updates::valid_uuid(&id) {
            continue;
        }
        if active {
            running.insert(id.clone());
        }
        let mode = reported
            .map(str::to_owned)
            .or_else(|| {
                launches
                    .get_or_insert_with(|| launch_modes(root))
                    .get(&id)
                    .cloned()
            })
            .or_else(|| configured.clone())
            .unwrap_or_else(|| "auto (default)".into());
        modes.insert(id.clone(), mode);
        let path = root.join("conversations").join(format!("{id}.db"));
        sessions.push(Session {
            provider: Provider::Antigravity,
            id,
            title,
            cwd,
            source: Some(super::SessionSource::AntigravityOfficial),
            source_raw: Some("antigravity-cli".into()),
            origin: Origin::File(path),
            updated: UNIX_EPOCH + Duration::from_secs(updated),
        });
    }
    Ok((sessions, running, modes))
}

// CascadeTrajectorySummary.annotations.cli_settings.agent_mode in the CLI summary index.
#[derive(prost::Message)]
struct Summary {
    #[prost(message, optional, tag = "15")]
    annotations: Option<Annotations>,
}
#[derive(prost::Message)]
struct Annotations {
    #[prost(message, optional, tag = "22")]
    cli_settings: Option<CliSettings>,
}
#[derive(prost::Message)]
struct CliSettings {
    #[prost(int32, tag = "1")]
    agent_mode: i32,
}

fn summary_mode(bytes: &[u8]) -> Option<&'static str> {
    match Summary::decode(bytes)
        .ok()?
        .annotations?
        .cli_settings?
        .agent_mode
    {
        1 => Some("default"),
        2 => Some("accept-edits"),
        3 => Some("plan"),
        _ => None,
    }
}

fn mode_name(value: &str) -> Option<String> {
    match value {
        "" => Some("default".into()),
        "auto" | "default" | "accept-edits" | "plan" => Some(value.into()),
        _ => None,
    }
}

fn json_mode(json: &[u8]) -> Option<String> {
    let settings: serde_json::Value = serde_json::from_slice(json).ok()?;
    mode_name(settings.get("agentMode")?.as_str()?)
}

fn settings_mode(path: &Path) -> Option<String> {
    use std::io::Read;
    // A CLI override may name a device or pipe. Only inspect ordinary JSON files.
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut json = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut json).ok()?;
    json_mode(&json)
}

fn launch_modes(root: &Path) -> Modes {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut modes = Modes::new();
    let present = crate::live::scan_presence(root);
    if present.is_empty() {
        return modes;
    }
    let Ok(mut system) = System::new() else {
        return modes;
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let pids: Vec<_> = system
        .processes()
        .iter()
        .filter(|(_, p)| matches!(p.name().to_str(), Some("agy" | "agy.exe")))
        .map(|(pid, _)| *pid)
        .collect();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always),
    );
    for pid in pids {
        let Some(process) = system.process(pid) else {
            continue;
        };
        let args = process.cmd().iter().skip(1).filter_map(|v| v.to_str());
        if let Some(mode) = launch_mode(args, process.cwd()) {
            for id in process_sessions(root, pid.as_u32(), &present) {
                modes.insert(id, mode.clone());
            }
        }
    }
    modes
}

fn launch_mode<'a>(args: impl IntoIterator<Item = &'a str>, cwd: Option<&Path>) -> Option<String> {
    let mut args = args.into_iter();
    let mut mode = None;
    let mut settings = None;

    while let Some(arg) = args.next() {
        let (flag, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        let mut value = || inline.or_else(|| args.next());
        match flag {
            "--mode" => mode = value().and_then(mode_name),

            "--settings" => {
                settings = value().and_then(|v| {
                    if v.trim_start().starts_with('{') {
                        json_mode(v.as_bytes())
                    } else {
                        cwd.and_then(|cwd| settings_mode(&cwd.join(v)))
                    }
                })
            }
            "--conversation"
            | "--resume"
            | "-r"
            | "--prompt"
            | "-p"
            | "--prompt-interactive"
            | "-i"
            | "--model"
            | "--project"
            | "--agent"
            | "--effort"
            | "--add-dir"
            | "--log-file"
            | "--json-schema"
            | "--input-format"
            | "--output-format"
            | "--print-timeout" => {
                value();
            }
            "--" => break,
            _ => {}
        }
    }
    mode.or(settings)
}

// Match fresh interactive sessions by the presence file held by this particular process.
fn process_sessions(root: &Path, pid: u32, present: &Running) -> Vec<String> {
    #[cfg(target_os = "macos")]
    let paths: Vec<std::path::PathBuf> = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-p", &pid.to_string(), "-Fn"])
        .output()
        .ok()
        .into_iter()
        .flat_map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|line| line.strip_prefix('n').map(std::path::PathBuf::from))
                .collect::<Vec<_>>()
        })
        .collect();
    #[cfg(target_os = "linux")]
    let paths: Vec<_> = std::fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .collect();
    #[cfg(windows)]
    let paths: Vec<_> = present
        .iter()
        .map(|id| root.join("presence").join(format!("{id}.lock")))
        .filter(|path| windows_file_has_process(path, pid))
        .collect();
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let paths: Vec<std::path::PathBuf> = {
        let _ = pid;
        Vec::new()
    };
    let presence = root.join("presence");
    paths
        .iter()
        .filter(|p| p.parent() == Some(&presence) && p.extension().is_some_and(|ext| ext == "lock"))
        .filter_map(|p| p.file_stem()?.to_str())
        .filter(|id| present.contains(*id))
        .map(str::to_owned)
        .collect()
}

#[cfg(windows)]
fn windows_file_has_process(path: &Path, pid: u32) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Wdk::Storage::FileSystem::{
        FileProcessIdsUsingFileInformation, NtQueryInformationFile,
    };
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    // FILE_PROCESS_IDS_USING_FILE_INFORMATION starts with a ULONG count padded
    // to pointer alignment, followed by an array of ULONG_PTR process IDs.
    let mut owners = [0usize; 32];
    let mut status = windows_sys::Win32::System::IO::IO_STATUS_BLOCK::default();
    // SAFETY: the synchronous file and aligned output buffer remain live throughout the call.
    let result = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut status,
            owners.as_mut_ptr().cast(),
            std::mem::size_of_val(&owners) as u32,
            FileProcessIdsUsingFileInformation,
        )
    };
    result >= 0
        && owners
            .get(1..)
            .is_some_and(|ids| ids.iter().take(owners[0]).any(|id| *id == pid as usize))
}

// The CLI stores a protobuf step envelope. Decode only the user-visible text fields.
#[derive(prost::Message)]
struct Step {
    #[prost(message, optional, tag = "19")]
    user: Option<UserInput>,
    #[prost(message, optional, tag = "20")]
    assistant: Option<PlannerResponse>,
}
#[derive(prost::Message)]
struct UserInput {
    #[prost(string, tag = "2")]
    text: String,
}
#[derive(prost::Message)]
struct PlannerResponse {
    #[prost(message, repeated, tag = "7")]
    calls: Vec<ToolCall>,
    #[prost(string, tag = "1")]
    text: String,
    #[prost(string, tag = "8")]
    rendered: String,
}

#[derive(prost::Message)]
struct Metadata {
    #[prost(message, optional, tag = "4")]
    call: Option<ToolCall>,
}
#[derive(prost::Message)]
struct ToolCall {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    name: String,
    #[prost(string, tag = "3")]
    args: String,
}

// Only ask_question needs the interaction, run_command the typed exit code.
// Other output (including complete files and images) stays in SQLite.
#[derive(prost::Message)]
struct ToolStep {
    #[prost(message, optional, tag = "147")]
    interaction: Option<Interaction>,
    #[prost(message, optional, tag = "140")]
    tool: Option<ToolResult>,
}
#[derive(prost::Message)]
struct ToolResult {
    #[prost(message, optional, tag = "2")]
    output: Option<ToolOutput>,
}
#[derive(prost::Message)]
struct ToolOutput {
    #[prost(message, optional, tag = "6")]
    typed: Option<TypedResult>,
}
#[derive(prost::Message)]
struct TypedResult {
    #[prost(string, tag = "1")]
    type_url: String,
    #[prost(bytes, tag = "2")]
    value: Vec<u8>,
}
#[derive(prost::Message)]
struct RunCommand {
    #[prost(int32, tag = "1")]
    exit_code: i32,
}
#[derive(prost::Message)]
struct Interaction {
    #[prost(message, optional, tag = "2")]
    response: Option<QuestionResponse>,
}
#[derive(prost::Message)]
struct QuestionResponse {
    #[prost(message, optional, tag = "22")]
    answers: Option<Answers>,
}
#[derive(prost::Message)]
struct Answers {
    #[prost(message, repeated, tag = "1")]
    items: Vec<Answered>,
}
#[derive(prost::Message)]
struct Answered {
    #[prost(string, tag = "1")]
    title: String,
    #[prost(message, repeated, tag = "2")]
    options: Vec<Choice>,
    #[prost(string, repeated, tag = "4")]
    selected: Vec<String>,
    #[prost(string, tag = "5")]
    text: String,
}
#[derive(prost::Message)]
struct Choice {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    text: String,
}

fn append(transcript: &mut Transcript, mut message: Message) {
    message.turn_start = message.role == Role::Assistant
        && transcript
            .messages
            .last()
            .is_none_or(|m| m.role == Role::User);
    transcript.messages.push(Arc::new(message));
}

fn show_questions(
    transcript: &mut Transcript,
    id: String,
    args: &serde_json::Value,
    interaction: Option<Interaction>,
) {
    let questions: Vec<_> = args["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            Some(Question {
                title: q["question"].as_str()?.into(),
                options: q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect(),
            })
        })
        .collect();
    if !questions.is_empty() {
        let mut message = Message::new(
            Role::Assistant,
            questions
                .iter()
                .map(|q| q.title.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        message.body = Body::Questions {
            id: id.clone(),
            questions,
        };
        append(transcript, message);
    }
    let Some(answers) = interaction.and_then(|i| i.response).and_then(|r| r.answers) else {
        return;
    };
    let answers: Vec<_> = answers
        .items
        .into_iter()
        .enumerate()
        .filter_map(|(index, q)| {
            let mut values: Vec<_> = q
                .selected
                .iter()
                .filter_map(|key| {
                    q.options
                        .iter()
                        .find(|o| o.id == *key)
                        .map(|o| o.text.clone())
                })
                .collect();
            if !q.text.is_empty() {
                values.push(q.text);
            }
            (!values.is_empty()).then(|| Answer {
                to: Some((id.clone(), index)),
                question: q.title,
                answer: values.join("\n"),
            })
        })
        .collect();
    if !answers.is_empty() {
        let mut message = Message::new(
            Role::User,
            answers
                .iter()
                .map(|a| a.answer.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        message.body = Body::Answers(answers);
        append(transcript, message);
    }
}

fn show_tool(
    transcript: &mut Transcript,
    call: ToolCall,
    result: ToolStep,
    index: i64,
    completed: bool,
    failed: bool,
) {
    let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.args) else {
        return;
    };
    if completed || failed {
        transcript.inflight.finish(&call.id);
    }
    let command = match call.name.as_str() {
        "ask_question" => return show_questions(transcript, call.id, &args, result.interaction),
        "update_steps" => {
            if let Some(steps) = args["steps"].as_array() {
                let items = steps
                    .iter()
                    .take(plan::MAX_STEPS)
                    .filter_map(|step| {
                        let status = match step["status"].as_str() {
                            Some("done" | "completed") => plan::Status::Completed,
                            Some("in_progress") => plan::Status::InProgress,
                            _ => plan::Status::Pending,
                        };
                        plan::Step::new(step["title"].as_str()?, status)
                    })
                    .collect();
                transcript.plan.apply(plan::Update::Replace(items));
            }
            return;
        }
        "run_command" => args["CommandLine"].as_str().map(str::to_owned),
        _ => {
            let input = match call.name.as_str() {
                "read_file" => args["Path"].as_str(),
                "invoke_subagent" => args["Role"].as_str(),
                _ => args["toolSummary"].as_str(),
            };
            if !call.name.is_empty() && call.name.len() <= 256 {
                subagents::push(
                    &mut transcript.activity,
                    transcript.messages.len(),
                    activity::Step::Tool {
                        index,
                        name: call.name,
                        input: input.unwrap_or_default().chars().take(2048).collect(),
                        completed,
                        failed,
                    },
                );
            }
            return;
        }
    };
    if let Some(command) = command {
        let exit = result.tool.and_then(|t| t.output).and_then(|o| o.typed);
        let failed = failed
            || exit
                .filter(|t| t.type_url.ends_with("/exa.cortex.core.tools.RunCommand"))
                .and_then(|t| RunCommand::decode(t.value.as_slice()).ok())
                .is_some_and(|r| r.exit_code != 0);
        let description = args["toolSummary"]
            .as_str()
            .filter(|s| **s != command)
            .map(str::to_owned);
        subagents::push(
            &mut transcript.activity,
            transcript.messages.len(),
            activity::Step::Command(activity::Command {
                command,
                description,
                failed,
            }),
        );
    }
}

pub(super) fn read(path: &Path) -> Result<Transcript, String> {
    let db = open(path)?;
    // Early indexes may only have the message columns.
    let tools: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('steps') WHERE name='metadata')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let sql = if tools {
        "SELECT idx, step_type, step_format, CASE step_type WHEN 132 THEN metadata ELSE step_payload END, length(error_details)>0, status=3
         FROM steps WHERE step_type IN (14,15,132) ORDER BY idx"
    } else {
        "SELECT idx, step_type, step_format, step_payload, 0, 0 FROM steps WHERE step_type IN (14,15) ORDER BY idx"
    };
    let mut query = db.prepare(sql).map_err(|e| e.to_string())?;
    let mut results = db
        .prepare("SELECT step_payload FROM steps WHERE idx=?1 AND length(step_payload)<=?2")
        .map_err(|e| e.to_string())?;
    let mut rows = query.query([]).map_err(|e| e.to_string())?;
    let mut transcript = Transcript::default();
    let mut bytes = 0u64;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        if row.get::<_, i64>(2).map_err(|e| e.to_string())? != 0 {
            if row.get::<_, i64>(1).map_err(|e| e.to_string())? == 132 {
                continue;
            }
            return Err("Unsupported agy step format".into());
        }
        let field = row.get_ref(3).map_err(|e| e.to_string())?;
        let Ok(payload) = field.as_blob() else {
            continue;
        };
        bytes += payload.len() as u64;
        if bytes > super::MAX_TRANSCRIPT {
            return Err("agy history exceeds size limit".into());
        }
        if row.get::<_, i64>(1).map_err(|e| e.to_string())? == 132 {
            let Some(call) = Metadata::decode(payload).ok().and_then(|m| m.call) else {
                continue;
            };
            let idx: i64 = row.get(0).map_err(|e| e.to_string())?;
            let mut result = ToolStep::default();
            if matches!(call.name.as_str(), "ask_question" | "run_command") {
                let mut data = results
                    .query((idx, 256 * 1024))
                    .map_err(|e| e.to_string())?;
                if let Some(record) = data.next().map_err(|e| e.to_string())? {
                    let payload = record
                        .get_ref(0)
                        .map_err(|e| e.to_string())?
                        .as_blob()
                        .map_err(|e| e.to_string())?;
                    result = ToolStep::decode(payload).unwrap_or_default();
                }
            }
            show_tool(
                &mut transcript,
                call,
                result,
                idx,
                row.get::<_, bool>(5).map_err(|e| e.to_string())?,
                row.get::<_, Option<bool>>(4)
                    .map_err(|e| e.to_string())?
                    .unwrap_or(false),
            );
            continue;
        }
        let step = Step::decode(payload).map_err(|e| format!("Cannot decode agy step: {e}"))?;
        let (role, text) = if let Some(user) = step.user {
            transcript.inflight.clear();
            if !transcript.plan.steps.is_empty() {
                transcript.plan.prompted = true;
            }
            (Role::User, user.text)
        } else if let Some(reply) = step.assistant {
            transcript.inflight.clear();
            for call in reply.calls {
                let args =
                    serde_json::from_str::<serde_json::Value>(&call.args).unwrap_or_default();
                let doing = match (
                    call.name.as_str(),
                    args["CommandLine"].as_str(),
                    args["Path"].as_str(),
                ) {
                    ("run_command", Some(command), _) => activity::Doing::Running(command.into()),
                    ("read_file", _, Some(path)) => activity::Doing::Reading(path.into()),
                    ("invoke_subagent", _, _) => activity::Doing::LaunchingAgent,
                    _ => activity::Doing::Calling(call.name),
                };
                transcript.inflight.start(&call.id, doing);
            }
            (
                Role::Assistant,
                if reply.rendered.is_empty() {
                    reply.text
                } else {
                    reply.rendered
                },
            )
        } else {
            continue;
        };
        if !text.is_empty() {
            append(&mut transcript, Message::new(role, text));
        }
    }
    Ok(transcript)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_tool_steps_without_loading_file_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE steps(idx INTEGER PRIMARY KEY,step_type,step_format,metadata,step_payload,error_details,status DEFAULT 3)").unwrap();
        let insert = |name: &str, args: serde_json::Value, step: ToolStep| {
            let metadata = Metadata {
                call: Some(ToolCall {
                    id: "call".into(),
                    name: name.into(),
                    args: args.to_string(),
                }),
            };
            db.execute("INSERT INTO steps(step_type,step_format,metadata,step_payload) VALUES(132,0,?1,?2)", (metadata.encode_to_vec(), step.encode_to_vec())).unwrap();
        };
        insert(
            "run_command",
            serde_json::json!({"CommandLine":"exit 2"}),
            ToolStep {
                tool: Some(ToolResult {
                    output: Some(ToolOutput {
                        typed: Some(TypedResult {
                            type_url: "type.googleapis.com/exa.cortex.core.tools.RunCommand".into(),
                            value: RunCommand { exit_code: 2 }.encode_to_vec(),
                        }),
                    }),
                }),
                ..Default::default()
            },
        );
        insert(
            "read_file",
            serde_json::json!({"Path":"README.md"}),
            Default::default(),
        );
        insert(
            "ask_question",
            serde_json::json!({"questions":[{"question":"Color?", "options":["Blue"]},{"question":"Notes?"}]}),
            ToolStep {
                interaction: Some(Interaction {
                    response: Some(QuestionResponse {
                        answers: Some(Answers {
                            items: vec![
                                Answered {
                                    title: "Color?".into(),
                                    options: vec![Choice {
                                        id: "1".into(),
                                        text: "Blue".into(),
                                    }],
                                    selected: vec!["1".into()],
                                    ..Default::default()
                                },
                                Answered {
                                    title: "Notes?".into(),
                                    text: "Keep both".into(),
                                    ..Default::default()
                                },
                            ],
                        }),
                    }),
                }),
                ..Default::default()
            },
        );
        insert(
            "update_steps",
            serde_json::json!({"steps":[{"title":"Review","status":"in_progress"},{"title":"Build","status":"done"}]}),
            Default::default(),
        );
        let transcript = read(&path).unwrap();
        assert!(
            matches!(&transcript.activity[0].steps[..], [activity::Step::Command(cmd),activity::Step::Tool {name,input,..}] if cmd.failed && name=="read_file" && input=="README.md")
        );
        assert!(
            matches!(&transcript.messages[0].body, Body::Questions { questions,.. } if questions.len()==2)
        );
        assert!(
            matches!(&transcript.messages[1].body, Body::Answers(items) if items[0].answer=="Blue" && items[1].answer=="Keep both")
        );
        assert_eq!(transcript.plan.steps[0].status, plan::Status::InProgress);
        assert_eq!(transcript.plan.steps[1].status, plan::Status::Completed);
    }

    #[test]
    fn explicit_launch_mode_overrides_session_settings() {
        let json = r#"{"agentMode":"accept-edits"}"#;
        assert_eq!(
            launch_mode(["--mode=plan", "--settings", json], None).as_deref(),
            Some("plan")
        );
        assert_eq!(
            launch_mode(["--settings", json], None).as_deref(),
            Some("accept-edits")
        );
        assert_eq!(launch_mode(["--prompt", "--mode=plan"], None), None);
    }

    #[test]
    fn terminal_conversation_is_listed_and_read_in_step_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let id = "f5f5cd68-315a-4056-a1b8-8db6ea1a2670";
        let index = Connection::open(root.join(INDEX)).unwrap();
        index.execute_batch("CREATE TABLE conversation_summaries(conversation_id, title, preview, workspace_uris, last_modified_time, nesting_depth, step_count)").unwrap();
        index.execute("INSERT INTO conversation_summaries VALUES(?1, 'Terminal session', '', '[]', '2026-11-20 10:34:27+00:00', 0, 3)", [id]).unwrap();
        std::fs::create_dir(root.join("conversations")).unwrap();
        let db = Connection::open(root.join("conversations").join(format!("{id}.db"))).unwrap();
        db.execute_batch(
            "CREATE TABLE steps(idx INTEGER PRIMARY KEY, step_type, step_format, step_payload)",
        )
        .unwrap();
        // Encoded CLI envelopes include fields outside the supported text subset.
        db.execute_batch("INSERT INTO steps VALUES(2,15,0,x'080fa201054203796573'),(1,14,0,x'080e9a0105120361736b'),(0,99,0,x'')").unwrap();
        let host = root.join("host");
        let listing = list(&host, Some(root)).unwrap();
        assert_eq!(listing.warning, None);
        assert_eq!(listing.agy_modes[id], "auto (default)");
        std::fs::write(root.join("settings.json"), br#"{"agentMode":"auto"}"#).unwrap();
        assert_eq!(native_sessions(root).unwrap().2[id], "auto");
        let session = &listing.sessions[0];
        assert_eq!(session.id, id);
        assert_eq!(session.title, "Terminal session");
        let transcript = crate::agent_history::read(session.provider, session).unwrap();
        assert_eq!(transcript.messages.len(), 2);
        assert_eq!(transcript.messages[0].text, "ask");
        assert_eq!(transcript.messages[1].text, "yes");
        assert!(transcript.messages[1].turn_start);
        crate::agent_history::antigravity::save(&host, id, session, &transcript).unwrap();
        index
            .execute_batch(
                "ALTER TABLE conversation_summaries ADD COLUMN status TEXT;
            ALTER TABLE conversation_summaries ADD COLUMN killed INTEGER DEFAULT 0;
            UPDATE conversation_summaries SET step_count = 0, status = 'CASCADE_RUN_STATUS_RUNNING';",
            )
            .unwrap();
        let merged = list(&host, Some(root)).unwrap();
        assert!(merged.agy_running.unwrap().contains(id));
        index
            .execute_batch("UPDATE conversation_summaries SET killed = 1")
            .unwrap();
        assert!(
            list(&host, Some(root))
                .unwrap()
                .agy_running
                .unwrap()
                .is_empty()
        );
        index.execute_batch("ALTER TABLE conversation_summaries ADD COLUMN parent_conversation_id TEXT;
            ALTER TABLE conversation_summaries ADD COLUMN not_fully_idle INTEGER DEFAULT 0;
            UPDATE conversation_summaries SET status='CASCADE_RUN_STATUS_IDLE', killed=0;
            INSERT INTO conversation_summaries SELECT 'child', '', '', '[]', last_modified_time, 1, 2, 'CASCADE_RUN_STATUS_RUNNING', 0, conversation_id, 0 FROM conversation_summaries;").unwrap();
        assert!(native_sessions(root).unwrap().1.contains(id));
        index
            .execute_batch("UPDATE conversation_summaries SET killed=1 WHERE nesting_depth=1")
            .unwrap();
        assert!(native_sessions(root).unwrap().1.is_empty());
        index
            .execute_batch(
                "UPDATE conversation_summaries SET not_fully_idle=1 WHERE nesting_depth=0",
            )
            .unwrap();
        assert!(native_sessions(root).unwrap().1.contains(id));
        index
            .execute_batch(
                "ALTER TABLE conversation_summaries ADD COLUMN raw_summary BLOB;
            UPDATE conversation_summaries SET raw_summary=x'7a05b201020803';",
            )
            .unwrap();
        assert_eq!(native_sessions(root).unwrap().2[id], "plan");
        assert_eq!(merged.sessions.len(), 1);
        assert_eq!(
            merged.sessions[0].source,
            Some(crate::agent_history::SessionSource::Meerkat)
        );
    }
}
