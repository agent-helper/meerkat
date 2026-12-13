use claude_code_sdk::{CliOptions, Limits};
pub fn options(mode: &str) -> (tempfile::TempDir, CliOptions) {
    let dir = tempfile::Builder::new()
        .prefix("claude 中文 space ")
        .tempdir()
        .unwrap();
    let limits = Limits {
        close_grace: std::time::Duration::from_millis(100),
        init_timeout: std::time::Duration::from_secs(2),
        ..Limits::default()
    };
    let o = CliOptions {
        executable: env!("CARGO_BIN_EXE_fake-claude").into(),
        cwd: dir.path().into(),
        config_dir: Some(dir.path().into()),
        model: Some(mode.into()),
        effort: None,
        resume: None,
        fork_session: false,
        resume_session_at: None,
        permission_mode: None,
        no_session_persistence: false,
        append_system_prompt: None,
        config_scope: claude_code_sdk::ConfigScope::Isolated,
        env: Default::default(),
        limits,
    };
    (dir, o)
}
