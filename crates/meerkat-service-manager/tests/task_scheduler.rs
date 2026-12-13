//! The Windows Task Scheduler backend through an injected `schtasks` runner and stop request:
//! task XML, argument arrays, status parsing and the stop order. Platform-independent, like
//! the LaunchAgent tests; the real `schtasks.exe` and stop event are not exercised here.

use meerkat_service_manager::{
    CommandOutput, CommandRunner, ProcessState, ServiceBackend, ServiceDefinition, ServiceError,
    ServiceId, StopRequest, TaskSchedulerBackend, TaskSchedulerLayout, stop_event_name,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SID: &str = "S-1-5-21-1004336348-1177238915-682003330-1001";
const NAME: &str = r"\Meerkat Host 0123456789abcdef";
const SCHTASKS: &str = r"C:\Windows\System32\schtasks.exe";

#[derive(Clone, Default)]
struct ScriptedRunner {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    replies: Arc<Mutex<Vec<CommandOutput>>>,
}

impl ScriptedRunner {
    fn reply(&self, status: i32, stdout: &str) {
        self.replies.lock().unwrap().push(CommandOutput {
            status: Some(status),
            stdout: stdout.into(),
            stderr: String::new(),
        });
    }

    fn argv(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl CommandRunner for ScriptedRunner {
    fn run(&self, program: &Path, args: &[OsString]) -> std::io::Result<CommandOutput> {
        let mut argv = vec![program.to_string_lossy().into_owned()];
        argv.extend(args.iter().map(|arg| arg.to_string_lossy().into_owned()));
        self.calls.lock().unwrap().push(argv);
        let mut replies = self.replies.lock().unwrap();
        Ok(if replies.is_empty() {
            CommandOutput {
                status: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }
        } else {
            replies.remove(0)
        })
    }
}

/// Stands in for the instance's stop event: records each request and answers whether a
/// Host listened.
#[derive(Clone, Default)]
struct FakeStop {
    asked: Arc<Mutex<Vec<String>>>,
    listening: Arc<Mutex<bool>>,
}

impl StopRequest for FakeStop {
    fn request(&self, id: &ServiceId) -> Result<bool, ServiceError> {
        self.asked.lock().unwrap().push(id.key.clone());
        Ok(*self.listening.lock().unwrap())
    }
}

fn scheduler(
    temp: &Path,
) -> (
    TaskSchedulerBackend,
    ScriptedRunner,
    FakeStop,
    TaskSchedulerLayout,
) {
    let runner = ScriptedRunner::default();
    let stop = FakeStop::default();
    let layout = TaskSchedulerLayout {
        user_sid: SID.into(),
        definitions_dir: temp.join("services"),
        schtasks: PathBuf::from(SCHTASKS),
        stop_timeout: Duration::from_millis(200),
        poll_interval: Duration::from_millis(1),
    };
    (
        TaskSchedulerBackend::new(
            layout.clone(),
            Box::new(runner.clone()),
            Box::new(stop.clone()),
        ),
        runner,
        stop,
        layout,
    )
}

fn definition(is_default: bool, auto_start: bool) -> ServiceDefinition {
    ServiceDefinition {
        id: ServiceId {
            key: "0123456789abcdef".into(),
            is_default,
        },
        executable: r"C:\Users\Lee Ann\AppData\Local\Meerkat\host\bin\meerkat-host.exe".into(),
        config_dir: r"C:\Users\Lee Ann\AppData\Roaming\Meerkat & <Co>".into(),
        auto_start,
    }
}

/// One `schtasks /Query /V /FO CSV /NH` row as English Windows prints it.
fn row(status: &str, last_result: &str) -> String {
    format!(
        "\r\n\"DESKTOP-1\",\"{NAME}\",\"N/A\",\"{status}\",\"Interactive only\",\"11/1/2026 9:00:00 AM\",\"{last_result}\",\"Meerkat\",\"C:\\x\\meerkat-host.exe serve --config-dir \"\"C:\\a b\"\"\",\"N/A\",\"Meerkat Host\",\"Enabled\",\"Disabled\",\"Stop On Battery Mode, No Start On Batteries\",\"{SID}\",\"Disabled\",\"Disabled\",\"Scheduling data is not available in this format.\",\"On demand only\",\"N/A\",\"N/A\",\"N/A\",\"N/A\",\"N/A\",\"N/A\",\"N/A\",\"N/A\",\"N/A\"\r\n"
    )
}

const RUNNING: &str = "267009";
const NEVER_RAN: &str = "267011";

fn utf16(bytes: &[u8]) -> String {
    assert_eq!(&bytes[..2], [0xff, 0xfe], "UTF-16LE with a byte order mark");
    let (pairs, odd) = bytes[2..].as_chunks::<2>();
    assert!(odd.is_empty());
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    String::from_utf16(&units).unwrap()
}

#[test]
fn task_names_carry_the_instance_key_because_the_root_folder_is_shared() {
    assert_eq!(
        TaskSchedulerBackend::task_name(&definition(true, false).id),
        NAME
    );
    let other = ServiceId {
        key: "fedcba9876543210".into(),
        is_default: false,
    };
    assert_eq!(
        TaskSchedulerBackend::task_name(&other),
        r"\Meerkat Host fedcba9876543210"
    );
}

#[test]
fn task_xml_runs_serve_in_the_users_session_at_least_privilege() {
    let xml = TaskSchedulerBackend::task_xml(&definition(true, false), SID).unwrap();
    let expected = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>Meerkat</Author>
    <Description>Meerkat Host (default instance) for C:\Users\Lee Ann\AppData\Roaming\Meerkat &amp; &lt;Co&gt;</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-21-1004336348-1177238915-682003330-1001</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>C:\Users\Lee Ann\AppData\Local\Meerkat\host\bin\meerkat-host.exe</Command>
      <Arguments>serve --config-dir "C:\Users\Lee Ann\AppData\Roaming\Meerkat &amp; &lt;Co&gt;" --supervised</Arguments>
    </Exec>
  </Actions>
</Task>
"#;
    assert_eq!(xml, expected);
}

#[test]
fn auto_start_is_a_logon_trigger_for_this_user_alone() {
    let off = TaskSchedulerBackend::task_xml(&definition(false, false), SID).unwrap();
    let on = TaskSchedulerBackend::task_xml(&definition(false, true), SID).unwrap();
    let trigger = format!(
        "  <Triggers>\n    <LogonTrigger>\n      <Enabled>true</Enabled>\n      <UserId>{SID}</UserId>\n    </LogonTrigger>\n  </Triggers>\n"
    );
    assert_eq!(on, off.replace("  <Triggers />\n", &trigger));
    assert!(off.contains("Meerkat Host (isolated instance) for"));
}

#[test]
fn arguments_follow_the_windows_command_line_rules() {
    let mut def = definition(false, false);
    def.config_dir = r"C:\Meerkat\config".into();
    let xml = TaskSchedulerBackend::task_xml(&def, SID).unwrap();
    assert!(
        xml.contains(r"<Arguments>serve --config-dir C:\Meerkat\config --supervised</Arguments>"),
        "no quotes without a space: {xml}"
    );
    // A trailing backslash inside quotes is doubled, or it would escape the closing quote.
    def.config_dir = r"C:\Lee Ann\".into();
    let xml = TaskSchedulerBackend::task_xml(&def, SID).unwrap();
    assert!(
        xml.contains(r#"<Arguments>serve --config-dir "C:\Lee Ann\\" --supervised</Arguments>"#),
        "{xml}"
    );
    def.config_dir = r"\\?\C:\Users\Lee\AppData\Roaming\Meerkat".into();
    let xml = TaskSchedulerBackend::task_xml(&def, SID).unwrap();
    assert!(
        xml.contains(
            r"<Arguments>serve --config-dir \\?\C:\Users\Lee\AppData\Roaming\Meerkat --supervised</Arguments>"
        ),
        "{xml}"
    );
}

#[test]
fn task_xml_refuses_what_xml_or_a_command_line_cannot_carry() {
    for config_dir in ["C:\\a\u{1}b", "C:\\a\0b", "C:\\a\"b"] {
        let mut def = definition(true, false);
        def.config_dir = config_dir.into();
        assert!(
            matches!(
                TaskSchedulerBackend::task_xml(&def, SID),
                Err(ServiceError::InvalidDefinition(_))
            ),
            "{config_dir:?}"
        );
    }
}

#[test]
fn register_writes_the_definition_as_utf16_and_creates_the_task() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, layout) = scheduler(temp.path());
    let def = definition(true, false);
    backend.register(&def).unwrap();
    let path = layout
        .definitions_dir
        .join("Meerkat Host 0123456789abcdef.xml");
    assert_eq!(
        utf16(&std::fs::read(&path).unwrap()),
        TaskSchedulerBackend::task_xml(&def, SID).unwrap()
    );
    assert_eq!(
        runner.argv(),
        [vec![
            SCHTASKS.to_owned(),
            "/Create".into(),
            "/TN".into(),
            NAME.into(),
            "/XML".into(),
            path.to_string_lossy().into_owned(),
            "/F".into(),
        ]]
    );
    let leftovers: Vec<_> = std::fs::read_dir(&layout.definitions_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(leftovers, ["Meerkat Host 0123456789abcdef.xml"]);
}

#[test]
fn a_failed_create_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, _) = scheduler(temp.path());
    runner.reply(1, "ERROR: Access is denied.");
    assert!(matches!(
        backend.register(&definition(true, true)),
        Err(ServiceError::Backend {
            operation: "create",
            ..
        })
    ));
}

#[test]
fn status_reads_the_last_result_not_the_localized_status() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, _) = scheduler(temp.path());
    let id = definition(true, false).id;
    let query = || {
        vec![
            SCHTASKS.to_owned(),
            "/Query".into(),
            "/TN".into(),
            NAME.into(),
            "/FO".into(),
            "CSV".into(),
            "/NH".into(),
            "/V".into(),
        ]
    };

    // Missing task: not registered, nothing loaded.
    runner.reply(1, "ERROR: The system cannot find the file specified.");
    let status = backend.status(&id).unwrap();
    assert_eq!(status.process, ProcessState::NotLoaded);
    assert!(!status.registered && !status.auto_start);
    assert_eq!(runner.argv(), [query()]);

    // German Windows: "Wird ausgeführt" is running; the numeric result says so everywhere.
    runner.reply(0, &row("Wird ausgeführt", RUNNING));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Running { pid: None }
    );
    runner.reply(0, &row("Ready", "0"));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped { last_exit: Some(0) }
    );
    runner.reply(0, &row("Ready", "3"));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped { last_exit: Some(3) }
    );
    runner.reply(0, &row("Ready", NEVER_RAN));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped { last_exit: None }
    );
    // An HRESULT the scheduler reports as a negative number stays that code.
    runner.reply(0, &row("Ready", "-2147024894"));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Stopped {
            last_exit: Some(-2147024894)
        }
    );
}

