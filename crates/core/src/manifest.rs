// SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use schemars::{JsonSchema, Schema, json_schema};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value as Yaml;

use crate::detect::declared_version;
use crate::fs_guard::{Dir, env_filename, safe_relative};

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "DevDeck manifest", extend("$comment" = "SPDX-License-Identifier: AGPL-3.0-only"))]
pub(crate) struct Manifest {
    #[schemars(schema_with = "version_schema")]
    pub version: u32,
    #[schemars(schema_with = "name_schema")]
    pub id: String,
    #[schemars(schema_with = "name_schema")]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    #[schemars(inner(regex(pattern = r"\S")))]
    pub tags: Vec<String>,
    #[serde(default)]
    #[schemars(schema_with = "stack_schema")]
    pub stack: Vec<String>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    #[schemars(extend("propertyNames" = {"pattern": r"\S"}))]
    pub commands: BTreeMap<String, Command>,
    #[serde(default)]
    pub env_files: Vec<EnvFile>,
    #[serde(default)]
    pub subprojects: Vec<Subproject>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Link {
    #[schemars(schema_with = "name_schema")]
    project: String,
    #[serde(rename = "type")]
    #[schemars(schema_with = "name_schema")]
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "name_schema")]
    label: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Command {
    #[schemars(regex(pattern = r"\S"))]
    exec: String,
    /// Relative to the project that declares this command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "cwd_schema")]
    cwd: Option<String>,
    /// References an ID in the root env_files collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "name_schema")]
    env_file: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EnvFile {
    #[schemars(schema_with = "name_schema")]
    pub id: String,
    #[schemars(schema_with = "env_path_schema")]
    pub path: String,
    #[schemars(schema_with = "name_schema")]
    pub label: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subproject {
    #[schemars(schema_with = "name_schema")]
    id: String,
    #[schemars(schema_with = "name_schema")]
    name: String,
    #[schemars(schema_with = "path_schema")]
    pub path: String,
    #[serde(default)]
    #[schemars(schema_with = "stack_schema")]
    pub stack: Vec<String>,
    #[serde(default)]
    #[schemars(extend("propertyNames" = {"pattern": r"\S"}))]
    commands: BTreeMap<String, Command>,
    #[serde(default)]
    links: Vec<Link>,
}

fn version_schema(_: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"type": "integer", "const": 1})
}

fn name_schema(_: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"type": "string", "pattern": r"\S", "not": {"pattern": r"[\x00-\x1f\x7f-\x9f]"}})
}

const PATH_PATTERN: &str = r"^(?:(?!\.{1,2}(?:/|$))[^/:\\\x00-\x1f\x7f-\x9f]+/)*(?!\.{1,2}$)[^/:\\\x00-\x1f\x7f-\x9f]+(?![\s\S])";

fn path_schema(_: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"type": "string", "pattern": PATH_PATTERN})
}

fn cwd_schema(generator: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"anyOf": [{"const": "."}, path_schema(generator)]})
}

fn env_path_schema(generator: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"allOf": [path_schema(generator), {"pattern": r"(?:^|/)\.env(?:\.[^/]+)?$"}]})
}

fn stack_schema(generator: &mut schemars::SchemaGenerator) -> Schema {
    json_schema!({"type": "array", "items": {"allOf": [name_schema(generator), {"not": {"pattern": r"\s+[vV]?[0-9]+(?:\.[0-9]+)*(?:[-+][0-9A-Za-z.+-]+)?\s*$"}}]}})
}

