use meerkat_host::workspace_git as workspace;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const NULL: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            &format!("core.hooksPath={NULL}"),
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NULL)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().into()
}
struct Repos {
    _tmp: tempfile::TempDir,
    source: PathBuf,
    target: PathBuf,
}
impl Repos {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source");
        let target = tmp.path().join("target");
        git(tmp.path(), &["init", "--initial-branch=main", "source"]);
        for name in ["tracked", "delete", "other"] {
            fs::write(source.join(name), format!("original {name}\n")).unwrap();
        }
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "initial"]);
        git(tmp.path(), &["clone", "--no-local", "source", "target"]);
        Self {
            _tmp: tmp,
            source,
            target,
        }
    }
}
#[test]
fn selected_binary_and_text_changes_transfer_without_disturbing_indexes() {
    let r = Repos::new();
    fs::write(r.source.join("tracked"), "staged\n").unwrap();
    git(&r.source, &["add", "tracked"]);
    fs::write(r.source.join("tracked"), "working\n").unwrap();
    fs::remove_file(r.source.join("delete")).unwrap();
    fs::write(r.source.join("new file"), [0, 1, 2, 255]).unwrap();
    fs::write(r.target.join("other"), "independent staged\n").unwrap();
    git(&r.target, &["add", "other"]);
    let before = git(&r.target, &["write-tree"]);
    let source_before = git(&r.source, &["write-tree"]);
    let (base, patch) = workspace::export(
        &r.source,
        &["tracked".into(), "delete".into(), "new file".into()],
    )
    .unwrap();
    workspace::apply(&r.target, &base, &patch).unwrap();
    assert_eq!(fs::read(r.target.join("new file")).unwrap(), [0, 1, 2, 255]);
    assert_eq!(
        fs::read_to_string(r.target.join("tracked")).unwrap(),
        "working\n"
    );
    assert!(!r.target.join("delete").exists());
    assert_eq!(before, git(&r.target, &["write-tree"]));
    assert_eq!(source_before, git(&r.source, &["write-tree"]));
    assert!(workspace::apply(&r.target, &base, &patch).is_err());
}
#[test]
fn refuses_dirty_targets_wrong_base_and_paths_outside_workspace() {
    let r = Repos::new();
    fs::write(r.source.join("tracked"), "updated\n").unwrap();
    fs::write(r.source.join("new"), "new\n").unwrap();
    let (base, patch) = workspace::export(&r.source, &["new".into(), "tracked".into()]).unwrap();
    assert!(workspace::apply(&r.target, "different commit", &patch).is_err());
    fs::write(r.target.join("tracked"), "local edit\n").unwrap();
    assert!(workspace::apply(&r.target, &base, &patch).is_err());
    assert!(!r.target.join("new").exists());
    for path in [
        "../escape",
        ".git/config",
        ":(glob)*",
        "tracked/../other",
        "/absolute",
    ] {
        assert!(workspace::export(&r.source, &[path.into()]).is_err());
    }
    let traversal=b"diff --git a/../escape b/../escape\nnew file mode 100644\n--- /dev/null\n+++ b/../escape\n@@ -0,0 +1 @@\n+outside\n";
    assert!(workspace::apply(&r.target, &base, traversal).is_err());
    assert!(!r.target.parent().unwrap().join("escape").exists());
}
#[test]
fn apply_protects_case_colliding_local_edits_on_ignorecase_targets() {
    let r = Repos::new();
    git(&r.target, &["config", "core.ignorecase", "true"]);
    fs::write(r.source.join("ReadMe"), "incoming").unwrap();
    fs::write(r.target.join("README"), "local").unwrap();
    let (base, patch) = workspace::export(&r.source, &["ReadMe".into()]).unwrap();
    let err = workspace::apply(&r.target, &base, &patch).unwrap_err();
    assert!(err.contains("already has changes"), "{err}");
    assert_eq!(fs::read(r.target.join("README")).unwrap(), b"local");
}

