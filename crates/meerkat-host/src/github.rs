//! GitHub reads run on bounded background workers. A client selects a catalog ID;
//! the Host derives the repository and optional checkout from its own Git metadata.
mod cli;
#[cfg(all(test, unix))]
mod fixture_tests;
mod icon;
use crate::workspace_git as git;
use meerkat_protocol::{
    v1 as pb,
    view::{GithubRepoMode, WorkspaceOperation as Op, WorkspaceReply as Reply},
};
use meerkat_service_manager::trusted_directories as trust;
use serde_json::Value;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, String>;
#[derive(Default)]
pub(crate) struct RepoCache(Mutex<VecDeque<(PathBuf, Instant, pb::GithubRepo)>>);

fn valid_slug(slug: &str) -> bool {
    let Some((owner, name)) = slug.split_once('/') else {
        return false;
    };
    [owner, name].iter().all(|p| {
        !p.is_empty()
            && p.len() <= 100
            && !matches!(*p, "." | "..")
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

fn github_slug(origin: &str) -> Option<&str> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
        "ssh://git@github.com:22/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let slug = path.strip_suffix(".git").unwrap_or(path);
    valid_slug(slug).then_some(slug)
}

fn parent_slug(metadata: &Value) -> Option<&str> {
    metadata["parent"]["full_name"]
        .as_str()
        .filter(|s| valid_slug(s))
}

pub(crate) fn read(
    config: &Path,
    project: Option<&Path>,
    needs_grant: bool,
    op: Op,
    cache: &RepoCache,
) -> Result<Reply> {
    let client = cli::Cli::new(config)?;
    if matches!(op, Op::GithubStatus) {
        return Ok(Reply::GithubStatus(client.status()));
    }
    let authorize = |path: &Path| {
        if needs_grant {
            trust::authorize(config, path).map_err(|e| e.to_string())
        } else {
            path.canonicalize().map_err(|e| e.to_string())
        }
    };
    let mut dir = authorize(project.ok_or("No registered project")?)?;
    let check_metadata = |path: &Path| -> Result<()> {
        if needs_grant {
            for metadata in git::metadata_dirs(path)? {
                authorize(&metadata)?;
            }
        }
        Ok(())
    };
    check_metadata(&dir)?;
    if let Op::GithubPull { checkout, .. } = &op
        && !checkout.is_empty()
    {
        let checkout = authorize(Path::new(checkout))?;
        let tree = git::github_checkout(&dir, &checkout)?;
        if tree != dir {
            dir = authorize(&tree)?;
            check_metadata(&dir)?;
        }
    }
    let (origin, upstream, branch) = git::github_remotes(&dir)?;
    let slug = github_slug(&origin);
    let configured_upstream =
        github_slug(&upstream).filter(|u| !slug.is_some_and(|s| s.eq_ignore_ascii_case(u)));
    let issue_slug = |use_upstream: bool| -> Result<String> {
        let slug = slug.ok_or("Project origin is not on github.com")?;
        if !use_upstream {
            return Ok(slug.into());
        }
        if let Some(upstream) = configured_upstream {
            return Ok(upstream.into());
        }
        let repo = client.api(&format!("repos/{slug}"))?;
        parent_slug(&repo)
            .map(str::to_owned)
            .ok_or("The project has no GitHub upstream".into())
    };
    match op {
        Op::GithubRepo { mode, .. } => {
            let started = Instant::now();
            let slug = slug.unwrap_or_default();
            if mode != GithubRepoMode::Refresh
                && let Some(mut repo) = cache
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find(|(p, t, r)| {
                        p == &dir && r.slug == slug && t.elapsed() < Duration::from_secs(300)
                    })
                    .map(|(_, _, r)| r.clone())
            {
                if mode == GithubRepoMode::MetadataOnly {
                    repo.icon_png.clear();
                }
                return Ok(Reply::GithubRepo(repo));
            }
            let metadata = if slug.is_empty() {
                Value::Null
            } else {
                client.api(&format!("repos/{slug}")).unwrap_or_default()
            };
            let mut repo = pb::GithubRepo {
                slug: slug.into(),
                is_fork: metadata["fork"].as_bool().unwrap_or(false),
                parent_slug: configured_upstream
                    .or_else(|| parent_slug(&metadata))
                    .unwrap_or_default()
                    .into(),
                icon_png: Vec::new(),
            };
            if mode == GithubRepoMode::MetadataOnly {
                return Ok(Reply::GithubRepo(repo));
            }
            repo.icon_png = icon::load(
                &dir,
                slug.split_once('/').map(|(owner, _)| owner),
                metadata["owner"]["id"].as_u64(),
                &client.runtime,
            );
            if mode == GithubRepoMode::Refresh && repo.icon_png.is_empty() {
                return Err("No project icon could be loaded".into());
            }
            let mut entries = cache.0.lock().unwrap_or_else(|e| e.into_inner());
            // A slower earlier request must not overwrite a later refresh.
            if entries.iter().any(|(p, at, _)| p == &dir && *at > started) {
                return Ok(Reply::GithubRepo(repo));
            }
            entries.retain(|(p, _, _)| p != &dir);
            if entries.len() >= 128 {
                entries.pop_front();
            }
            entries.push_back((dir, started, repo.clone()));
            Ok(Reply::GithubRepo(repo))
        }
        Op::GithubIssues {
            query, upstream, ..
        } => client
            .issues(&issue_slug(upstream)?, &query)
            .map(Reply::GithubIssues),
        Op::GithubIssue {
            number, upstream, ..
        } => client
            .issue(&issue_slug(upstream)?, number)
            .map(Reply::GithubIssue),
        Op::GithubPull { .. } => {
            let Some(slug) = slug else {
                return Ok(Reply::GithubPull(Default::default()));
            };
            client
                .pull(slug, configured_upstream, &branch)
                .map(Reply::GithubPull)
        }
        _ => Err("Invalid GitHub operation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn derives_slug_only_from_github_remotes() {
        assert_eq!(github_slug("git@github.com:acme/toy.git"), Some("acme/toy"));
        assert_eq!(github_slug("https://github.com/acme/toy"), Some("acme/toy"));
        for origin in [
            "https://github.com.evil/acme/toy",
            "https://github.com/acme/../keys",
            "ssh://git@github.com/foo/bar?x",
            "file:///home/me/repo",
        ] {
            assert_eq!(github_slug(origin), None);
        }
    }
}