#[test]
fn status_survives_utf16_output_and_rejects_another_task() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, _) = scheduler(temp.path());
    let id = definition(true, false).id;
    // UTF-16 read as UTF-8: every ASCII character followed by a NUL.
    let wide: String = row("Running", RUNNING)
        .chars()
        .flat_map(|c| [c, '\0'])
        .collect();
    runner.reply(0, &format!("\u{fffd}\u{fffd}{wide}"));
    assert_eq!(
        backend.status(&id).unwrap().process,
        ProcessState::Running { pid: None }
    );
    runner.reply(0, &row("Ready", "0").replace(NAME, r"\Something Else"));
    assert!(matches!(
        backend.status(&id),
        Err(ServiceError::Backend {
            operation: "query",
            ..
        })
    ));
    runner.reply(0, "\"only\",\"three\",\"fields\"\r\n");
    assert!(backend.status(&id).is_err());
}

#[test]
fn registered_and_auto_start_need_both_the_task_and_its_definition() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, layout) = scheduler(temp.path());
    let def = definition(true, true);
    runner.reply(0, &row("Ready", NEVER_RAN));
    let status = backend.status(&def.id).unwrap();
    assert!(
        !status.registered,
        "a task without its definition is re-registered"
    );

    backend.register(&def).unwrap();
    runner.reply(0, &row("Ready", NEVER_RAN));
    let status = backend.status(&def.id).unwrap();
    assert!(status.registered && status.auto_start);

    // Deleted in the Task Scheduler UI: the definition alone is not a registration.
    runner.reply(1, "ERROR: The system cannot find the file specified.");
    let status = backend.status(&def.id).unwrap();
    assert!(!status.registered && !status.auto_start);
    assert!(
        layout
            .definitions_dir
            .join("Meerkat Host 0123456789abcdef.xml")
            .exists()
    );
}

