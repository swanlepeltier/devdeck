// SPDX-License-Identifier: AGPL-3.0-only

mod process;
mod worktree;

pub use worktree::{cleanup, prepare};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{ffi::OsStr, path::Path, time::Duration};

const LOCAL_TIMEOUT: Duration = Duration::from_secs(15);

fn git<I, S>(root: &Path, args: I, operation: &str) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = process::command("git", "");
    cmd.current_dir(root).args(args);
    process::run(cmd, operation, LOCAL_TIMEOUT)
}

fn parse_oid(oid: &str) -> Result<&str> {
    ensure!(
        matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "expected a full commit object ID"
    );
    Ok(oid)
}

fn resolve(root: &Path, revision: &str) -> Result<String> {
    let oid = git(
        root,
        [
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ],
        "resolve commit",
    )?;
    let oid = std::str::from_utf8(&oid)
        .context("invalid commit object ID")?
        .trim_end_matches('\n');
    Ok(parse_oid(oid)?.to_owned())
}

fn branch_ref(root: &Path, branch: &str) -> Result<String> {
    ensure!(
        !branch.is_empty() && !branch.starts_with('-') && !branch.chars().any(char::is_control),
        "invalid branch name"
    );
    let reference = format!("refs/heads/{branch}");
    git(
        root,
        ["check-ref-format", &reference],
        "validate branch name",
    )?;
    Ok(reference)
}

pub fn branches(root: &Path) -> Result<Value> {
    let output = git(
        root,
        [
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname:lstrip=2)",
            "refs/heads/",
        ],
        "list branches",
    )?;
    let names = std::str::from_utf8(&output).context("invalid branch name encoding")?;
    Ok(serde_json::json!(names.lines().collect::<Vec<_>>()))
}

pub fn diff(root: &Path, branch: &str) -> Result<String> {
    let base = resolve(root, "HEAD")?;
    let target = resolve(root, &branch_ref(root, branch)?)?;
    let output = git(
        root,
        [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--patch",
            "--submodule=short",
            "--unified=3",
            &format!("{base}...{target}"),
            "--",
        ],
        "diff branch",
    )?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

#[cfg(test)]
mod tests;
