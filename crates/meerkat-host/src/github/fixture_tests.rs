// Run the real read worker with a temporary Host, repository, HOME and executable
// search path. The child test isolates process-global environment from concurrent tests.
use super::*;
use std::{env, fs, os::unix::fs::PermissionsExt, process::Command};

const CHILD: &str = "MEERKAT_TEST_GITHUB_FIXTURE";
const GH: &str = r#"#!/bin/sh
case "$1 $2" in
  "auth status") echo '{"login":"fixture","state":"success"}' ;;
  "api --hostname")
    case "$4" in
      rate_limit) echo '{"resources":{"core":{"remaining":0,"limit":5000,"reset":10},"search":{"remaining":25,"limit":30,"reset":12},"graphql":{"remaining":4000,"limit":5000,"reset":13}}}' ;;
      repos/me/toy) echo '{"fork":true,"parent":{"full_name":"acme/toy"}}' ;;
      repos/acme/toy/pulls*state=closed*) echo '[{"number":3,"state":"closed","head":{"ref":"feature","repo":{"full_name":"me/toy"}}}]' ;;
      repos/*/pulls*) echo '[]' ;;
      *) exit 1 ;;
    esac ;;
  "issue list")
    [ "$4" = "acme/toy" ] && [ "${12}" = "search term" ] || exit 1
    echo '[{"number":2,"title":"Example","state":"OPEN","url":"https://github.com/acme/toy/issues/2"}]' ;;
  "issue view")
    [ "$3" = "2" ] && [ "$5" = "acme/toy" ] || exit 1
    echo '{"number":2,"url":"https://github.com/acme/toy/issues/2","body":"body","comments":[{"body":"comment","author":{"login":"reader"}}]}' ;;
  "pr view")
    [ "$3" = "3" ] && [ "$5" = "acme/toy" ] || exit 1
    echo '{"number":3,"state":"MERGED","headRefName":"feature","url":"https://github.com/acme/toy/pull/3","statusCheckRollup":[{"name":"test","detailsUrl":"https://github.com/acme/toy/actions/runs/1","conclusion":"FAILURE"}]}' ;;
  *) exit 1 ;;
esac
"#;

#[test]
fn github_reads_use_host_identity_repo_scope_and_trusted_checkout() {
    if env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let gh = home.path().join("gh");
        fs::write(&gh, GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        let path = env::join_paths(
            std::iter::once(home.path().to_owned())
                .chain(env::split_paths(&env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "github::fixture_tests::github_reads_use_host_identity_repo_scope_and_trusted_checkout",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", path)
            .env("HOME", home.path())
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    let root = PathBuf::from(env::var_os("HOME").unwrap());
    let config = root.join("host");
    let repo = root.join("repo");
    let tree = root.join("checkout");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&config).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap()
                .status
                .success(),
            "{args:?}"
        )
    };
    git(&["init", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.com",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    git(&["remote", "add", "origin", "git@github.com:me/toy.git"]);
    git(&["worktree", "add", "-b", "feature", tree.to_str().unwrap()]);
    fs::create_dir(tree.join("src")).unwrap();
    image::RgbaImage::new(128, 128)
        .save(repo.join("logo.png"))
        .unwrap();
    let cache = RepoCache::default();
    let read = |op| super::read(&config, Some(&repo), true, op, &cache);
    let project_id = repo.to_str().unwrap().to_owned();
    let meta = Op::GithubRepo {
        mode: GithubRepoMode::Default,
        project_id: project_id.clone(),
    };
    assert!(read(meta.clone()).unwrap_err().contains("trusted"));
    trust::add(&config, &repo).unwrap();
    let metadata_only = Op::GithubRepo {
        project_id: project_id.clone(),
        mode: GithubRepoMode::MetadataOnly,
    };
    let Reply::GithubRepo(first) = read(metadata_only.clone()).unwrap() else {
        panic!()
    };
    assert!(first.icon_png.is_empty());
    assert_eq!(first.parent_slug, "acme/toy");
    let Reply::GithubRepo(metadata) = read(meta.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(metadata.slug, "me/toy");
    assert_eq!(metadata.parent_slug, "acme/toy");
    assert_eq!(
        image::load_from_memory(&metadata.icon_png).unwrap().width(),
        64
    );
    image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255]))
        .save(repo.join("logo.png"))
        .unwrap();
    assert_eq!(
        read(meta.clone()).unwrap(),
        Reply::GithubRepo(metadata.clone())
    );
    let Reply::GithubRepo(cached_metadata) = read(metadata_only).unwrap() else {
        panic!()
    };
    assert!(cached_metadata.icon_png.is_empty());
    let refreshed = read(Op::GithubRepo {
        project_id: project_id.clone(),
        mode: GithubRepoMode::Refresh,
    })
    .unwrap();
    assert_ne!(refreshed, Reply::GithubRepo(metadata));
    assert_eq!(read(meta).unwrap(), refreshed);
    let Reply::GithubStatus(status) = read(Op::GithubStatus).unwrap() else {
        panic!()
    };
    assert!(status.available && status.authenticated);
    assert_eq!(status.account, "fixture");
    assert_eq!(status.buckets.len(), 3);
    assert_eq!(status.buckets[0].remaining, 0);
    let Reply::GithubIssues(page) = read(Op::GithubIssues {
        project_id: project_id.clone(),
        query: "search term".into(),
        upstream: true,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(page.issues[0].number, 2);
    let Reply::GithubIssue(detail) = read(Op::GithubIssue {
        project_id: project_id.clone(),
        number: 2,
        upstream: true,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(detail.comments[0].body, "comment");
    let pull = Op::GithubPull {
        project_id,
        checkout: tree.join("src").display().to_string(),
    };
    assert!(read(pull.clone()).unwrap_err().contains("trusted"));
    trust::add(&config, &tree).unwrap();
    let Reply::GithubPull(pr) = read(pull).unwrap() else {
        panic!()
    };
    assert_eq!(pr.state, "MERGED");
    assert_eq!(pr.head, "feature");
    assert_eq!(pr.failed_checks[0].name, "test");

    // Without a GitHub avatar fallback, removing the logo makes a refresh fail.
    // Keep serving the last successful icon to ordinary reads.
    git(&["remote", "set-url", "origin", "file:///local/toy"]);
    let local_read = |mode| {
        read(Op::GithubRepo {
            project_id: repo.to_str().unwrap().into(),
            mode,
        })
    };
    let previous = local_read(GithubRepoMode::Default).unwrap();
    fs::remove_file(repo.join("logo.png")).unwrap();
    assert!(local_read(GithubRepoMode::Refresh).is_err());
    assert_eq!(local_read(GithubRepoMode::Default).unwrap(), previous);
}
