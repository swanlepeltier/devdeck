// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::worktree::prepare_with_gh;
use std::{fs, path::Path, process::Command};

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=DevDeck",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}: {:?}", args, output);
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    fs::write(dir.path().join("base"), "base\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "base"]);
    dir
}

#[test]
fn branch_diff_uses_merge_base_and_excludes_uncommitted_changes() {
    let dir = repo();
    let root = dir.path();
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "-c", "feature/topic"]);
    fs::write(root.join("feature"), "feature change\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "feature"]);
    let sha = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "main"]);
    fs::write(root.join("main"), "main only\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "main"]);
    fs::write(root.join("base"), "local change\n").unwrap();
    assert_eq!(
        branches(root).unwrap(),
        serde_json::json!(["feature/topic", "main"])
    );
    let review = review(root, "feature/topic").unwrap();
    git(root, &["branch", "-f", "feature/topic", "HEAD"]);
    assert_eq!(review.base, base);
    assert_eq!(review.sha, sha);
    let patch = review.patch;
    assert!(patch.contains("+feature change"));
    assert!(!patch.contains("main only"));
    assert!(!patch.contains("local change"));
    assert!(diff(root, "HEAD~1").is_err());
}

#[test]
fn prepare_returns_full_oid_without_switching_or_running_checkout_hook() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("with spaces");
    git(root, &["branch", "topic"]);
    let hooks = root.join("hooks");
    fs::create_dir(&hooks).unwrap();
    std::os::unix::fs::symlink("/bin/false", hooks.join("post-checkout")).unwrap();
    git(root, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    let oid = git(root, &["rev-parse", "topic"]);
    assert_eq!(
        prepare(root, &dest, Some("topic"), None, Some(&oid)).unwrap(),
        oid
    );
    assert_eq!(git(root, &["branch", "--show-current"]), "main");
    assert!(git(&dest, &["branch", "--show-current"]).is_empty());
    assert!(prepare(root, &dest, Some("topic"), None, None).is_err());
    cleanup(root, &dest).unwrap();
    assert!(!dest.exists());
}

#[test]
fn cleanup_refuses_ignored_and_tracked_worktree_changes() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("worktree");
    fs::write(root.join(".git/info/exclude"), "secret\n").unwrap();
    prepare(root, &dest, None, None, None).unwrap();
    fs::write(dest.join("secret"), "ignored but valuable").unwrap();
    assert!(cleanup(root, &dest).is_err());
    assert!(dest.join("secret").exists());
    fs::remove_file(dest.join("secret")).unwrap();
    fs::write(dest.join("base"), "changed").unwrap();
    assert!(cleanup(root, &dest).is_err());
    assert_eq!(fs::read_to_string(dest.join("base")).unwrap(), "changed");
    fs::write(dest.join("base"), "base\n").unwrap();
    cleanup(root, &dest).unwrap();
    assert!(cleanup(root, root).is_err());
}

#[test]
fn failed_pr_sha_verification_removes_new_linked_worktree() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("worktree");
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    let expected = "a".repeat(40);
    let value =
        serde_json::json!({"headRefOid": expected, "url": "https://github.com/owner/repo/pull/42"});
    let result = prepare_with_gh(
        root,
        &dest,
        None,
        Some(42),
        Some(&expected),
        |command, _| {
            let args: Vec<_> = command.get_args().collect();
            assert!(args.contains(&OsStr::new("github.com/owner/repo")));
            if args.contains(&OsStr::new("view")) {
                return Ok(value.to_string().into_bytes());
            }
            assert_eq!(command.get_current_dir(), Some(dest.as_path()));
            assert!(args.contains(&OsStr::new("--detach")));
            Ok(Vec::new())
        },
    );
    assert!(result.unwrap_err().to_string().contains("different commit"));
    assert!(!dest.exists());
    assert_eq!(
        git(root, &["worktree", "list", "--porcelain"])
            .matches("worktree ")
            .count(),
        1
    );
}

#[test]
fn refuses_local_credential_commands_before_any_gh_call() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("worktree");
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    git(
        root,
        &[
            "config",
            "credential.https://github.com/owner/repo.helper",
            "!/bin/false",
        ],
    );
    assert!(
        prepare_with_gh(root, &dest, None, Some(42), None, |_, _| panic!(
            "unexpected network attempt"
        ))
        .is_err()
    );
    assert!(!dest.exists());
}

#[test]
fn pr_tip_metadata_for_another_repo_never_creates_a_worktree() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("worktree");
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    let mut calls = 0;
    let result = prepare_with_gh(root, &dest, None, Some(42), None, |_, _| {
        calls += 1;
        Ok(serde_json::json!({"headRefOid": "a".repeat(40), "url": "https://github.com/other/repo/pull/42"}).to_string().into_bytes())
    });
    assert!(result.is_err());
    assert_eq!(calls, 1);
    assert!(!dest.exists());
}

#[test]
fn mocked_gh_pr_checkout_returns_verified_head_of_real_worktree() {
    let dir = repo();
    let root = dir.path();
    let target = tempfile::tempdir().unwrap();
    let dest = target.path().join("worktree");
    git(
        root,
        &["remote", "add", "origin", "git@github.com:owner/repo.git"],
    );
    let previous = git(root, &["rev-parse", "HEAD"]);
    git(root, &["commit", "--allow-empty", "-m", "PR tip"]);
    let expected = git(root, &["rev-parse", "HEAD"]);
    git(root, &["reset", "--hard", &previous]);
    let mut calls = 0;
    let actual = prepare_with_gh(root, &dest, None, Some(42), None, |command, _| {
        calls += 1;
        if calls == 1 {
            assert!(command.get_args().any(|arg| arg == "view"));
            return Ok(serde_json::json!({"headRefOid": expected, "url": "https://github.com/owner/repo/pull/42"}).to_string().into_bytes());
        }
        assert!(command.get_args().any(|arg| arg == "checkout"));
        assert_eq!(command.get_current_dir(), Some(dest.as_path()));
        git(&dest, &["checkout", "--detach", &expected]);
        Ok(Vec::new())
    }).unwrap();
    assert_eq!(calls, 2);
    assert_eq!(actual, expected);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), previous);
    cleanup(root, &dest).unwrap();
}