impl Manifest {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        // The intermediate YAML mapping rejects duplicate keys, including command keys.
        let value: Yaml = serde_yaml_ng::from_str(text).map_err(yaml_error)?;
        ensure!(value.is_mapping(), ".devdeck.yml must contain a mapping");
        validate_yaml_value(&value)?;
        // Deserialize from Value to reject YAML's scalar-to-string coercions.
        serde_yaml_ng::from_value(value).map_err(|error| {
            // A direct deserialize may provide a source location for the same failure.
            yaml_error(serde_yaml_ng::from_str::<Self>(text).err().unwrap_or(error))
        })
    }

    pub(crate) fn validate(&self, root: &Dir) -> Result<()> {
        ensure!(self.version == 1, "version must be 1");
        nonblank(&self.id).context("id")?;
        nonblank(&self.name).context("name")?;
        ensure!(
            !self
                .description
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t')),
            "description contains a control character"
        );
        validate_list(&self.tags).context("tags")?;
        validate_stack(&self.stack).context("stack")?;
        validate_links(&self.links).context("links")?;

        let mut env_ids = BTreeSet::new();
        let mut env_paths = BTreeSet::new();
        for (index, env) in self.env_files.iter().enumerate() {
            (|| {
                nonblank(&env.id).context("id")?;
                nonblank(&env.label).context("label")?;
                ensure!(env_ids.insert(env.id.as_str()), "duplicate id");
                ensure!(env_paths.insert(env.path.as_str()), "duplicate path");
                ensure!(
                    safe_relative(&env.path, false),
                    "path must be relative and cannot contain traversal"
                );
                let (parent, name) = env.path.rsplit_once('/').unwrap_or((".", &env.path));
                ensure!(env_filename(name), "path must name a .env or .env.* file");
                // An absent dotenv file is allowed so checked-in manifests can describe local files.
                root.subdir(parent)?.regular(name).context("path")?;
                Ok(())
            })()
            .with_context(|| format!("env_files entry {}", index + 1))?;
        }
        validate_commands(&self.commands, root, &env_ids).context("commands")?;

        let mut sub_ids = BTreeSet::new();
        let mut sub_paths = BTreeSet::new();
        for (index, project) in self.subprojects.iter().enumerate() {
            (|| {
                nonblank(&project.id).context("id")?;
                nonblank(&project.name).context("name")?;
                ensure!(sub_ids.insert(project.id.as_str()), "duplicate id");
                ensure!(sub_paths.insert(project.path.as_str()), "duplicate path");
                ensure!(
                    safe_relative(&project.path, false),
                    "path must be relative and cannot contain traversal"
                );
                let directory = root.subdir(&project.path).context("path")?;
                validate_stack(&project.stack).context("stack")?;
                validate_links(&project.links).context("links")?;
                validate_commands(&project.commands, &directory, &env_ids).context("commands")
            })()
            .with_context(|| format!("subprojects entry {}", index + 1))?;
        }
        Ok(())
    }
}

fn validate_yaml_value(value: &Yaml) -> Result<()> {
    match value {
        Yaml::Null => anyhow::bail!(
            ".devdeck.yml: invalid YAML value: null is not allowed; omit optional fields instead"
        ),
        Yaml::Tagged(_) => {
            anyhow::bail!(".devdeck.yml: invalid YAML value: custom tags are not supported")
        }
        Yaml::Sequence(items) => items.iter().try_for_each(validate_yaml_value),
        Yaml::Mapping(fields) => {
            ensure!(
                fields.keys().all(Yaml::is_string),
                ".devdeck.yml: invalid YAML value: keys must be strings"
            );
            fields.values().try_for_each(validate_yaml_value)
        }
        _ => Ok(()),
    }
}

fn yaml_error(error: serde_yaml_ng::Error) -> anyhow::Error {
    // Serde messages can quote attacker-controlled strings. Only expose a location.
    let reason = if error.to_string().contains("duplicate") {
        "duplicate key or field"
    } else {
        "invalid YAML syntax, field or value type"
    };
    match error.location() {
        Some(location) => anyhow::anyhow!(
            ".devdeck.yml: {reason} at line {}, column {}",
            location.line(),
            location.column()
        ),
        None => anyhow::anyhow!(".devdeck.yml: {reason}"),
    }
}

fn nonblank(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "must be nonempty and cannot contain control characters"
    );
    Ok(())
}

fn validate_list(items: &[String]) -> Result<()> {
    for item in items {
        nonblank(item)?;
    }
    Ok(())
}

fn validate_stack(items: &[String]) -> Result<()> {
    validate_list(items)?;
    ensure!(
        !items.iter().any(|item| declared_version(item)),
        "use technology names only; versions are detected from repository metadata"
    );
    Ok(())
}

fn validate_links(links: &[Link]) -> Result<()> {
    for (index, link) in links.iter().enumerate() {
        (|| -> Result<()> {
            nonblank(&link.project).context("project")?;
            nonblank(&link.kind).context("type")?;
            if let Some(label) = &link.label {
                nonblank(label).context("label")?;
            }
            Ok(())
        })()
        .with_context(|| format!("entry {}", index + 1))?;
    }
    Ok(())
}

fn validate_commands(
    commands: &BTreeMap<String, Command>,
    base: &Dir,
    env_ids: &BTreeSet<&str>,
) -> Result<()> {
    for (index, (name, command)) in commands.iter().enumerate() {
        (|| {
            nonblank(name).context("command name")?;
            ensure!(
                !command.exec.trim().is_empty()
                    && !command
                        .exec
                        .chars()
                        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t')),
                "exec must be nonempty and cannot contain unsafe control characters"
            );
            if let Some(cwd) = &command.cwd {
                ensure!(
                    safe_relative(cwd, true),
                    "cwd must be relative and cannot contain traversal"
                );
                base.subdir(cwd).context("cwd")?;
            }
            if let Some(env_file) = &command.env_file {
                ensure!(
                    env_ids.contains(env_file.as_str()),
                    "env_file must reference an id in root env_files"
                );
            }
            Ok(())
        })()
        .with_context(|| format!("entry {}", index + 1))?;
    }
    Ok(())
}
