use super::{Result, parent_slug};
use crate::runtime::{SearchPaths, login_env};
use meerkat_protocol::v1 as pb;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, runtime::Runtime, time::Instant};

const OUTPUT: usize = 512 * 1024;
pub(super) struct Cli {
    exe: Option<PathBuf>,
    dir: PathBuf,
    pub(super) runtime: Runtime,
    deadline: Instant,
}

fn text(v: &Value, key: &str, limit: usize) -> String {
    let s = v[key].as_str().unwrap_or_default();
    s[..s.floor_char_boundary(limit.min(s.len()))].to_owned()
}
fn uint(v: &Value, key: &str) -> u32 {
    v[key]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_default()
}

impl Cli {
    pub(super) fn new(config: &Path) -> Result<Self> {
        let paths = SearchPaths::system();
        let exe = paths
            .path
            .iter()
            .chain(&paths.install_dirs)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(if cfg!(windows) { "gh.exe" } else { "gh" }))
            .find(|p| p.is_file());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            exe,
            dir: config.to_owned(),
            runtime,
            deadline: Instant::now() + Duration::from_secs(25),
        })
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        let exe = self
            .exe
            .as_deref()
            .ok_or("GitHub CLI (gh) is not installed on this Host")?;
        let mut cmd = Command::new(exe);
        cmd.current_dir(&self.dir)
            .args(args)
            .env_clear()
            .envs(login_env::current().iter())
            .env("GH_HOST", "github.com")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "cat")
            .env("NO_COLOR", "1")
            .env("NoDefaultCurrentDirectoryInExePath", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        self.runtime.block_on(self.capture(cmd))
    }

    async fn capture(&self, mut cmd: Command) -> Result<Vec<u8>> {
        #[cfg(windows)]
        let (mut child, job) = process_guard::Job::spawn(&mut cmd).map_err(|e| e.to_string())?;
        #[cfg(not(windows))]
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let stdout = child.stdout.take().expect("piped stdout");
        let mut output = Vec::new();
        let read = async {
            stdout
                .take((OUTPUT + 1) as u64)
                .read_to_end(&mut output)
                .await
                .map_err(|e| e.to_string())?;
            if output.len() > OUTPUT {
                return Err("GitHub response exceeds the size limit".to_owned());
            }
            let status = child.wait().await.map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!(
                    "GitHub CLI request failed ({status}). Check Host authentication, network and repository access."
                ));
            }
            Ok(())
        };
        let result = tokio::time::timeout_at(self.deadline, read)
            .await
            .unwrap_or_else(|_| Err("GitHub request timed out".into()));
        if result.is_err() {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // SAFETY: the child was spawned in a dedicated process group.
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            #[cfg(windows)]
            job.terminate();
            let _ = child.kill().await;
        }
        result.map(|()| output)
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        let bytes = self.run(args)?;
        serde_json::from_slice(&bytes).map_err(|_| "GitHub CLI returned an invalid response".into())
    }
    pub(super) fn api(&self, path: &str) -> Result<Value> {
        self.json(&["api", "--hostname", "github.com", path])
    }
    pub(super) fn status(&self) -> pb::GithubStatus {
        let mut status = pb::GithubStatus {
            available: self.exe.is_some(),
            ..Default::default()
        };
        if !status.available {
            status.message = "GitHub CLI (gh) is not installed on this Host".into();
            return status;
        }
        let account = self.json(&[
            "auth",
            "status",
            "--active",
            "--hostname",
            "github.com",
            "--json",
            "hosts",
            "--jq",
            r#".hosts["github.com"] // [] | map({login,state}) | first // {}"#,
        ]);
        match account {
            Ok(v) if !v["login"].is_string() => {
                status.message =
                    "No GitHub account is signed in on this Host. Run gh auth login.".into();
                return status;
            }
            Ok(v) => {
                status.account = text(&v, "login", 100);
                status.authenticated = v["state"] == "success";
                if !status.authenticated {
                    status.message = "GitHub could not verify this account.".into();
                }
            }
            Err(error) => status.message = error,
        }
        match self.api("rate_limit") {
            Ok(v) => {
                for (key, name) in [
                    ("core", "REST"),
                    ("search", "Search"),
                    ("graphql", "GraphQL"),
                ] {
                    let bucket = &v["resources"][key];
                    if bucket.is_object() {
                        status.buckets.push(pb::GithubQuota {
                            name: name.into(),
                            remaining: uint(bucket, "remaining"),
                            limit: uint(bucket, "limit"),
                            reset_unix_seconds: bucket["reset"].as_i64().unwrap_or_default(),
                        });
                    }
                }
            }
            Err(error) => status.message = error,
        }
        status
    }
    pub(super) fn issues(&self, slug: &str, query: &str) -> Result<pb::GithubIssues> {
        let mut args = vec![
            "issue",
            "list",
            "--repo",
            slug,
            "--state",
            "all",
            "--limit",
            "50",
            "--json",
            "number,title,state,url,author",
        ];
        if !query.is_empty() {
            args.extend(["--search", query]);
        }
        let result = self.json(&args)?;
        let issues = result
            .as_array()
            .ok_or("Invalid GitHub issues response")?
            .iter()
            .filter_map(|v| parse_issue(v, slug))
            .take(50)
            .collect();
        Ok(pb::GithubIssues { issues })
    }
    pub(super) fn issue(&self, slug: &str, number: u32) -> Result<pb::GithubIssue> {
        let v = self.json(&[
            "issue",
            "view",
            &number.to_string(),
            "--repo",
            slug,
            "--json",
            "number,title,state,url,author,body,comments",
        ])?;
        parse_issue(&v, slug)
            .filter(|i| i.number == number)
            .ok_or("Invalid GitHub issue response".into())
    }
    pub(super) fn pull(
        &self,
        slug: &str,
        configured_upstream: Option<&str>,
        branch: &str,
    ) -> Result<pb::GithubPull> {
        if branch.is_empty() {
            return Ok(Default::default());
        }
        let metadata;
        let parent = if let Some(upstream) = configured_upstream {
            Some(upstream)
        } else {
            metadata = self.api(&format!("repos/{slug}"))?;
            parent_slug(&metadata)
        };
        let owner = slug.split_once('/').expect("validated slug").0;
        let head = format!("{owner}:{branch}");
        let repos: Vec<_> = parent
            .into_iter()
            .filter(|p| *p != slug)
            .chain(std::iter::once(slug))
            .collect();
        // An open PR takes priority over more recently updated closed PRs in either repository.
        // GitHub's head filter includes the owner and can still match another fork by that owner.
        let mut best = None;
        for state in ["open", "closed"] {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("head", &head)
                .append_pair("state", state)
                .append_pair("sort", "updated")
                .append_pair("direction", "desc")
                .append_pair("per_page", "5")
                .finish();
            for repo in &repos {
                let pulls = self.api(&format!("repos/{repo}/pulls?{query}"))?;
                let items = pulls.as_array().ok_or("Invalid GitHub pull request list")?;
                if let Some(item) = items.iter().find(|item| {
                    item["head"]["repo"]["full_name"]
                        .as_str()
                        .is_some_and(|head| head.eq_ignore_ascii_case(slug))
                        && item["head"]["ref"].as_str() == Some(branch)
                }) {
                    let updated = text(item, "updated_at", 64);
                    if best.as_ref().is_none_or(|(date, _, _)| updated > *date) {
                        best = Some((updated, *repo, uint(item, "number")));
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        if let Some((_, repo, number)) = best {
            if number == 0 {
                return Err("Invalid GitHub pull request number".into());
            }
            let pr = self.json(&[
                "pr",
                "view",
                &number.to_string(),
                "--repo",
                repo,
                "--json",
                "number,title,url,state,isDraft,headRefName,baseRefName,statusCheckRollup",
            ])?;
            return Ok(parse_pull(&pr));
        }
        Ok(pb::GithubPull {
            head: branch.to_owned(),
            ..Default::default()
        })
    }
}

fn parse_issue(v: &Value, slug: &str) -> Option<pb::GithubIssue> {
    let number = uint(v, "number");
    let url = text(v, "url", 2048);
    if number == 0
        || !url.eq_ignore_ascii_case(&format!("https://github.com/{slug}/issues/{number}"))
    {
        return None;
    }
    Some(pb::GithubIssue {
        number,
        title: text(v, "title", 1024),
        state: text(v, "state", 32),
        url,
        author: text(&v["author"], "login", 100),
        body: text(v, "body", 64 * 1024),
        comments: v["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .take(30)
            .map(|c| pb::GithubComment {
                author: text(&c["author"], "login", 100),
                body: text(c, "body", 8192),
            })
            .collect(),
    })
}

fn parse_pull(pr: &Value) -> pb::GithubPull {
    let mut failed = vec![];
    let mut pending = false;
    let checks = pr["statusCheckRollup"].as_array();
    for c in checks.into_iter().flatten() {
        let legacy = c["__typename"] == "StatusContext";
        let state = if legacy {
            c["state"].as_str()
        } else {
            c["conclusion"].as_str()
        }
        .unwrap_or_default();
        match state {
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" | "STALE" => {
                if failed.len() < 64 {
                    let name = text(c, if legacy { "context" } else { "name" }, 512);
                    let raw = text(c, if legacy { "targetUrl" } else { "detailsUrl" }, 2048);
                    let url = url::Url::parse(&raw)
                        .ok()
                        .filter(|u| {
                            u.scheme() == "https"
                                && u.host().is_some()
                                && u.password().is_none()
                                && u.username().is_empty()
                        })
                        .map_or(String::new(), |_| raw);
                    failed.push(pb::GithubCheck { name, url });
                }
            }
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => (),
            _ => pending = true,
        }
    }
    let checks_state = if !failed.is_empty() {
        "failure"
    } else if pending {
        "pending"
    } else if checks.is_none_or(Vec::is_empty) {
        "none"
    } else {
        "success"
    };
    pb::GithubPull {
        number: uint(pr, "number"),
        title: text(pr, "title", 1024),
        state: if pr["isDraft"] == true {
            "DRAFT".into()
        } else {
            text(pr, "state", 32)
        },
        url: text(pr, "url", 2048),
        head: text(pr, "headRefName", 1024),
        base: text(pr, "baseRefName", 1024),
        checks_state: checks_state.into(),
        failed_checks: failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn check_summaries_support_check_runs_and_legacy_contexts() {
        let pr = parse_pull(
            &json!({"statusCheckRollup":[{"name":"running","status":"IN_PROGRESS"},{"name":"test","conclusion":"FAILURE","detailsUrl":"https://github.com/o/r/actions/runs/1"},{"__typename":"StatusContext","context":"external","state":"ERROR","targetUrl":"file:///private/file"}]}),
        );
        assert_eq!(pr.checks_state, "failure");
        assert_eq!(pr.failed_checks.len(), 2);
        assert_eq!(pr.failed_checks[1].url, "");
        assert_eq!(
            parse_pull(&json!({"statusCheckRollup":[]})).checks_state,
            "none"
        );
    }
    #[test]
    fn search_results_cannot_escape_the_selected_repo() {
        let issue = json!({"number":2,"url":"https://github.com/other/repo/issues/2"});
        assert!(parse_issue(&issue, "allowed/repo").is_none());
        assert!(parse_issue(&issue, "other/repo").is_some());
    }
}