#[cfg(windows)]
#[test]
fn apply_refuses_directory_junction_ancestors() {
    let r = Repos::new();
    fs::create_dir(r.source.join("nested")).unwrap();
    fs::write(r.source.join("nested/file"), "incoming").unwrap();
    let (base, patch) = workspace::export(&r.source, &["nested/file".into()]).unwrap();
    let outside = r.target.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    // Fixed relative names in the isolated fixture avoid shell quoting of user paths.
    let result = Command::new("cmd.exe")
        .current_dir(&r.target)
        .args(["/d", "/c", "mklink", "/J", "nested", r"..\outside"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let err = workspace::apply(&r.target, &base, &patch).unwrap_err();
    assert!(err.contains("reparse point"), "{err}");
    assert!(!outside.join("file").exists());
}

#[test]
fn reports_tracking_worktrees_and_fixed_verify_checks_staged_and_unstaged() {
    let r = Repos::new();
    git(&r.target, &["worktree", "add", "-b", "side", "../side"]);
    let status = workspace::status(&r.target).unwrap();
    assert_eq!(status.branch, "main");
    assert_eq!(status.head, git(&r.target, &["rev-parse", "HEAD"]));
    assert_eq!(status.upstream, "origin/main");
    assert_eq!((status.ahead, status.behind), (0, 0));
    assert_eq!(status.worktrees.len(), 2);
    workspace::verify(&r.target).unwrap();
    fs::write(r.target.join("other"), "bad whitespace  \n").unwrap();
    assert!(workspace::verify(&r.target).is_err());
    git(&r.target, &["add", "other"]);
    assert!(workspace::verify(&r.target).is_err());
    git(&r.target, &["commit", "-m", "change"]);
    assert_eq!(workspace::status(&r.target).unwrap().ahead, 1);
}
#[test]
fn clone_refuses_filesystem_transports_and_existing_destinations() {
    let r = Repos::new();
    let root = r.target.parent().unwrap();
    for invalid in [
        "file:///tmp/repo",
        "ext::example",
        "https://secret@example.invalid/r",
        "/tmp/repo",
    ] {
        assert!(workspace::clone_into(root, invalid, "new", "").is_err());
        assert!(!root.join("new").exists());
    }
    assert!(workspace::clone_into(root, "https://example.invalid/r", "../escape", "").is_err());
    assert!(workspace::clone_into(root, "https://example.invalid/r", "target", "").is_err());
    assert!(workspace::fetch(&r.target).is_err());
    assert!(workspace::push(&r.target).is_err());
    assert!(workspace::pull(&r.target).is_err());
}

// Exercise the actual Git smart protocol without credentials, sockets or a remote service.
// Only the subprocess's SSH executable maps the two Git server commands to our bare repository.
#[cfg(unix)]
#[test]
fn ssh_clone_fetch_fast_forward_pull_and_push() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(bare) = std::env::var_os("MEERKAT_WORKSPACE_TEST_REMOTE") {
        ssh_fixture_worker(&PathBuf::from(bare));
        return;
    }
    let repos = Repos::new();
    let root = repos.target.parent().unwrap();
    git(root, &["clone", "--bare", "source", "remote.git"]);
    let stub = root.join("ssh-bin");
    fs::create_dir(&stub).unwrap();
    let ssh = stub.join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
for argument do last=$argument; done
case "$last" in
 "git-upload-pack '/remote.git'") exec git-upload-pack "$MEERKAT_WORKSPACE_TEST_REMOTE" ;;
 "git-receive-pack '/remote.git'") exec git-receive-pack "$MEERKAT_WORKSPACE_TEST_REMOTE" ;;
 *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let original = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(stub).chain(std::env::split_paths(&original));
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ssh_clone_fetch_fast_forward_pull_and_push",
            "--nocapture",
        ])
        .env("MEERKAT_WORKSPACE_TEST_REMOTE", root.join("remote.git"))
        .env("HOME", root)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
#[cfg(unix)]
fn ssh_fixture_worker(bare: &Path) {
    let root = bare.parent().unwrap();
    let replica = workspace::clone_into(
        root,
        "ssh://git@fixture.invalid/remote.git",
        "replica",
        "main",
    )
    .unwrap();
    assert!(replica.join("tracked").is_file());
    let source = root.join("source");
    fs::write(source.join("tracked"), "upstream\n").unwrap();
    git(&source, &["commit", "-am", "upstream"]);
    git(
        &source,
        &["push", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
    );
    workspace::fetch(&replica).unwrap();
    assert_eq!(workspace::status(&replica).unwrap().behind, 1);
    fs::write(replica.join("untracked"), "pending").unwrap();
    assert!(workspace::pull(&replica).is_err());
    fs::remove_file(replica.join("untracked")).unwrap();
    workspace::pull(&replica).unwrap();
    assert_eq!(
        fs::read_to_string(replica.join("tracked")).unwrap(),
        "upstream\n"
    );
    fs::write(replica.join("other"), "from replica\n").unwrap();
    git(&replica, &["commit", "-am", "replica"]);
    workspace::push(&replica).unwrap();
    assert_eq!(
        git(bare, &["rev-parse", "main"]),
        git(&replica, &["rev-parse", "HEAD"])
    );
    git(
        &source,
        &["pull", "--ff-only", bare.to_str().unwrap(), "main"],
    );
    fs::write(source.join("other"), "new upstream\n").unwrap();
    git(&source, &["commit", "-am", "upstream diverges"]);
    git(&source, &["push", bare.to_str().unwrap(), "main"]);
    fs::write(replica.join("tracked"), "local commit\n").unwrap();
    git(&replica, &["commit", "-am", "local diverges"]);
    let head = git(&replica, &["rev-parse", "HEAD"]);
    assert!(workspace::pull(&replica).is_err());
    assert_eq!(git(&replica, &["rev-parse", "HEAD"]), head);
}