#[test]
fn start_runs_a_registered_task_that_is_not_running() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, _) = scheduler(temp.path());
    let id = definition(false, false).id;
    runner.reply(1, "ERROR: The system cannot find the file specified.");
    assert!(matches!(
        backend.start(&id),
        Err(ServiceError::NotRegistered(name)) if name == NAME
    ));

    runner.reply(0, &row("Running", RUNNING));
    backend.start(&id).unwrap();
    assert_eq!(runner.argv().len(), 2, "a running task is left alone");

    runner.reply(0, &row("Ready", "0"));
    backend.start(&id).unwrap();
    assert_eq!(
        runner.argv().last().unwrap(),
        &[SCHTASKS, "/Run", "/TN", NAME]
    );
}

#[test]
fn stop_asks_the_host_first_and_leaves_it_to_exit() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, stop, _) = scheduler(temp.path());
    *stop.listening.lock().unwrap() = true;
    let id = definition(true, false).id;
    runner.reply(0, &row("Running", RUNNING));
    runner.reply(0, &row("Running", RUNNING));
    runner.reply(0, &row("Ready", "0"));
    backend.stop(&id).unwrap();
    assert_eq!(*stop.asked.lock().unwrap(), ["0123456789abcdef"]);
    assert!(
        runner.argv().iter().all(|argv| argv[1] == "/Query"),
        "no /End for a Host that exits: {:?}",
        runner.argv()
    );
}

