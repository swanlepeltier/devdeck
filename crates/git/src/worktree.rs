// SPDX-License-Identifier: AGPL-3.0-only

use crate::{branch_ref, git, parse_oid, process, resolve};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn verify_root(root: &Path) -> Result<()> {
    let output = git(
        root,
        ["rev-parse", "--is-inside-work-tree", "--show-prefix"],
        "verify Git repository root",
    )?;
    ensure!(output == b"true\n\n", "expected a Git worktree root");
    Ok(())
}

fn config(root: &Path) -> Result<Vec<(String, String)>> {
    let data = git(
        root,
        ["config", "--null", "--list"],
        "inspect Git configuration",
    )?;
    let data = std::str::from_utf8(&data).context("invalid Git configuration encoding")?;
    data.split_terminator('\0')
        .map(|entry| {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            ensure!(
                !key.starts_with("filter.")
                    && !key.starts_with("include.")
                    && !key.starts_with("includeif.")
                    && key != "core.worktree",
                "unsupported Git worktree configuration"
            );
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn remote_slug(url: &str) -> Result<&str> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .into_iter()
    .find_map(|prefix| url.strip_prefix(prefix))
    .context("expected a GitHub remote")?;
    let slug = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = slug
        .split_once('/')
        .context("invalid GitHub repository slug")?;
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
        "invalid GitHub repository slug"
    );
    Ok(slug)
}

fn checkout_slug(config: &[(String, String)]) -> Result<&str> {
    let mut fetch_urls = BTreeMap::new();
    let mut push_urls = BTreeMap::new();
    for (key, value) in config {
        ensure!(
            !key.starts_with("url.")
                && key != "core.alternaterefscommand"
                && (!key.starts_with("credential.")
                    || matches!(
                        (key.as_str(), value.as_str()),
                        ("credential.helper", "") | ("credential.interactive", "false")
                    ))
                && (!key.starts_with("http.")
                    || matches!(
                        (key.as_str(), value.as_str()),
                        ("http.followredirects", "false") | ("http.sslverify", "true")
                    )),
            "unsupported Git network configuration for PR checkout"
        );
        let Some((remote, field)) = key
            .strip_prefix("remote.")
            .and_then(|key| key.rsplit_once('.'))
        else {
            continue;
        };
        ensure!(
            !remote.is_empty()
                && !remote.starts_with('-')
                && remote
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')),
            "unsupported Git remote name"
        );
        match field {
            "url" => ensure!(
                fetch_urls.insert(remote, remote_slug(value)?).is_none(),
                "ambiguous Git fetch remote"
            ),
            "pushurl" => ensure!(
                push_urls.insert(remote, remote_slug(value)?).is_none(),
                "ambiguous Git push remote"
            ),
            "fetch" => ensure!(
                value == &format!("+refs/heads/*:refs/remotes/{remote}/*"),
                "unsupported Git fetch mapping"
            ),
            "gh-resolved" | "push" => (),
            _ => bail!("unsupported Git remote configuration for PR checkout"),
        }
    }
    for (remote, push) in push_urls {
        ensure!(
            fetch_urls
                .get(remote)
                .is_some_and(|fetch| fetch.eq_ignore_ascii_case(push)),
            "Git fetch and push remotes do not match"
        );
    }
    fetch_urls
        .get("origin")
        .copied()
        .context("missing GitHub origin remote")
}

fn destination(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("invalid worktree destination")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = fs::canonicalize(parent)
        .context("worktree destination parent must exist")?
        .join(name);
    ensure!(
        !path.components().any(|part| part.as_os_str() == ".git"),
        "invalid worktree destination"
    );
    Ok(path)
}

fn linked_detached(root: &Path, dest: &Path) -> Result<bool> {
    let list = git(
        root,
        ["worktree", "list", "--porcelain", "-z"],
        "list Git worktrees",
    )?;
    let mut records = list.split(|b| *b == 0);
    let mut is_main = true;
    while let Some(field) = records.next() {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            let matches = !is_main && path == dest.as_os_str().as_bytes();
            is_main = false;
            let mut detached = false;
            for field in records.by_ref().take_while(|field| !field.is_empty()) {
                detached |= field == b"detached";
            }
            if matches {
                return Ok(detached);
            }
        }
    }
    Ok(false)
}

fn remove_worktree(root: &Path, dest: &Path, force: bool) -> Result<()> {
    let options = if force {
        ["worktree", "remove", "--force", "--"].as_slice()
    } else {
        ["worktree", "remove", "--"].as_slice()
    };
    git(
        root,
        options.iter().map(OsStr::new).chain([dest.as_os_str()]),
        "remove Git worktree",
    )?;
    Ok(())
}

fn remove_new_worktree(root: &Path, dest: &Path) -> Result<()> {
    if linked_detached(root, dest)? {
        remove_worktree(root, dest, true)?;
    } else {
        match fs::remove_dir(dest) {
            Ok(()) => (),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => bail!("could not remove failed Git worktree directory"),
        }
    }
    Ok(())
}

fn pr_tip(
    slug: &str,
    pr: u64,
    run: &mut impl FnMut(Command, &str) -> Result<Vec<u8>>,
) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Tip {
        head_ref_oid: String,
        url: String,
    }

    let mut command = process::command("gh", "");
    command.current_dir("/").args([
        "pr",
        "view",
        "--repo",
        &format!("github.com/{slug}"),
        &pr.to_string(),
        "--json",
        "headRefOid,url",
    ]);
    let tip: Tip = serde_json::from_slice(&run(command, "resolve GitHub pull request")?)
        .map_err(|_| anyhow::anyhow!("invalid GitHub pull request response"))?;
    ensure!(
        tip.url
            .eq_ignore_ascii_case(&format!("https://github.com/{slug}/pull/{pr}")),
        "unexpected GitHub pull request repository"
    );
    ensure!(
        tip.head_ref_oid.len() == 40,
        "expected a full GitHub commit object ID"
    );
    Ok(parse_oid(&tip.head_ref_oid)?.to_owned())
}

