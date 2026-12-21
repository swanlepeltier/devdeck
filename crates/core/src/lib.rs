// SPDX-License-Identifier: AGPL-3.0-only

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

mod detect;
mod fs_guard;
mod manifest;

use fs_guard::{Dir, MANIFEST_LIMIT};
use manifest::Manifest;

const MANIFEST: &str = ".devdeck.yml";

/// Inspect a repository without writing files or running any project commands.
pub fn inspect(root: &Path) -> Result<Value> {
    let directory = Dir::open(root)?;
    let text = directory
        .read(MANIFEST, MANIFEST_LIMIT)
        .map_err(|error| anyhow::anyhow!("cannot read {MANIFEST}: {error:#}"))?;
    let mut manifest = match text {
        Some(text) => {
            let manifest = Manifest::parse(&text)?;
            manifest
                .validate(&directory)
                .map_err(|error| anyhow::anyhow!("invalid {MANIFEST}: {error:#}"))?;
            manifest
        }
        None => defaults(&directory),
    };
    manifest.stack = detect::stack(&directory, None).display(&manifest.stack);
    for project in &mut manifest.subprojects {
        let base = directory
            .subdir(&project.path)
            .context("subproject path changed during inspection")?;
        project.stack =
            detect::stack(&base, Some((&directory, &project.path))).display(&project.stack);
    }
    Ok(serde_json::to_value(manifest)?)
}

/// Create a starter manifest without replacing any existing directory entry.
pub fn generate(root: &Path) -> Result<()> {
    let directory = Dir::open(root)?;
    ensure!(
        !directory.child(MANIFEST).symlink_metadata().is_ok(),
        "{MANIFEST} already exists"
    );
    let manifest = defaults(&directory);
    let yaml =
        serde_yaml_ng::to_string(&manifest).context("could not serialize starter manifest")?;
    let header = "# SPDX-License-Identifier: AGPL-3.0-only\n";
    ensure!(
        (yaml.len() + header.len()) as u64 <= MANIFEST_LIMIT,
        "starter manifest exceeds size limit"
    );
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.child(MANIFEST))
        .context("could not exclusively create .devdeck.yml")?;
    file.write_all(format!("{header}{yaml}").as_bytes())
        .context("could not write .devdeck.yml")?;
    Ok(())
}

fn defaults(directory: &Dir) -> Manifest {
    let name = directory.name().unwrap_or_default();
    let name = name.trim();
    let name = if name.is_empty() || name.chars().any(char::is_control) {
        "Project"
    } else {
        name
    };
    let id = name
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    Manifest {
        version: 1,
        id: if id.is_empty() { "project".into() } else { id },
        name: name.into(),
        env_files: detect::env_files(directory),
        ..Manifest::default()
    }
}

#[cfg(test)]
mod tests;
