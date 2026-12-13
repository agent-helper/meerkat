#![cfg(windows)]
use process_guard::Job;
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::process::Command;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
};

#[test]
#[allow(clippy::zombie_processes)] // The exit mode deliberately leaves a descendant for the Job.
fn helper() {
    let Some(mode) = std::env::var_os("MEERKAT_JOB_HELPER") else {
        return;
    };
    if mode == "leaf" {
        loop {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let file = std::env::var_os("MEERKAT_JOB_PID_FILE").unwrap();
    if mode == "host" {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mut child, _job) = Job::spawn(&mut command(Path::new(&file), "wait")).unwrap();
            let _ = child.wait().await;
        });
        return;
    }
    let mut leaf = std::process::Command::new(std::env::current_exe().unwrap());
    leaf.args(["--exact", "helper", "--nocapture"])
        .env("MEERKAT_JOB_HELPER", "leaf")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = leaf.spawn().unwrap();
    std::fs::write(file, child.id().to_string()).unwrap();
    if mode == "exit" {
        return;
    }
    let _ = child.wait();
}

fn alive(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == 259
    }
}

async fn pid_file(file: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(text) = std::fs::read_to_string(file)
            && let Ok(pid) = text.parse()
        {
            return pid;
        }
        assert!(Instant::now() < deadline, "child did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
async fn gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) {
        assert!(
            Instant::now() < deadline,
            "owned process {pid} survived Job cleanup"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn command(file: &Path, mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "helper", "--nocapture"])
        .env("MEERKAT_JOB_HELPER", mode)
        .env("MEERKAT_JOB_PID_FILE", file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[tokio::test]
async fn dropping_job_kills_parent_and_descendant() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    let (mut child, job) = Job::spawn(&mut command(&file, "wait")).unwrap();
    let parent = child.id().unwrap();
    let leaf = pid_file(&file).await;
    assert!(alive(parent) && alive(leaf));
    drop(job);
    gone(parent).await;
    gone(leaf).await;
    child.wait().await.unwrap();
}

#[tokio::test]
async fn descendants_remain_owned_after_leader_exits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    let (mut child, job) = Job::spawn(&mut command(&file, "exit")).unwrap();
    let leaf = pid_file(&file).await;
    assert!(child.wait().await.unwrap().success());
    assert!(alive(leaf));
    job.terminate();
    gone(leaf).await;
}

#[tokio::test]
async fn dropping_owner_future_releases_job() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    let (mut child, job) = Job::spawn(&mut command(&file, "wait")).unwrap();
    let leaf = pid_file(&file).await;
    let owner = tokio::spawn(async move {
        let _job = job;
        let _ = child.wait().await;
    });
    owner.abort();
    let _ = owner.await;
    gone(leaf).await;
}

#[tokio::test]
async fn host_crash_closes_non_inherited_job_handle() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    let mut host = command(&file, "host");
    host.kill_on_drop(true);
    let mut host = host.spawn().unwrap();
    let leaf = pid_file(&file).await;
    assert!(alive(leaf));
    host.kill().await.unwrap();
    host.wait().await.unwrap();
    gone(leaf).await;
}
