use crate::{CliOptions, SdkError};
use std::process::{Command, Stdio};

pub fn build(o: &CliOptions) -> Result<Command, SdkError> {
    if !o.executable.is_absolute()
        || !o.executable.is_file()
        || !o.config_dir.is_absolute()
        || !o.config_dir.is_dir()
        || !o.valid()
    {
        return Err(SdkError::InvalidOptions);
    }
    #[cfg(windows)]
    if !o
        .executable
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err(SdkError::InvalidOptions);
    }
    for k in o.env.keys() {
        let Some(k) = k.to_str() else {
            return Err(SdkError::InvalidOptions);
        };
        if k == "CODEX_HOME" || (cfg!(windows) && k.eq_ignore_ascii_case("CODEX_HOME")) {
            return Err(SdkError::InvalidOptions);
        }
    }
    let mut c = Command::new(&o.executable);
    c.args(["app-server", "--listen", "stdio://"]);
    c.current_dir(&o.cwd)
        .env_clear()
        .envs(&o.env)
        .env("CODEX_HOME", &o.config_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    Ok(c)
}
