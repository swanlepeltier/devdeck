// SPDX-License-Identifier: AGPL-3.0-only

mod process;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, time::Duration};

const API_TIMEOUT: Duration = Duration::from_secs(30);
const CLONE_TIMEOUT: Duration = Duration::from_secs(180);
const PR_FIELDS: &str =
    "number,title,author,statusCheckRollup,reviewDecision,mergeable,headRefOid,headRefName,url";

fn gh_command(protocols: &str) -> Command {
    // All commands here are explicitly scoped, not based on cwd or GH_REPO.
    let mut command = process::command("gh", protocols);
    command.current_dir("/");
    command
}

fn run_gh(command: Command, operation: &str) -> Result<Vec<u8>> {
    process::run(command, operation, API_TIMEOUT)
}

fn validate_slug(slug: &str) -> Result<&str> {
    let (owner, repo) = slug
        .split_once('/')
        .context("expected a GitHub owner/repo slug")?;
    ensure!(
        !owner.is_empty()
            && owner.len() <= 39
            && !owner.starts_with('-')
            && !owner.ends_with('-')
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !repo.is_empty()
            && repo.len() <= 100
            && !matches!(repo, "." | "..")
            && repo
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "invalid GitHub owner/repo slug"
    );
    Ok(slug)
}

fn remote_slug(url: &str) -> Result<&str> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .into_iter()
    .find_map(|prefix| url.strip_prefix(prefix))
    .context("origin is not a supported GitHub remote")?;
    validate_slug(path.strip_suffix(".git").unwrap_or(path))
}

fn origin_slug(root: &Path) -> Result<String> {
    let mut git = process::command("git", "");
    git.current_dir(root).args(["rev-parse", "--show-prefix"]);
    let prefix = process::run(git, "verify Git repository root", API_TIMEOUT)?;
    ensure!(prefix == b"\n", "expected a Git repository root");
    let mut git = process::command("git", "");
    git.current_dir(root)
        .args(["config", "--null", "--get-all", "remote.origin.url"]);
    let output = process::run(git, "read Git origin URL", API_TIMEOUT)?;
    let raw = std::str::from_utf8(&output).context("invalid Git origin URL")?;
    let url = raw.strip_suffix('\0').context("invalid Git origin URL")?;
    Ok(remote_slug(url)?.to_owned())
}

fn pr_args(command: &mut Command, verb: &str, slug: &str, n: u64) -> Result<()> {
    ensure!(n > 0, "invalid pull request number");
    command.args([
        "pr",
        verb,
        "--repo",
        &format!("github.com/{slug}"),
        &n.to_string(),
    ]);
    Ok(())
}

pub fn available() -> bool {
    let mut command = gh_command("");
    command.args(["auth", "status", "--hostname", "github.com"]);
    process::run(command, "check GitHub login", Duration::from_secs(12)).is_ok()
}

pub fn repos() -> Result<Value> {
    list_repos_with(run_gh)
}

fn list_repos_with(run: impl FnOnce(Command, &str) -> Result<Vec<u8>>) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repo {
        name_with_owner: String,
    }
    let mut command = gh_command("");
    command.args(["repo", "list", "--limit", "1000", "--json", "nameWithOwner"]);
    let output = run(command, "list GitHub repositories")?;
    let repos: Vec<Repo> = serde_json::from_slice(&output)
        .map_err(|_| anyhow::anyhow!("invalid GitHub repository response"))?;
    let slugs = repos
        .iter()
        .map(|repo| validate_slug(&repo.name_with_owner))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!(slugs))
}

pub fn clone_repo(slug: &str, dest: &Path) -> Result<()> {
    clone_with(slug, dest, |cmd, operation| {
        process::run(cmd, operation, CLONE_TIMEOUT)
    })
}

