// SPDX-License-Identifier: AGPL-3.0-only

use serde_json::Value;
use serde_yaml_ng::Value as Yaml;

use super::{Stack, exists, json};
use crate::fs_guard::Dir;

const SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];
const MANAGERS: [(&str, &str); 4] = [
    ("pnpm", "pnpm-lock.yaml"),
    ("yarn", "yarn.lock"),
    ("npm", "npm-shrinkwrap.json"),
    ("npm", "package-lock.json"),
];

pub(super) fn detect(dir: &Dir, workspace: Option<(&Dir, &str)>, stack: &mut Stack) {
    let project = json(dir, "package.json");
    let has_package = project.is_some() || exists(dir, "package.json");
    let local_pin = node_pin(dir);
    let local_manager = project.as_ref().and_then(package_manager);
    let find_lock = |base: &Dir, preferred: Option<&str>| {
        MANAGERS.into_iter().find(|&(name, file)| {
            preferred.is_none_or(|manager| manager == name) && exists(base, file)
        })
    };
    let local_lock = find_lock(dir, local_manager.map(|(name, _)| name));
    let local_bun = exists(dir, "bun.lock") || exists(dir, "bun.lockb");
    if !has_package && local_pin.is_none() && local_lock.is_none() && !local_bun {
        return;
    }
    let context = workspace.map(|(root, _)| root);
    let root_project = context.and_then(|root| json(root, "package.json"));
    let configured = local_manager.or_else(|| {
        let inherited = root_project.as_ref().and_then(package_manager)?;
        (local_lock.is_none_or(|(manager, _)| manager == inherited.0)
            && (!local_bun || inherited.0 == "bun"))
            .then_some(inherited)
    });
    let preferred = configured
        .map(|(name, _)| name)
        .or_else(|| local_lock.map(|(name, _)| name))
        .or(local_bun.then_some("bun"));
    let workspace_path = workspace.map_or(".", |(_, path)| path);
    // The current workspace declaration supersedes stale importers and scoped lock entries.
    let membership = root_project
        .as_ref()
        .filter(|p| p.get("workspaces").is_some())
        .map(|p| member(p, workspace_path));
    let workspace_lock = context
        .and_then(|root| find_lock(root, preferred))
        .filter(|(manager, _)| *manager != "npm" || membership != Some(false));
    let inherited =
        workspace_lock.and_then(|(manager, filename)| Lock::read(context?, manager, filename));
    let npm_member = match &inherited {
        Some(Lock::Npm(lock)) => {
            lock["packages"][workspace_path].is_object()
                || membership == Some(true)
                || member(&lock["packages"][""], workspace_path)
        }
        _ => false,
    };
    let scoped_node_modules = match &inherited {
        Some(Lock::Npm(lock)) => lock["packages"].as_object().is_some_and(|packages| {
            let prefix = format!("{workspace_path}/node_modules/");
            packages.keys().any(|key| key.starts_with(&prefix))
        }),
        _ => false,
    };
    let node_version = local_pin.or_else(|| context.and_then(node_pin));
    if has_package || node_version.is_some() {
        stack.add(
            "Node.js",
            node_version
                .as_deref()
                .or_else(|| project.as_ref()?.get("engines")?.get("node")?.as_str())
                .or_else(|| root_project.as_ref()?.get("engines")?.get("node")?.as_str()),
        );
    }
    if let Some((manager, version)) = configured {
        stack.add(manager, Some(version));
    } else if let Some((manager, _)) = local_lock
        .or(workspace_lock.filter(|(m, _)| *m != "npm" || npm_member || scoped_node_modules))
    {
        stack.add(manager, None);
    } else if local_bun {
        stack.add("bun", None);
    }
    let Some(project) = project.as_ref() else {
        return;
    };
    let own = local_lock.and_then(|(manager, filename)| Lock::read(dir, manager, filename));
    for (dep, label) in [
        ("react", "React"),
        ("react-native", "React Native"),
        ("next", "Next.js"),
        ("vue", "Vue"),
        ("nuxt", "Nuxt"),
        ("svelte", "Svelte"),
        ("@sveltejs/kit", "SvelteKit"),
        ("@angular/core", "Angular"),
        ("astro", "Astro"),
        ("vite", "Vite"),
        ("typescript", "TypeScript"),
        ("express", "Express"),
        ("fastify", "Fastify"),
        ("@nestjs/core", "NestJS"),
        ("@remix-run/react", "Remix"),
        ("electron", "Electron"),
        ("tailwindcss", "Tailwind CSS"),
        ("vitest", "Vitest"),
        ("jest", "Jest"),
        ("@playwright/test", "Playwright"),
        ("webpack", "webpack"),
    ] {
        let Some(specifier) = SECTIONS
            .into_iter()
            .find_map(|section| project[section].get(dep)?.as_str())
        else {
            continue;
        };
        let locked = own
            .as_ref()
            .and_then(|lock| lock.version(".", dep, specifier))
            .or_else(|| match inherited.as_ref()? {
                Lock::Npm(lock) if !npm_member => lock["packages"]
                    [format!("{workspace_path}/node_modules/{dep}")]["version"]
                    .as_str(),
                lock => lock.version(workspace_path, dep, specifier),
            });
        stack.add(label, locked.or(Some(specifier)));
    }
}

