// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use workspace::digest;
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Registry {
    trees: BTreeMap<String, Value>,
    trusted: BTreeMap<String, String>,
    tested: BTreeMap<String, String>,
    #[serde(skip)]
    jobs: BTreeMap<u64, String>,
}
#[derive(Default)]
pub struct Runtime {
    pub manager: devdeck_runner::Manager,
    registry: Mutex<Registry>,
}
impl Runtime {
    pub fn load(home: &Path) -> Result<Self> {
        let mut result = Self::default();
        let file = home.join("runtime.json");
        if file.try_exists()? {
            result.registry = Mutex::new(serde_json::from_slice(&fs::read(file)?)?)
        }
        Ok(result)
    }
}
fn save(s: &StateData, registry: &Registry) -> Result<()> {
    atomic(
        &s.home.join("runtime.json"),
        &serde_json::to_vec_pretty(registry)?,
    )
}
fn folder(root: &Path, sub: &str) -> Result<PathBuf> {
    let p = root.join(sub);
    let canonical = p.canonicalize().context("Working directory not found")?;
    ensure!(
        canonical.starts_with(root) && canonical == p && canonical.is_dir(),
        "Directory escapes project or includes a symlink"
    );
    Ok(canonical)
}
fn oid(path: &Path) -> Result<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(path)
        .output()?;
    ensure!(out.status.success(), "Commit required to run commands");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