fn clone_with(
    slug: &str,
    dest: &Path,
    run: impl FnOnce(Command, &str) -> Result<Vec<u8>>,
) -> Result<()> {
    validate_slug(slug)?;
    // gh interprets this suffix as a wiki selector, not a repository name.
    ensure!(!slug.ends_with(".wiki"), "wiki clone is not supported");
    let name = dest.file_name().context("invalid clone destination")?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dest = fs::canonicalize(parent)
        .context("clone destination parent must exist")?
        .join(name);
    ensure!(
        !dest.components().any(|part| part.as_os_str() == ".git"),
        "invalid clone destination"
    );
    ensure!(
        matches!(fs::symlink_metadata(&dest), Err(err) if err.kind() == std::io::ErrorKind::NotFound),
        "clone destination already exists or is inaccessible"
    );
    let mut command = gh_command("https:ssh");
    command.args(["repo", "clone", &format!("https://github.com/{slug}.git")]);
    command.arg(&dest).args([
        "--",
        "--no-recurse-submodules",
        "--template=",
        "--origin=origin",
    ]);
    run(command, "clone GitHub repository")?;
    Ok(())
}

pub fn prs(root: &Path) -> Result<Value> {
    let slug = origin_slug(root)?;
    let mut command = gh_command("");
    command.args([
        "pr",
        "list",
        "--repo",
        &format!("github.com/{slug}"),
        "--state",
        "open",
        "--limit",
        "100",
        "--json",
        PR_FIELDS,
    ]);
    let output = run_gh(command, "list GitHub pull requests")?;
    normalize_prs(
        std::str::from_utf8(&output).context("invalid GitHub pull request response")?,
        &slug,
    )
}

pub struct Review {
    pub base: String,
    pub sha: String,
    pub patch: String,
}

pub fn review(root: &Path, n: u64, sha: &str) -> Result<Review> {
    review_with(&origin_slug(root)?, n, sha, run_gh)
}

fn review_with(
    slug: &str,
    n: u64,
    sha: &str,
    mut run: impl FnMut(Command, &str) -> Result<Vec<u8>>,
) -> Result<Review> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Tips {
        base_ref_oid: String,
        head_ref_oid: String,
        url: String,
    }

    ensure!(valid_oid(sha), "expected a full GitHub commit object ID");
    let mut command = gh_command("");
    ensure!(n > 0, "invalid pull request number");
    // Older gh builds cannot expose baseRefOid through pr view --json.
    command.args([
        "api",
        "--hostname",
        "github.com",
        &format!("repos/{slug}/pulls/{n}"),
        "--jq",
        "{baseRefOid:.base.sha,headRefOid:.head.sha,url:.html_url}",
    ]);
    let output = run(command, "read GitHub pull request commits")?;
    let tips: Tips = serde_json::from_slice(&output)
        .map_err(|_| anyhow::anyhow!("invalid GitHub pull request response"))?;
    ensure!(
        valid_oid(&tips.base_ref_oid)
            && valid_oid(&tips.head_ref_oid)
            && tips
                .url
                .eq_ignore_ascii_case(&format!("https://github.com/{slug}/pull/{n}")),
        "invalid GitHub pull request response"
    );
    ensure!(
        tips.head_ref_oid == sha,
        "PR changed. Refresh and review again."
    );

    // Compare fixed commits. A diff fetched by PR number can race a ref update.
    let base = tips.base_ref_oid;
    let mut command = gh_command("");
    command.args([
        "api",
        "--hostname",
        "github.com",
        "--method",
        "GET",
        "-H",
        "Accept: application/vnd.github.diff",
        &format!("repos/{slug}/compare/{base}...{sha}"),
    ]);
    let patch = String::from_utf8(run(command, "compare GitHub commits")?)
        .context("invalid GitHub compare response encoding")?;
    // Check the response framing, not whether GitHub included every change.
    let mut lines = patch.lines();
    ensure!(
        !patch.contains('\0')
            && patch.ends_with('\n')
            && lines
                .next()
                .and_then(|line| line.strip_prefix("diff --git "))
                .is_some_and(|paths| !paths.trim().is_empty())
            && lines.next().is_some_and(|line| [
                "index ",
                "old mode ",
                "new file mode ",
                "deleted file mode ",
                "similarity index ",
                "dissimilarity index ",
                "Binary files ",
                "--- "
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))),
        "invalid or empty GitHub compare patch"
    );
    Ok(Review {
        base,
        sha: tips.head_ref_oid,
        patch,
    })
}

pub fn merge(root: &Path, n: u64, sha: &str, method: &str) -> Result<()> {
    merge_with(&origin_slug(root)?, n, sha, method, run_gh)
}

