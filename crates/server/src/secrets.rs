// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
pub fn resolve(data: &Value, id: &str) -> Result<String> {
    ensure!(!id.is_empty(), "Select a declared environment file");
    let entry = data["env_files"]
        .as_array()
        .and_then(|list| list.iter().find(|x| x["id"] == id))
        .context("Environment file is not declared")?;
    Ok(field(entry, "path")?.to_string())
}
pub fn dispatch(s: &StateData, op: &str, v: &Value) -> Result<Value> {
    let root =
        s.ws.lock()
            .map_err(|_| anyhow::anyhow!("Workspace unavailable"))?
            .resolve(field(v, "key")?)?;
    let data = devdeck_core::inspect(&root)?;
    let file = resolve(&data, field(v, "env")?)?;
    let readonly = env::var("DEVDECK_READ_ONLY").is_ok_and(|v| v == "1");
    match op {
        "keys" => {
            let mut entries = devdeck_env::keys(&root, &file)?;
            entries["readonly"] = json!(readonly);
            Ok(entries)
        }
        "reveal" => {
            let value = devdeck_env::reveal(&root, &file, field(v, "variable")?)
                .map_err(|_| anyhow::anyhow!("Cannot reveal this key"))?;
            Ok(json!({"value":value}))
        }
        "set" => {
            ensure!(!readonly, "Environment editing is disabled");
            let keys = devdeck_env::keys(&root, &file)?;
            ensure!(
                keys["tracked"] == false && keys["ignored"] == true,
                "Untrack this file and add it to .gitignore before editing"
            );
            devdeck_env::set(&root, &file, field(v, "variable")?, field(v, "value")?).map_err(
                |_| anyhow::anyhow!("Could not safely update the file. Check key and file format."),
            )?;
            Ok(json!({}))
        }
        _ => bail!("Invalid environment action"),
    }
}