fn member(root: &Value, path: &str) -> bool {
    let patterns = &root["workspaces"];
    let Some(patterns) = patterns
        .as_array()
        .or_else(|| patterns["packages"].as_array())
    else {
        return false;
    };
    let mut included = false;
    for raw in patterns.iter().filter_map(Value::as_str) {
        let pattern = raw
            .trim_start_matches('!')
            .trim_start_matches("./")
            .trim_end_matches('/');
        let regex = regex::escape(pattern)
            .replace(r"\*\*", ".*")
            .replace(r"\*", "[^/]*");
        if regex::Regex::new(&format!("^{regex}$")).is_ok_and(|r| r.is_match(path)) {
            included = !raw.starts_with('!');
        }
    }
    included
}

fn package_manager(project: &Value) -> Option<(&str, &str)> {
    let (name, version) = project["packageManager"].as_str()?.split_once('@')?;
    matches!(name, "npm" | "yarn" | "pnpm" | "bun").then_some((name, version))
}

fn node_pin(dir: &Dir) -> Option<String> {
    [".node-version", ".nvmrc"].into_iter().find_map(|name| {
        let text = dir.metadata_text(name)?;
        text.split_whitespace().next().map(str::to_owned)
    })
}

enum Lock {
    Npm(Value),
    Yarn(String),
    Pnpm(Yaml),
}

impl Lock {
    fn read(dir: &Dir, manager: &str, name: &str) -> Option<Self> {
        let text = dir.metadata_text(name)?;
        match manager {
            "npm" => serde_json::from_str(&text).ok().map(Self::Npm),
            "yarn" => Some(Self::Yarn(text)),
            "pnpm" => serde_yaml_ng::from_str(&text).ok().map(Self::Pnpm),
            _ => None,
        }
    }

    fn version(&self, importer: &str, dep: &str, specifier: &str) -> Option<&str> {
        match self {
            Self::Npm(value) => npm_version(value, importer, dep),
            Self::Yarn(text) => yarn_version(text, dep, specifier),
            Self::Pnpm(value) => pnpm_version(value, importer, dep),
        }
    }
}

fn npm_version<'a>(value: &'a Value, importer: &str, dep: &str) -> Option<&'a str> {
    // Node walks parent directories to find hoisted dependencies.
    let mut parent = (importer != ".").then_some(importer);
    while let Some(path) = parent {
        if let Some(version) =
            value["packages"][format!("{path}/node_modules/{dep}")]["version"].as_str()
        {
            return Some(version);
        }
        parent = path.rsplit_once('/').map(|(parent, _)| parent);
    }
    value["packages"][format!("node_modules/{dep}")]["version"]
        .as_str()
        .or_else(|| value["dependencies"][dep]["version"].as_str())
}

fn yarn_version<'a>(text: &'a str, dependency: &str, specifier: &str) -> Option<&'a str> {
    let mut matches = false;
    let descriptor = format!("{dependency}@{specifier}");
    let berry_descriptor = format!("{dependency}@npm:{specifier}");
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            if matches
                && let Some(version) = trimmed
                    .strip_prefix("version ")
                    .or_else(|| trimmed.strip_prefix("version:"))
            {
                return Some(version.trim().trim_matches(['\'', '"']));
            }
        } else {
            matches = trimmed.strip_suffix(':').is_some_and(|selectors| {
                selectors.split(',').any(|selector| {
                    let selector = selector.trim().trim_matches(['\'', '"']);
                    selector == descriptor || selector == berry_descriptor
                })
            });
        }
    }
    None
}

fn pnpm_version<'a>(value: &'a Yaml, importer: &str, dep: &str) -> Option<&'a str> {
    let project = value
        .get("importers")
        .and_then(|importers| importers.get(importer))
        .or_else(|| (importer == "." && value.get("importers").is_none()).then_some(value))?;
    SECTIONS.into_iter().find_map(|section| {
        let entry = project.get(section)?.get(dep)?;
        let version = entry.as_str().or_else(|| entry.get("version")?.as_str())?;
        let older_prefix = format!("/{dep}/");
        let prefix = format!("/{dep}@");
        Some(
            version
                .strip_prefix(&older_prefix)
                .or_else(|| version.strip_prefix(&prefix))
                .unwrap_or(version),
        )
    })
}
