//! Local trust management works with the Host stopped, scoped to the selected instance.
#![cfg(unix)]
mod support;

#[test]
fn trust_cli_uses_the_selected_instance_for_every_command() {
    let sandbox = support::Sandbox::new();
    let config = sandbox.config.to_str().unwrap();
    let root = sandbox.root.join("project");
    std::fs::create_dir(&root).unwrap();
    let path = root.to_str().unwrap();
    let run = |args: &[&str]| {
        let output = sandbox.command(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(run(&["trust", "list", "--config-dir", config]).is_empty());
    assert_eq!(
        run(&["trust", "--config-dir", config, "add", path]).trim(),
        path
    );
    assert_eq!(run(&["trust", "list", "--config-dir", config]).trim(), path);
    let other = sandbox.root.join("other");
    assert!(run(&["trust", "list", "--config-dir", other.to_str().unwrap()]).is_empty());
    std::fs::remove_dir(&root).unwrap();
    run(&["trust", "remove", path, "--config-dir", config]);
    assert!(run(&["trust", "list", "--config-dir", config]).is_empty());
}