fn manifest(root: &Path) -> Result<(Value, String, String)> {
    let file = root.join(".devdeck.yml");
    let meta = file
        .symlink_metadata()
        .context("Generate a manifest before running commands")?;
    ensure!(
        meta.is_file() && meta.len() < 1024 * 1024,
        "Invalid manifest"
    );
    let bytes = fs::read(&file)?;
    let data = devdeck_core::inspect(root)?;
    ensure!(bytes == fs::read(file)?, "Manifest changed during review");
    let revision = oid(root)?;
    let fingerprint = digest([bytes.as_slice(), revision.as_bytes()].concat());
    Ok((data, fingerprint, revision))
}
fn running(manager: &devdeck_runner::Manager) -> BTreeSet<u64> {
    manager
        .list()
        .as_array()
        .into_iter()
        .flatten()
        .filter(|j| j["running"] == true)
        .filter_map(|j| j["id"].as_u64())
        .collect()
}
pub fn dispatch(s: &StateData, op: &str, v: &Value) -> Result<Value> {
    let rt = &s.runtime;
    if op == "stop" {
        rt.manager
            .stop(v["id"].as_u64().context("Missing process")?)?;
        return Ok(json!({}));
    }
    if op == "stopAll" {
        for id in running(&rt.manager) {
            rt.manager.stop(id)?
        }
        return Ok(json!({}));
    }
    let mut reg = rt
        .registry
        .lock()
        .map_err(|_| anyhow::anyhow!("Registry unavailable"))?;
    if op == "runtime" {
        return Ok(json!({"trees":reg.trees,"tested":reg.tested,"jobs":rt.manager.list()}));
    }
    let key = field(v, "key")?;
    let root =
        s.ws.lock()
            .map_err(|_| anyhow::anyhow!("Workspace unavailable"))?
            .resolve(key)?;
    let base = s.home.join("worktrees");
    fs::create_dir_all(&base)?;
    ensure!(base.canonicalize()? == base, "Invalid worktree directory");
    if op == "prepare" {
        let id = random()?;
        let dest = base.join(&id);
        let pr = v["number"].as_u64();
        let branch = v["branch"].as_str();
        ensure!(pr.is_some() != branch.is_some(), "Select a PR or branch");
        ensure!(
            pr.is_none() || !env::var("DEVDECK_OFFLINE").is_ok_and(|s| s == "1"),
            "Offline mode is enabled"
        );
        let expected = field(v, "sha").context("Review this revision before testing")?;
        let sha = devdeck_git::prepare(&root, &dest, branch, pr, Some(expected))?;
        let tree = json!({"id":id,"key":key,"path":dest,"branch":branch,"number":pr,"sha":sha});
        reg.trees.insert(id.clone(), tree.clone());
        if let Err(error) = save(s, &reg) {
            devdeck_git::cleanup(&root, &dest).context(
                "Registry save failed and cleanup was refused. Inspect Worktrees before retrying.",
            )?;
            reg.trees.remove(&id);
            return Err(error.context("Registry save failed. New worktree removed."));
        }
        return Ok(tree);
    }
    let tree = v["tree"].as_str().unwrap_or("");
    let mut path = root.clone();
    if !tree.is_empty() {
        let meta = reg.trees.get(tree).context("Unknown worktree")?;
        ensure!(meta["key"] == key, "Wrong project");
        path = folder(&base, tree)?;
        if op == "cleanup" {
            let active = running(&rt.manager);
            ensure!(
                !reg.jobs
                    .iter()
                    .any(|(id, t)| t == tree && active.contains(id)),
                "Stop this worktree's processes first"
            );
            devdeck_git::cleanup(&root, &path)?;
            reg.trees.remove(tree);
            save(s, &reg)?;
            return Ok(json!({}));
        }
        ensure!(
            oid(&path)? == meta["sha"],
            "Worktree changed. Prepare it again."
        );
    }
    ensure!(matches!(op, "plan" | "start"), "Invalid process action");
    let (data, hash, revision) = manifest(&path)?;
    let sub = v["sub"].as_str().unwrap_or("");
    let target = if sub.is_empty() {
        &data
    } else {
        data["subprojects"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["id"] == sub))
            .context("Unknown subproject")?
    };
    let cwd = if sub.is_empty() {
        path.clone()
    } else {
        folder(&path, field(target, "path")?)?
    };
    let name = field(v, "name")?;
    let cmd = &target["commands"][name];
    let exec = cmd["exec"]
        .as_str()
        .context("No such command in this revision's manifest")?;
    let dir = folder(&cwd, cmd["cwd"].as_str().unwrap_or("."))?;
    let env_id = v["env"].as_str().unwrap_or("");
    let env_path = if env_id.is_empty() {
        None
    } else {
        ensure!(tree.is_empty(), "No environment sharing with worktrees");
        Some(secrets::resolve(&data, env_id)?)
    };
    let fingerprint = digest(serde_json::to_vec(&json!([
        key, tree, hash, sub, cmd, dir, env_id
    ]))?);
    let trusted = tree.is_empty()
        && reg.trusted.get(key) == Some(&hash)
        && workspace::status(&path)["dirty"] == false;
    if op == "plan" {
        return Ok(
            json!({"exec":exec,"cwd":dir,"revision":revision,"fingerprint":fingerprint,"trusted":trusted,"commands":target["commands"],"env":env_path}),
        );
    }
    ensure!(
        v["fingerprint"] == fingerprint && (trusted || v["approved"] == true),
        "Approval required. Review the current revision again."
    );
    let vars = if let Some(file) = env_path {
        devdeck_env::load(&path, &file)
            .map_err(|_| anyhow::anyhow!("Cannot safely read the selected environment file"))?
    } else {
        BTreeMap::new()
    };
    let label = format!("{} / {name}", field(target, "name")?);
    let previous = reg.clone();
    let id = rt.manager.start(&label, &dir, exec, vars)?;
    if tree.is_empty() && v["remember"] == true {
        reg.trusted.insert(key.into(), hash);
    }
    if let Some(meta) = reg.trees.get(tree).cloned()
        && let Some(n) = meta["number"].as_u64()
    {
        reg.tested
            .insert(format!("{key}:{n}"), field(&meta, "sha")?.to_string());
    }
    reg.jobs.insert(id, tree.into());
    if let Err(error) = save(s, &reg) {
        // Never discard the live association, even if both persistence and stop fail.
        // Cleanup consults the manager's running set before removing a tree.
        reg.trusted = previous.trusted;
        reg.tested = previous.tested;
        rt.manager
            .stop(id)
            .context("Registry write failed. Check Processes before retrying.")?;
        return Err(error.context("Registry write failed. The command started and was stopped; check for side effects before retrying."));
    }
    Ok(json!({"id":id}))
}
