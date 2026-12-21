// SPDX-License-Identifier: AGPL-3.0-only
use crate::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::process::Command;
use walkdir::WalkDir;

pub fn digest(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Workspace {
    pub roots: Vec<PathBuf>,
    pub layout: Value,
    #[serde(skip)]
    known: BTreeMap<String, PathBuf>,
}
impl Workspace {
    pub fn resolve(&self, id: &str) -> Result<PathBuf> {
        let path = self
            .known
            .get(id)
            .context("Unknown project. Refresh the workspace.")?;
        ensure!(
            path.canonicalize()? == *path
                && self.roots.iter().any(|root| path.starts_with(root))
                && repo(path),
            "Project moved or no longer available"
        );
        Ok(path.clone())
    }
    pub fn scan(&mut self) -> Vec<Value> {
        self.known.clear();
        let mut projects = vec![];
        for root in &self.roots {
            if root.canonicalize().as_ref().ok() != Some(root) {
                continue;
            }
            let mut dirs = WalkDir::new(root)
                .max_depth(6)
                .follow_links(false)
                .into_iter();
            while let Some(Ok(d)) = dirs.find(|e| e.is_ok()) {
                if !d.file_type().is_dir() {
                    continue;
                }
                let path = d.path();
                let name = d.file_name().to_string_lossy();
                if d.depth() > 0
                    && (name.starts_with('.')
                        || matches!(
                            &*name,
                            "node_modules" | "target" | "dist" | "vendor" | "venv" | "__pycache__"
                        ))
                {
                    dirs.skip_current_dir();
                    continue;
                }
                if path.to_str().is_none() || !repo(path) {
                    continue;
                }
                dirs.skip_current_dir();
                let key = digest(path.as_os_str().as_encoded_bytes());
                if self.known.insert(key.clone(), path.to_path_buf()).is_some() {
                    continue;
                }
                let mut p = json!({"name":name,"key":key,"path":path,"root":root,"stack":[],"tags":[],"links":[],"subprojects":[],"commands":{},"env_files":[]});
                match devdeck_core::inspect(path) {
                    Ok(Value::Object(meta)) => {
                        for k in [
                            "id",
                            "name",
                            "description",
                            "stack",
                            "tags",
                            "commands",
                            "links",
                            "subprojects",
                            "env_files",
                        ] {
                            if let Some(value) = meta.get(k).filter(|v| !v.is_null()) {
                                p[k] = value.clone()
                            }
                        }
                    }
                    Ok(_) => p["issue"] = json!("Invalid project metadata"),
                    Err(e) => p["issue"] = json!(e.to_string()),
                }
                p["manifest"] = json!(path.join(".devdeck.yml").is_file());
                p["git"] = status(path);
                projects.push(p);
            }
        }
        projects.sort_by_key(|v| v["name"].to_string());
        projects
    }
}
fn repo(root: &Path) -> bool {
    root.join(".git")
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() || m.is_file())
        && Command::new("git")
            .args(["--no-optional-locks", "-C"])
            .arg(root)
            .args(["rev-parse", "--show-toplevel"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .is_ok_and(|out| {
                out.status.success()
                    && out.stdout.strip_suffix(b"\n") == Some(root.as_os_str().as_encoded_bytes())
            })
}
pub fn status(path: &Path) -> Value {
    let out = Command::new("git")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "status",
            "--porcelain=v2",
            "--branch",
            "--ignore-submodules=all",
            "-unormal",
        ])
        .current_dir(path)
        .output();
    let Ok(out) = out else {
        return json!({"branch":"Git unavailable"});
    };
    if !out.status.success() {
        return json!({"branch":"Unavailable"});
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut branch = "Detached";
    let (mut ahead, mut behind) = (0u64, 0u64);
    let mut dirty = false;
    let mut sha = "";
    for line in text.lines() {
        if let Some(s) = line.strip_prefix("# branch.head ") {
            branch = s;
        } else if let Some(s) = line.strip_prefix("# branch.oid ") {
            sha = s;
        } else if let Some(s) = line.strip_prefix("# branch.ab +") {
            if let Some((a, b)) = s.split_once(" -") {
                ahead = a.parse().unwrap_or(0);
                behind = b.parse().unwrap_or(0);
            }
        } else if !line.starts_with('#') {
            dirty = true
        }
    }
    json!({"branch":branch,"dirty":dirty,"ahead":ahead,"behind":behind,"sha":sha})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init(path: &Path) {
        assert!(
            Command::new("git")
                .arg("init")
                .arg("-q")
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn stale_git_markers_do_not_hide_nested_repositories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let container = root.join("container");
        std::fs::create_dir(&container).unwrap();
        std::fs::write(container.join(".git"), "gitdir: missing\n").unwrap();
        let nested = container.join("nested");
        init(&nested);
        let mut workspace = Workspace {
            roots: vec![root],
            ..Workspace::default()
        };

        let projects = workspace.scan();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0]["path"], json!(nested));
        assert_eq!(
            workspace
                .resolve(projects[0]["key"].as_str().unwrap())
                .unwrap(),
            nested
        );
    }

    #[test]
    fn resolve_rejects_git_marker_redirected_to_a_different_worktree_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let repo_path = root.join("repo");
        init(&repo_path);
        let mut workspace = Workspace {
            roots: vec![root],
            ..Workspace::default()
        };
        let projects = workspace.scan();
        let key = projects[0]["key"].as_str().unwrap();
        assert!(workspace.resolve(key).is_ok());
        assert!(
            Command::new("git")
                .current_dir(&repo_path)
                .args(["config", "core.worktree", "../.."])
                .status()
                .unwrap()
                .success()
        );

        assert!(workspace.resolve(key).is_err());
    }
}
