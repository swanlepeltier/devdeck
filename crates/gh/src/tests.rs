// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use serde_json::json;

#[test]
fn mocked_gh_pr_json_normalizes_exact_shape() {
    let oid = "a".repeat(40);
    let mock = json!([{
        "number": 12, "title": "Review me", "author": {"login": "copilot-swe-agent[bot]", "is_bot": true},
        "statusCheckRollup": [{"status": "COMPLETED", "conclusion": "SUCCESS"}, {"state": "PENDING"}],
        "reviewDecision": "REVIEW_REQUIRED", "mergeable": "MERGEABLE", "headRefOid": oid,
        "headRefName": "copilot/task", "url": "https://github.com/owner/repo/pull/12"
    }]);
    assert_eq!(
        normalize_prs(&mock.to_string(), "owner/repo").unwrap(),
        json!([{
            "number": 12, "title": "Review me", "author": "copilot-swe-agent[bot]", "agent": true,
            "ci": "pending", "review": "REVIEW_REQUIRED", "mergeable": "MERGEABLE", "sha": oid,
            "branch": "copilot/task", "url": "https://github.com/owner/repo/pull/12"
        }])
    );
}

#[test]
fn human_push_with_agent_branch_is_marked() {
    let mock = json!([{"number":1,"title":"Task","author":{"login":"user"},"headRefName":"codex/task","headRefOid":"b".repeat(40),"url":"https://github.com/owner/repo/pull/1","mergeable":"UNKNOWN"}]);
    assert_eq!(
        normalize_prs(&mock.to_string(), "owner/repo").unwrap()[0]["agent"],
        true
    );
}

