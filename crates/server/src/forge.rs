// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use devdeck_gh as gh;
use devdeck_git as git;
// Do not display tracked dotenv content, including the deleted side of a rename.
pub fn visible_diff(raw: &str) -> String {
    let mut visible = String::new();
    let mut hide = true;
    for line in raw.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            hide = line.contains(".env");
            if hide {
                visible.push_str("diff --git [environment file hidden]\n");
            }
        }
        if !hide {
            visible.push_str(line);
        }
    }
    visible
}
pub fn dispatch(state: &StateData, op: &str, v: &Value) -> Result<Value> {
    let workspace = state
        .ws
        .lock()
        .map_err(|_| anyhow::anyhow!("Workspace unavailable"))?;
    match op {
        "github" => {
            drop(workspace);
            return Ok(json!(gh::available()));
        }
        "repos" => {
            drop(workspace);
            return gh::repos();
        }
        "clone" => {
            let slug = field(v, "slug")?;
            let name = slug.split_once('/').context("Choose a repository")?.1;
            ensure!(
                !name.starts_with('.')
                    && !name.is_empty()
                    && name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
                "Invalid repository name"
            );
            let root = workspace
                .roots
                .iter()
                .find(|r| Some(r.to_str().unwrap_or_default()) == v["root"].as_str())
                .context("Choose a known root")?;
            ensure!(root.canonicalize()? == *root, "Root moved");
            let dest = root.join(name);
            ensure!(dest.symlink_metadata().is_err(), "Destination exists");
            drop(workspace);
            gh::clone_repo(slug, &dest)?;
            return Ok(json!({}));
        }
        _ => {}
    }
    let path = workspace.resolve(field(v, "key")?)?;
    drop(workspace);
    let number = || {
        v["number"]
            .as_u64()
            .filter(|&n| n > 0)
            .context("Invalid PR number")
    };
    match op {
        "prs" => gh::prs(&path),
        "branches" => git::branches(&path),
        "diff" => {
            let (base, sha, patch) = if let Some(branch) = v["branch"].as_str() {
                let review = git::review(&path, branch)?;
                (review.base, review.sha, review.patch)
            } else {
                let review = gh::review(&path, number()?, field(v, "sha")?)?;
                (review.base, review.sha, review.patch)
            };
            Ok(json!({"base":base,"sha":sha,"patch":visible_diff(&patch)}))
        }
        "merge" => {
            gh::merge(&path, number()?, field(v, "sha")?, field(v, "method")?)?;
            Ok(json!({}))
        }
        "close" => {
            gh::close(&path, number()?)?;
            Ok(json!({}))
        }
        _ => bail!("Unknown forge operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_review_returns_commit_ids_with_the_filtered_patch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(&root)
                .args([
                    "-c",
                    "user.name=Test",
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
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout)
                .unwrap()
                .trim_end()
                .to_owned()
        };
        git(&["init", "-b", "main"]);
        git(&["commit", "--allow-empty", "-m", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["switch", "-c", "topic"]);
        fs::write(root.join(".env"), "TEST=canary\n").unwrap();
        fs::write(root.join("file"), "visible\n").unwrap();
        git(&["add", "-f", ".env", "file"]);
        git(&["commit", "-m", "topic"]);
        let sha = git(&["rev-parse", "HEAD"]);
        git(&["switch", "main"]);

        let state = StateData::new(root.clone(), 7340, "test".into()).unwrap();
        let projects = {
            let mut workspace = state.ws.lock().unwrap();
            workspace.roots = vec![root];
            workspace.scan()
        };
        let response = dispatch(
            &state,
            "diff",
            &json!({"key": projects[0]["key"], "branch": "topic"}),
        )
        .unwrap();
        assert_eq!(response["base"], base);
        assert_eq!(response["sha"], sha);
        let patch = response["patch"].as_str().unwrap();
        assert!(patch.contains("+visible"));
        assert!(patch.contains("[environment file hidden]"));
        assert!(!patch.contains("canary"));
    }
}
