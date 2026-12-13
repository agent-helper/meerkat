#![cfg(feature = "test-support")]
use claude_code_sdk::{CliOptions, ConfigScope, Limits, SdkError, command};
fn fixture_options() -> (tempfile::TempDir, CliOptions) {
    let dir = tempfile::Builder::new()
        .prefix("meerkat 中文 space ")
        .tempdir()
        .unwrap();
    let options = CliOptions {
        executable: env!("CARGO_BIN_EXE_fake-claude").into(),
        cwd: dir.path().into(),
        config_dir: Some(dir.path().into()),
        model: None,
        effort: None,
        resume: None,
        fork_session: false,
        resume_session_at: None,
        permission_mode: None,
        no_session_persistence: false,
        append_system_prompt: None,
        config_scope: ConfigScope::Isolated,
        env: Default::default(),
        limits: Limits::default(),
    };
    (dir, options)
}
#[test]
fn append_system_prompt_is_passed_as_one_argument() {
    let (_guard, mut o) = fixture_options();
    let note = "Line one.\nLine two with `git -C /a b`.";
    o.append_system_prompt = Some(note.into());
    let args = args_of(&command::build(&o).unwrap());
    assert!(
        args.windows(2)
            .any(|a| a == ["--append-system-prompt", note])
    );
    o.append_system_prompt = Some(String::new());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
    o.append_system_prompt = Some("--model".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
#[test]
fn prompt_is_not_a_shell_argument() {
    let (_guard, o) = fixture_options();
    let cmd = command::build(&o).unwrap();
    let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
    for pair in [
        ["--input-format", "stream-json"],
        ["--output-format", "stream-json"],
        ["--permission-prompt-tool", "stdio"],
        ["--permission-mode", "default"],
    ] {
        assert!(args.windows(2).any(|a| a == pair));
    }
    assert!(args.contains(&"--setting-sources="));
    assert!(args.contains(&"--strict-mcp-config"));
    assert!(!args.iter().any(|a| a.contains("dangerously")));
    assert_eq!(cmd.get_current_dir(), Some(o.cwd.as_path()));
    assert!(
        cmd.get_envs().any(|(k, v)| k == "CLAUDE_CONFIG_DIR"
            && v == o.config_dir.as_deref().map(|d| d.as_os_str()))
    );
}
#[test]
fn explicit_permission_mode_replaces_the_isolated_default() {
    let (_guard, mut o) = fixture_options();
    o.permission_mode = Some("plan".into());
    let args: Vec<_> = command::build(&o)
        .unwrap()
        .get_args()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert_eq!(args.iter().filter(|a| *a == "--permission-mode").count(), 1);
    assert!(args.windows(2).any(|a| a == ["--permission-mode", "plan"]));
    o.config_scope = ConfigScope::User;
    o.permission_mode = None;
    let cmd = command::build(&o).unwrap();
    assert!(!cmd.get_args().any(|a| a == "--permission-mode"));
    o.permission_mode = Some("--dangerously-skip-permissions".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
#[test]
fn effort_is_passed_and_checked_like_the_model() {
    let (_guard, mut o) = fixture_options();
    o.effort = Some("high".into());
    let args: Vec<_> = command::build(&o)
        .unwrap()
        .get_args()
        .map(|a| a.to_str().unwrap().to_owned())
        .collect();
    assert!(args.windows(2).any(|a| a == ["--effort", "high"]));
    o.effort = Some("--model".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
#[test]
fn no_session_persistence_is_passed_only_when_asked() {
    let (_guard, mut o) = fixture_options();
    let cmd = command::build(&o).unwrap();
    assert!(!cmd.get_args().any(|a| a == "--no-session-persistence"));
    o.no_session_persistence = true;
    let cmd = command::build(&o).unwrap();
    assert!(cmd.get_args().any(|a| a == "--no-session-persistence"));
}
#[test]
fn default_config_dir_is_left_to_the_cli() {
    let (_guard, mut o) = fixture_options();
    o.config_dir = None;
    let cmd = command::build(&o).unwrap();
    assert!(!cmd.get_envs().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"));
}
#[test]
fn rejects_injected_env_and_invalid_paths_limits() {
    let (_guard, mut o) = fixture_options();
    o.env.insert("CLAUDE_CONFIG_DIR".into(), "/private".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
    o.env.clear();
    o.executable = "relative".into();
    assert!(command::build(&o).is_err());
    o.executable = env!("CARGO_BIN_EXE_fake-claude").into();
    o.limits.queued_writes = 0;
    assert!(command::build(&o).is_err());
}

#[test]
fn resume_is_explicit_and_never_uses_recent_session() {
    let (_d, mut o) = fixture_options();
    let plain = command::build(&o).unwrap();
    assert!(
        !plain
            .get_args()
            .any(|a| a == "--resume" || a == "--continue")
    );
    o.resume = Some("known-session-id".into());
    let resumed = command::build(&o).unwrap();
    let args: Vec<_> = resumed.get_args().map(|a| a.to_str().unwrap()).collect();
    assert!(
        args.windows(2)
            .any(|a| a == ["--resume", "known-session-id"])
    );
    assert!(!args.contains(&"--continue"));
}

fn args_of(c: &std::process::Command) -> Vec<String> {
    c.get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}
#[test]
fn user_scope_loads_cli_configuration() {
    let (_guard, mut o) = fixture_options();
    o.config_scope = ConfigScope::User;
    let args = args_of(&command::build(&o).unwrap());
    assert!(
        !args
            .iter()
            .any(|a| a == "--setting-sources=" || a == "--strict-mcp-config")
    );
    assert!(
        !args
            .windows(2)
            .any(|a| a == ["--permission-mode", "default"])
    );
    assert!(
        args.windows(2)
            .any(|a| a == ["--permission-prompt-tool", "stdio"])
    );
}
#[test]
fn fork_session_requires_resume() {
    let (_guard, mut o) = fixture_options();
    o.fork_session = true;
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
    o.resume = Some("abc".into());
    let args = args_of(&command::build(&o).unwrap());
    assert!(
        args.windows(2).any(|a| a == ["--resume", "abc"])
            && args.contains(&"--fork-session".into())
    );
}
#[test]
fn resume_session_at_requires_resume() {
    let (_guard, mut o) = fixture_options();
    o.resume_session_at = Some("m-2".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
    o.resume = Some("abc".into());
    o.fork_session = true;
    let args = args_of(&command::build(&o).unwrap());
    assert!(args.windows(2).any(|a| a == ["--resume-session-at", "m-2"]));
    o.resume_session_at = Some("--model".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
#[test]
fn user_environment_passes_through_except_sdk_owned_keys() {
    let (_guard, mut o) = fixture_options();
    o.env.insert("HTTPS_PROXY".into(), "http://proxy".into());
    assert!(
        command::build(&o)
            .unwrap()
            .get_envs()
            .any(|(k, _)| k == "HTTPS_PROXY")
    );
    o.env.insert("CLAUDE_CODE_ENTRYPOINT".into(), "x".into());
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
#[test]
fn entrypoint_is_left_to_the_cli() {
    let (_guard, o) = fixture_options();
    assert!(
        !command::build(&o)
            .unwrap()
            .get_envs()
            .any(|(k, _)| k == "CLAUDE_CODE_ENTRYPOINT")
    );
}

#[cfg(windows)]
#[test]
fn windows_rejects_case_variants_of_reserved_environment_and_shell_shims() {
    let (_guard, mut o) = fixture_options();
    for key in [
        "claude_config_dir",
        "Claude_Code_Entrypoint",
        "claude_code_sdk_reads_session_state",
    ] {
        o.env.clear();
        o.env.insert(key.into(), "override".into());
        assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
    }
    o.env.clear();
    o.executable = o.cwd.join("claude.cmd");
    std::fs::write(&o.executable, "@echo do not execute").unwrap();
    assert!(matches!(command::build(&o), Err(SdkError::InvalidOptions)));
}
