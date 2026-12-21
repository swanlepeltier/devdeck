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
            let diff = if let Some(branch) = v["branch"].as_str() {
                git::diff(&path, branch)?
            } else {
                let n = number()?;
                let patch = gh::diff(&path, n)?;
                let prs = gh::prs(&path)?;
                ensure!(
                    prs.as_array().is_some_and(|list| list
                        .iter()
                        .any(|pr| pr["number"] == n && pr["sha"] == v["sha"])),
                    "PR changed. Refresh and review again."
                );
                patch
            };
            Ok(json!(visible_diff(&diff)))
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