pub fn prepare(
    root: &Path,
    dest: &Path,
    branch: Option<&str>,
    pr: Option<u64>,
    sha: Option<&str>,
) -> Result<String> {
    prepare_with_gh(root, dest, branch, pr, sha, |cmd, operation| {
        let timeout = if operation == "checkout GitHub pull request" {
            180
        } else {
            30
        };
        process::run(cmd, operation, Duration::from_secs(timeout))
    })
}

pub(crate) fn prepare_with_gh(
    root: &Path,
    dest: &Path,
    branch: Option<&str>,
    pr: Option<u64>,
    sha: Option<&str>,
    mut run: impl FnMut(Command, &str) -> Result<Vec<u8>>,
) -> Result<String> {
    ensure!(
        branch.is_none() || pr.is_none(),
        "select a branch or a pull request, not both"
    );
    ensure!(pr != Some(0), "invalid pull request number");
    let expected = sha.map(parse_oid).transpose()?;
    let dest = destination(dest)?;
    verify_root(root)?;
    let config = config(root)?;
    let initial = if let Some(branch) = branch {
        resolve(root, &branch_ref(root, branch)?)?
    } else if let (None, Some(expected)) = (pr, expected) {
        resolve(root, expected)?
    } else {
        resolve(root, "HEAD")?
    };
    let checkout = pr
        .map(|pr| -> Result<_> {
            let slug = checkout_slug(&config)?;
            let tip = pr_tip(slug, pr, &mut run)?;
            Ok((slug, pr, tip))
        })
        .transpose()?;
    let selected = checkout
        .as_ref()
        .map_or(initial.as_str(), |(_, _, tip)| tip);
    if let Some(expected) = expected {
        ensure!(
            expected.eq_ignore_ascii_case(selected),
            "selected ref no longer matches the expected commit"
        );
    }

    // Reserve the path before Git creates any files. Rollback owns only this new directory.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dest)
        .context("could not reserve new worktree directory")?;
    let result = (|| {
        git(
            root,
            ["worktree", "add", "--detach", "--"]
                .iter()
                .map(OsStr::new)
                .chain([dest.as_os_str(), OsStr::new(&initial)]),
            "create detached Git worktree",
        )?;
        if let Some((slug, pr, _)) = &checkout {
            let mut command = process::command("gh", "https:ssh");
            command.current_dir(&dest).args([
                "pr",
                "checkout",
                "--detach",
                "--repo",
                &format!("github.com/{slug}"),
                &pr.to_string(),
            ]);
            run(command, "checkout GitHub pull request")?;
        }
        let actual = resolve(&dest, "HEAD")?;
        ensure!(
            actual.eq_ignore_ascii_case(selected),
            "worktree checked out a different commit"
        );
        ensure!(
            linked_detached(root, &dest)?,
            "Git worktree is not detached"
        );
        Ok(actual)
    })();
    if result.is_err() {
        remove_new_worktree(root, &dest)
            .context("prepare failed and the new worktree could not be cleaned up")?;
    }
    result
}

pub fn cleanup(root: &Path, dest: &Path) -> Result<()> {
    verify_root(root)?;
    let dest = destination(dest)?;
    ensure!(
        fs::canonicalize(root).context("invalid worktree root")? != dest,
        "cannot remove the source worktree"
    );
    ensure!(
        fs::symlink_metadata(&dest).is_ok_and(|m| m.is_dir()) && linked_detached(root, &dest)?,
        "expected a detached linked worktree belonging to this repository"
    );
    config(&dest)?;
    let flags = git(
        &dest,
        ["ls-files", "-v", "-z"],
        "inspect worktree index flags",
    )?;
    ensure!(
        !flags.split(|byte| *byte == 0).any(|entry| entry
            .first()
            .is_some_and(|&flag| flag == b'S' || flag.is_ascii_lowercase())),
        "worktree index hides file changes; refusing to remove it"
    );
    let index = git(
        &dest,
        ["ls-files", "--stage", "-z"],
        "inspect worktree submodules",
    )?;
    for entry in index
        .split(|byte| *byte == 0)
        .filter(|entry| entry.starts_with(b"160000 "))
    {
        let tab = entry
            .iter()
            .position(|byte| *byte == b'\t')
            .context("invalid worktree index")?;
        let path = Path::new(OsStr::from_bytes(&entry[tab + 1..]));
        ensure!(
            path.components()
                .all(|part| matches!(part, std::path::Component::Normal(_))),
            "invalid submodule path in worktree index"
        );
        match fs::symlink_metadata(dest.join(path)) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Ok(meta)
                if meta.is_dir()
                    && fs::read_dir(dest.join(path))
                        .is_ok_and(|mut entries| entries.next().is_none()) => {}
            _ => bail!("worktree contains a populated submodule; refusing to remove it"),
        }
    }
    let status = git(
        &dest,
        [
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=dirty",
        ],
        "check worktree for local changes",
    )?;
    ensure!(
        status.is_empty(),
        "worktree contains local changes; refusing to remove it"
    );
    remove_worktree(root, &dest, false)
}
