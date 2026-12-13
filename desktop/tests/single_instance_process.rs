//! Spawns a child process, so it lives in its own test binary: the child briefly
//! shares any descriptor open in a parallel test thread, holding its lock past `drop`.
use meerkat::instance::SingleInstance;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

// Runs in a separate test process so the parent can verify process lifetime.
#[test]
fn instance_holder() {
    let Some(directory) = std::env::var_os("MEERKAT_TEST_INSTANCE_DIR") else {
        return;
    };
    let _instance = SingleInstance::acquire(std::path::Path::new(&directory))
        .unwrap()
        .expect("child must acquire the lock");
    println!("INSTANCE_READY");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
}

#[test]
fn excludes_other_processes_and_recovers_after_process_is_killed() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "instance_holder", "--nocapture"])
        .env("MEERKAT_TEST_INSTANCE_DIR", directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        assert_ne!(
            output.read_line(&mut line).unwrap(),
            0,
            "child exited early"
        );
        if line.contains("INSTANCE_READY") {
            break;
        }
        line.clear();
    }
    let duplicate = SingleInstance::acquire(directory.path()).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(duplicate.is_none());
    assert!(SingleInstance::acquire(directory.path()).unwrap().is_some());
}
