//! GitHub replies can originate on a paired Host. Bound text, links and image dimensions
//! before handing them to native clients.
use super::ProtocolError;
use crate::v1 as pb;

fn check(ok: bool) -> Result<(), ProtocolError> {
    ok.then_some(())
        .ok_or(ProtocolError::InvalidField("github_reply"))
}

pub(super) fn repo(repo: &pb::GithubRepo) -> Result<(), ProtocolError> {
    let icon = &repo.icon_png;
    check(repo.slug.len() <= 201 && repo.parent_slug.len() <= 201)?;
    if !icon.is_empty() {
        check(
            icon.len() <= 24 * 1024
                && icon.len() >= 24
                && icon.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"),
        )?;
        for offset in [16, 20] {
            let dimension = u32::from_be_bytes(
                icon[offset..offset + 4]
                    .try_into()
                    .expect("checked header length"),
            );
            check((1..=64).contains(&dimension))?;
        }
    }
    Ok(())
}

pub(super) fn status(result: &pb::GithubStatus) -> Result<(), ProtocolError> {
    check(
        result.account.len() <= 100
            && result.message.len() <= 2048
            && result.buckets.len() <= 3
            && result.buckets.iter().all(|b| b.name.len() <= 64),
    )
}

pub(super) fn issue(i: &pb::GithubIssue) -> Result<(), ProtocolError> {
    check(
        i.number > 0
            && i.title.len() <= 1024
            && i.author.len() <= 100
            && i.state.len() <= 32
            && i.body.len() <= 64 * 1024
            && i.url.len() <= 2048
            && i.url.starts_with("https://github.com/")
            && i.comments.len() <= 30
            && i.comments
                .iter()
                .all(|c| c.author.len() <= 100 && c.body.len() <= 8192),
    )
}

pub(super) fn issues(page: &pb::GithubIssues) -> Result<(), ProtocolError> {
    check(page.issues.len() <= 50)?;
    for item in &page.issues {
        check(item.comments.is_empty() && item.body.is_empty())?;
        issue(item)?;
    }
    Ok(())
}

pub(super) fn pull(pr: &pb::GithubPull) -> Result<(), ProtocolError> {
    check(
        pr.title.len() <= 1024
            && pr.state.len() <= 32
            && pr.head.len() <= 1024
            && pr.base.len() <= 1024
            && pr.url.len() <= 2048
            && (pr.url.is_empty() || pr.url.starts_with("https://github.com/"))
            && pr.checks_state.len() <= 32
            && pr.failed_checks.len() <= 64
            && pr.failed_checks.iter().all(|c| {
                c.name.len() <= 512
                    && c.url.len() <= 2048
                    && (c.url.is_empty() || c.url.starts_with("https://"))
            }),
    )
}
