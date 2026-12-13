use meerkat_host::attention::Location;
use meerkat_host::link::LinkRequest;
use meerkat_host::locate::{CodexParent, System, codex_parent, hook_location};
use meerkat_host::runtime::Provider;
use serde_json::json;
use std::collections::HashMap;

const DAEMON: &str = "/Users/sam/.codex/packages/app-server-daemon/releases/local-3f9a1c/codex app-server --listen unix://";
const APP: &str =
    "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex app-server --listen stdio://";
const EXEC: &str = "/opt/homebrew/bin/codex exec --skip-git-repo-check say hi";
const TUI: &str = "/opt/homebrew/bin/codex";

#[test]
fn codex_parent_classifies_daemon_app_exec_and_tui() {
    assert_eq!(codex_parent(DAEMON), CodexParent::Daemon);
    assert_eq!(codex_parent(APP), CodexParent::DesktopApp);
    assert_eq!(codex_parent(EXEC), CodexParent::Exec);
    assert_eq!(codex_parent(TUI), CodexParent::Tui);
    assert_eq!(codex_parent("codex resume abc"), CodexParent::Tui);
    assert_eq!(codex_parent("codex --full-auto exec hi"), CodexParent::Exec);
    // A global option may take a value before the subcommand; `e` is `exec`'s alias.
    assert_eq!(codex_parent("codex -m gpt-5 exec hi"), CodexParent::Exec);
    assert_eq!(codex_parent("codex -c model=o3 e hi"), CodexParent::Exec);
    assert_eq!(
        codex_parent("/opt/homebrew/bin/codex e hi"),
        CodexParent::Exec
    );
    assert_eq!(codex_parent("codex -m gpt-5"), CodexParent::Tui);
    assert_eq!(codex_parent("/usr/bin/vim"), CodexParent::Unknown);
    assert_eq!(codex_parent(""), CodexParent::Unknown);
}

#[test]
fn codex_parent_reads_the_subcommand_not_words_of_a_prompt() {
    // `ps` joins argv with spaces: an inline prompt's words are arguments too.
    for tui in [
        "codex fix the exec path",
        "codex why does e fail",
        "codex -m gpt-5 explain exec",
        "codex --search look up e notation",
        "codex resume abc exec",
        "codex -- exec",
    ] {
        assert_eq!(codex_parent(tui), CodexParent::Tui, "{tui}");
    }
    // Values of the global options are skipped, in both spellings.
    for exec in [
        "codex -c model=o3 exec hi",
        "codex --config model=o3 e hi",
        "codex -m gpt-5 -p fast -s read-only -a never exec hi",
        "codex --model gpt-5 --profile fast --sandbox read-only --ask-for-approval never e hi",
        "codex -C /work --cd /work --add-dir /tmp -i a.png --image b.png exec hi",
        "codex --enable x --disable y --remote unix:// --remote-auth-token-env T exec hi",
        "codex --local-provider ollama --oss exec hi",
        "codex --model=gpt-5 --config=model=o3 -mgpt-5 exec hi",
        "codex --search --no-alt-screen --strict-config exec hi",
    ] {
        assert_eq!(codex_parent(exec), CodexParent::Exec, "{exec}");
    }
    // A value that reads like a subcommand is still the option's.
    assert_eq!(codex_parent("codex -m exec"), CodexParent::Tui);
    assert_eq!(codex_parent("codex --profile e say hi"), CodexParent::Tui);
}

#[derive(Default)]
struct Fake {
    commands: HashMap<u32, String>,
    parents: HashMap<u32, u32>,
}
impl System for Fake {
    fn command_of(&self, pid: u32) -> Option<String> {
        self.commands.get(&pid).cloned()
    }
    fn parent_of(&self, pid: u32) -> Option<u32> {
        self.parents.get(&pid).copied()
    }
}
#[test]
fn codex_parent_reads_windows_command_lines() {
    let installed = r#""C:\Users\Lee Ann\AppData\Local\Programs\Codex\codex.exe""#;
    assert_eq!(codex_parent(installed), CodexParent::Tui);
    assert_eq!(
        codex_parent(&format!("{installed} exec --json hi")),
        CodexParent::Exec
    );
    assert_eq!(
        codex_parent(r"C:\tools\CODEX.EXE resume abc"),
        CodexParent::Tui
    );
    assert_eq!(
        codex_parent(r"C:\tools\codex-old.exe"),
        CodexParent::Unknown
    );
    let daemon = r"C:\Users\Lee\.codex\packages\app-server-daemon\current\bin\codex.exe app-server";
    assert_eq!(codex_parent(daemon), CodexParent::Daemon);
}

#[test]
fn reports_keep_source_filters_and_skip_non_interactive_runs() {
    let mut sys = Fake::default();
    sys.commands.insert(1, "cmd.exe /C hook".into());
    sys.parents.insert(1, 2);
    let mut req = LinkRequest {
        provider: Provider::Codex,
        hook: json!({"hook_event_name":"Stop"}),
        parent_pid: Some(1),
        interactive: None,
    };
    for (command, expected) in [
        (DAEMON, Some(Location::Terminal)),
        (TUI, Some(Location::Terminal)),
        (APP, Some(Location::CodexApp)),
        (EXEC, None),
    ] {
        sys.commands.insert(2, command.into());
        assert_eq!(hook_location(&req, &sys), expected);
    }
    req.provider = Provider::Claude;
    assert_eq!(hook_location(&req, &sys), Some(Location::Terminal));
    req.interactive = Some(false);
    assert_eq!(hook_location(&req, &sys), None);
}