#[test]
fn stop_ends_the_task_when_the_host_does_not_listen_or_stay_running() {
    let temp = tempfile::tempdir().unwrap();
    let id = definition(true, false).id;

    // Nothing listens for the request (another session, or a Host still starting).
    let (backend, runner, stop, _) = scheduler(temp.path());
    runner.reply(0, &row("Running", RUNNING));
    backend.stop(&id).unwrap();
    assert_eq!(stop.asked.lock().unwrap().len(), 1);
    assert_eq!(
        runner.argv().last().unwrap(),
        &[SCHTASKS, "/End", "/TN", NAME]
    );

    // Asked, but still running after the timeout: ended, not waited on forever.
    let (backend, runner, stop, _) = scheduler(temp.path());
    *stop.listening.lock().unwrap() = true;
    for _ in 0..1000 {
        runner.reply(0, &row("Running", RUNNING));
    }
    backend.stop(&id).unwrap();
    assert_eq!(
        runner.argv().last().unwrap(),
        &[SCHTASKS, "/End", "/TN", NAME]
    );
}

#[test]
fn stop_leaves_a_task_that_is_not_running_alone() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, stop, _) = scheduler(temp.path());
    let id = definition(true, false).id;
    runner.reply(0, &row("Ready", "0"));
    backend.stop(&id).unwrap();
    runner.reply(1, "ERROR: The system cannot find the file specified.");
    backend.stop(&id).unwrap();
    assert!(stop.asked.lock().unwrap().is_empty());
    assert_eq!(runner.argv().len(), 2, "two queries, nothing else");
}

#[test]
fn auto_start_rewrites_the_trigger_and_registers_again() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, layout) = scheduler(temp.path());
    let def = definition(true, false);
    backend.register(&def).unwrap();
    let path = layout
        .definitions_dir
        .join("Meerkat Host 0123456789abcdef.xml");

    backend.set_auto_start(&def.id, true).unwrap();
    let on = ServiceDefinition {
        auto_start: true,
        ..def.clone()
    };
    assert_eq!(
        utf16(&std::fs::read(&path).unwrap()),
        TaskSchedulerBackend::task_xml(&on, SID).unwrap()
    );
    runner.reply(0, &row("Running", RUNNING));
    let status = backend.status(&def.id).unwrap();
    assert!(status.auto_start);
    assert_eq!(
        status.process,
        ProcessState::Running { pid: None },
        "the running Host is not touched"
    );

    backend.set_auto_start(&def.id, false).unwrap();
    assert_eq!(
        utf16(&std::fs::read(&path).unwrap()),
        TaskSchedulerBackend::task_xml(&def, SID).unwrap()
    );
    let creates = runner
        .argv()
        .iter()
        .filter(|argv| argv[1] == "/Create")
        .count();
    assert_eq!(creates, 3);
    assert!(
        !runner
            .argv()
            .iter()
            .any(|argv| argv[1] == "/Run" || argv[1] == "/End"),
        "auto start never starts or stops: {:?}",
        runner.argv()
    );
}

#[test]
fn set_auto_start_needs_a_definition() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, _, _) = scheduler(temp.path());
    assert!(matches!(
        backend.set_auto_start(&definition(true, false).id, true),
        Err(ServiceError::NotRegistered(_))
    ));
    assert!(runner.argv().is_empty());
}

#[test]
fn unregister_stops_deletes_the_task_and_forgets_its_definition() {
    let temp = tempfile::tempdir().unwrap();
    let (backend, runner, stop, layout) = scheduler(temp.path());
    *stop.listening.lock().unwrap() = true;
    let def = definition(true, true);
    backend.register(&def).unwrap();
    runner.reply(0, &row("Running", RUNNING));
    runner.reply(0, &row("Running", RUNNING));
    runner.reply(0, &row("Ready", "0"));
    backend.unregister(&def.id).unwrap();
    assert_eq!(stop.asked.lock().unwrap().len(), 1);
    assert_eq!(
        runner.argv().last().unwrap(),
        &[SCHTASKS, "/Delete", "/TN", NAME, "/F"]
    );
    assert!(
        !layout
            .definitions_dir
            .join("Meerkat Host 0123456789abcdef.xml")
            .exists()
    );

    // Nothing registered: only the definition, if any, goes.
    runner.reply(1, "ERROR: The system cannot find the file specified.");
    let before = runner.argv().len();
    backend.unregister(&def.id).unwrap();
    assert_eq!(runner.argv().len(), before + 1, "just the query");
}

#[test]
fn stop_events_are_per_instance_in_the_session_namespace() {
    assert_eq!(
        stop_event_name("0123456789abcdef"),
        r"Local\meerkat-host-0123456789abcdef-stop"
    );
}