#[test]
fn mocked_gh_repos_output_has_only_validated_slugs() {
    let result = list_repos_with(|command, _| {
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            ["repo", "list", "--limit", "1000", "--json", "nameWithOwner"]
        );
        Ok(br#"[{"nameWithOwner":"owner/repo"},{"nameWithOwner":"second/.github"}]"#.to_vec())
    });
    assert_eq!(result.unwrap(), json!(["owner/repo", "second/.github"]));
    let result = list_repos_with(|_, _| Ok(br#"[{"nameWithOwner":"owner/../bad"}]"#.to_vec()));
    assert!(result.is_err());
}

#[test]
fn review_compares_only_the_exact_pr_commit_ids() {
    let base = "b".repeat(40);
    let sha = "a".repeat(40);
    let patch = "diff --git a/file b/file\n--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n";
    let mut calls = 0;
    let result = review_with("owner/repo", 2, &sha, |command, _| {
        let args: Vec<_> = command.get_args().collect();
        calls += 1;
        if calls == 1 {
            assert_eq!(args, ["api", "--hostname", "github.com", "repos/owner/repo/pulls/2", "--jq", "{baseRefOid:.base.sha,headRefOid:.head.sha,url:.html_url}"]);
            return Ok(json!({"baseRefOid": base, "headRefOid": sha, "url": "https://github.com/owner/repo/pull/2"}).to_string().into_bytes());
        }
        assert_eq!(args, ["api", "--hostname", "github.com", "--method", "GET", "-H", "Accept: application/vnd.github.diff", &format!("repos/owner/repo/compare/{base}...{sha}")]);
        Ok(patch.as_bytes().to_vec())
    }).unwrap();
    assert_eq!(calls, 2);
    assert_eq!(result.base, base);
    assert_eq!(result.sha, sha);
    assert_eq!(result.patch, patch);
}

#[test]
fn review_never_compares_unvalidated_pr_commit_ids() {
    let base = "b".repeat(40);
    let sha = "a".repeat(40);
    for (n, requested) in [(0, sha.as_str()), (2, &sha[..7]), (2, &"!".repeat(40))] {
        assert!(
            review_with("owner/repo", n, requested, |_, _| panic!(
                "unexpected request"
            ))
            .is_err()
        );
    }
    for metadata in [
        json!({"baseRefOid": base, "headRefOid": "c".repeat(40), "url": "https://github.com/owner/repo/pull/2"}),
        json!({"baseRefOid": "main", "headRefOid": sha, "url": "https://github.com/owner/repo/pull/2"}),
        json!({"headRefOid": sha, "url": "https://github.com/owner/repo/pull/2"}),
        json!({"baseRefOid": base, "headRefOid": sha, "url": "https://github.com/other/repo/pull/2"}),
    ] {
        let mut calls = 0;
        assert!(
            review_with("owner/repo", 2, &sha, |_, _| {
                calls += 1;
                Ok(metadata.to_string().into_bytes())
            })
            .is_err()
        );
        assert_eq!(calls, 1);
    }
}

#[test]
fn review_rejects_invalid_compare_output() {
    let sha = "a".repeat(40);
    let meta = json!({"baseRefOid": "b".repeat(40), "headRefOid": sha, "url": "https://github.com/owner/repo/pull/2"}).to_string().into_bytes();
    for patch in [
        b"".as_slice(),
        b"\n\t",
        b"{}",
        b"diff --git a/file b/file\n",
        b"\xff",
    ] {
        let mut calls = 0;
        assert!(
            review_with("owner/repo", 2, &sha, |_, _| {
                calls += 1;
                Ok(if calls == 1 {
                    meta.clone()
                } else {
                    patch.to_vec()
                })
            })
            .is_err()
        );
        assert_eq!(calls, 2);
    }
}

#[test]
fn mocked_merge_only_requests_immediate_merge_at_exact_sha() {
    let oid = "a".repeat(40);
    let result = merge_with("owner/repo", 2, &oid, "squash", |command, _| {
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "api",
                "--hostname",
                "github.com",
                "--method",
                "PUT",
                "repos/owner/repo/pulls/2/merge",
                "-f",
                &format!("sha={oid}"),
                "-f",
                "merge_method=squash"
            ]
        );
        Ok(br#"{"merged":true}"#.to_vec())
    });
    assert!(result.is_ok());
    assert!(
        merge_with("owner/repo", 2, &oid, "--admin", |_, _| panic!(
            "unexpected command"
        ))
        .is_err()
    );
    assert!(
        merge_with("owner/repo", 2, &oid[..7], "rebase", |_, _| panic!(
            "unexpected command"
        ))
        .is_err()
    );
    assert!(
        merge_with("owner/repo", 2, &oid, "merge", |_, _| Ok(
            br#"{"merged":false,"message":"untrusted"}"#.to_vec()
        ))
        .is_err()
    );
}

#[test]
fn mocked_clone_scopes_destination_with_no_hooks_or_submodules() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("with spaces");
    clone_with("owner/repo", &dest, |command, _| {
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                "repo",
                "clone",
                "https://github.com/owner/repo.git",
                dest.to_str().unwrap(),
                "--",
                "--no-recurse-submodules",
                "--template=",
                "--origin=origin"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(_, value)| value == Some(std::ffi::OsStr::new("core.hooksPath")))
        );
        Ok(Vec::new())
    })
    .unwrap();
    assert!(clone_with("owner/repo", tmp.path(), |_, _| panic!("unexpected clone")).is_err());
    assert!(clone_with("owner/repo.wiki", &dest, |_, _| panic!("unexpected clone")).is_err());
}

#[test]
fn remote_validation_rejects_hosts_options_and_path_tricks() {
    for url in [
        "https://github.com/owner/repo.git",
        "git@github.com:owner/repo.git",
        "ssh://git@github.com/owner/repo",
    ] {
        assert_eq!(remote_slug(url).unwrap(), "owner/repo");
    }
    for url in [
        "https://github.com.evil.invalid/owner/repo.git",
        "https://token@github.com/owner/repo.git",
        "ext::ignored",
        "https://github.com/owner/repo?secret",
        "https://github.com/owner/..",
        "https://github.com/--owner/repo",
        "https://github.com/owner/%2F",
    ] {
        assert!(remote_slug(url).is_err());
    }
}

#[test]
fn excessive_child_stdout_is_rejected_without_returning_it() {
    let error =
        process::run(Command::new("yes"), "test command", Duration::from_secs(3)).unwrap_err();
    assert_eq!(error.to_string(), "test command exceeded its output limit");
}

#[test]
fn stalled_child_is_terminated_at_its_deadline() {
    let mut command = Command::new("sleep");
    command.arg("60");
    let error = process::run(command, "test command", Duration::from_millis(50)).unwrap_err();
    assert_eq!(
        error.to_string(),
        "test command did not complete within the time limit"
    );
}