fn merge_with(
    slug: &str,
    n: u64,
    sha: &str,
    method: &str,
    run: impl FnOnce(Command, &str) -> Result<Vec<u8>>,
) -> Result<()> {
    ensure!(n > 0, "invalid pull request number");
    ensure!(valid_oid(sha), "expected a full GitHub commit object ID");
    ensure!(
        matches!(method, "merge" | "squash" | "rebase"),
        "invalid pull request merge method"
    );
    // Use the immediate merge endpoint, never gh pr merge's merge-queue behavior.
    let mut command = gh_command("");
    command.args([
        "api",
        "--hostname",
        "github.com",
        "--method",
        "PUT",
        &format!("repos/{slug}/pulls/{n}/merge"),
        "-f",
        &format!("sha={sha}"),
        "-f",
        &format!("merge_method={method}"),
    ]);
    let output = run(command, "merge GitHub pull request")?;
    let response: Value = serde_json::from_slice(&output)
        .map_err(|_| anyhow::anyhow!("invalid GitHub merge response"))?;
    ensure!(
        response.get("merged").and_then(Value::as_bool) == Some(true),
        "GitHub did not merge the pull request"
    );
    Ok(())
}

pub fn close(root: &Path, n: u64) -> Result<()> {
    let mut command = gh_command("");
    pr_args(&mut command, "close", &origin_slug(root)?, n)?;
    run_gh(command, "close GitHub pull request")?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    number: u64,
    title: String,
    author: Option<Author>,
    status_check_rollup: Option<Vec<Check>>,
    review_decision: Option<String>,
    mergeable: String,
    head_ref_oid: String,
    head_ref_name: String,
    url: String,
}

#[derive(Deserialize)]
struct Author {
    login: String,
    #[serde(default, alias = "isBot")]
    is_bot: bool,
}

#[derive(Deserialize)]
struct Check {
    status: Option<String>,
    conclusion: Option<String>,
    state: Option<String>,
}

fn valid_oid(oid: &str) -> bool {
    oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn ci_result(checks: &[Check]) -> &'static str {
    let mut pending = false;
    for check in checks {
        let state = match check.status.as_deref() {
            Some("COMPLETED") => check.conclusion.as_deref(),
            None => check.state.as_deref(),
            _ => None,
        };
        match state {
            Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => (),
            Some(
                "FAILURE" | "ERROR" | "ACTION_REQUIRED" | "CANCELLED" | "TIMED_OUT" | "STALE"
                | "STARTUP_FAILURE",
            ) => return "failure",
            _ => pending = true,
        }
    }
    if checks.is_empty() {
        "none"
    } else if pending {
        "pending"
    } else {
        "success"
    }
}

fn normalize_prs(output: &str, slug: &str) -> Result<Value> {
    let prs = serde_json::from_str::<Vec<PullRequest>>(output)
        .map_err(|_| anyhow::anyhow!("invalid GitHub pull request response"))?;
    let prs = prs
        .into_iter()
        .map(|pr| {
            ensure!(
                pr.number > 0 && valid_oid(&pr.head_ref_oid),
                "invalid GitHub pull request response"
            );
            ensure!(
                pr.url
                    .eq_ignore_ascii_case(&format!("https://github.com/{slug}/pull/{}", pr.number)),
                "unexpected GitHub pull request repository"
            );
            let (author, agent) = pr.author.map_or_else(
                || (String::new(), false),
                |author| {
                    let agent = author.is_bot || author.login.ends_with("[bot]");
                    (author.login, agent)
                },
            );
            let prefixes = std::env::var("DEVDECK_AGENT_PREFIXES")
                .unwrap_or_else(|_| "codex/,claude/,copilot/,agent/,hermes/".into());
            let agent = agent
                || prefixes
                    .split(',')
                    .map(str::trim)
                    .any(|prefix| !prefix.is_empty() && pr.head_ref_name.starts_with(prefix));
            Ok(json!({
                "number": pr.number, "title": pr.title, "author": author, "agent": agent,
                "ci": ci_result(pr.status_check_rollup.as_deref().unwrap_or_default()),
                "review": pr.review_decision.unwrap_or_default(), "mergeable": pr.mergeable,
                "sha": pr.head_ref_oid, "branch": pr.head_ref_name, "url": pr.url,
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Array(prs))
}

#[cfg(test)]
mod tests;
