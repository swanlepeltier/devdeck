// SPDX-License-Identifier: AGPL-3.0-only

mod node;

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use toml::Value as Toml;

use crate::fs_guard::{Dir, env_filename};
use crate::manifest::EnvFile;

#[derive(Default)]
pub(crate) struct Stack(BTreeMap<String, (String, Option<String>)>);

impl Stack {
    fn add(&mut self, name: &str, version: Option<&str>) {
        let normalized = version.and_then(display_version);
        self.0
            .entry(name.to_ascii_lowercase())
            .and_modify(|(_, existing)| {
                if existing.is_none() {
                    *existing = normalized.clone();
                }
            })
            .or_insert_with(|| (name.to_owned(), normalized));
    }

    pub(crate) fn display(mut self, declared: &[String]) -> Vec<String> {
        for name in declared {
            self.add(name.trim(), None);
        }
        self.0
            .into_values()
            .map(|(name, version)| match version {
                Some(version) => format!("{name} {version}"),
                None => name,
            })
            .collect()
    }
}

pub(crate) fn stack(directory: &Dir, workspace: Option<(&Dir, &str)>) -> Stack {
    let mut stack = Stack::default();
    node::detect(directory, workspace, &mut stack);
    let workspace = workspace.map(|(root, _)| root);
    rust(directory, workspace, &mut stack);
    python(directory, workspace, &mut stack);
    go(directory, &mut stack);
    php(directory, &mut stack);
    other(directory, &mut stack);
    stack
}

pub(crate) fn env_files(root: &Dir) -> Vec<EnvFile> {
    let mut names: Vec<_> = root
        .entries()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| env_filename(name) && root.regular(name).unwrap_or(false))
        .collect();
    names.sort_unstable();
    names
        .into_iter()
        .map(|name| EnvFile {
            id: if name == ".env" {
                "env".into()
            } else {
                format!("env-{}", &name[5..])
            },
            label: name.clone(),
            path: name,
        })
        .collect()
}

pub(crate) fn declared_version(label: &str) -> bool {
    static VERSION_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\s+v?[0-9]+(?:\.[0-9]+)*(?:[-+][0-9A-Z.+-]+)?\s*$").unwrap()
    });
    VERSION_SUFFIX.is_match(label)
}

fn display_version(input: &str) -> Option<String> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[~^=]|>=|~=|==)*\s*v?([0-9]+(?:\.[0-9]+){0,2})([-+][0-9A-Za-z.+-]+)?(?:$|[\s,;|<>=*xX(_])").unwrap()
    });
    let captures = VERSION.captures(input.trim())?;
    let version = captures.get(1)?.as_str();
    if version.len() > 32 {
        return None;
    }
    if let Some(suffix) = captures.get(2) {
        let suffix = suffix.as_str();
        return (suffix.len() <= 32).then(|| format!("{version}{suffix}"));
    }
    if version.bytes().filter(|&byte| byte == b'.').count() == 2 {
        return Some(version.strip_suffix(".0").unwrap_or(version).to_owned());
    }
    Some(version.to_owned())
}

fn exists(dir: &Dir, name: &str) -> bool {
    dir.regular(name).unwrap_or(false)
}

fn text_or_workspace(dir: &Dir, workspace: Option<&Dir>, name: &str) -> Option<String> {
    dir.metadata_text(name)
        .or_else(|| workspace?.metadata_text(name))
}

fn json(dir: &Dir, name: &str) -> Option<Value> {
    serde_json::from_str(&dir.metadata_text(name)?).ok()
}

fn toml(dir: &Dir, name: &str) -> Option<Toml> {
    toml::from_str(&dir.metadata_text(name)?).ok()
}

fn toml_string<'a>(document: &'a Toml, path: &[&str]) -> Option<&'a str> {
    path.iter()
        .try_fold(document, |value, key| value.get(key))?
        .as_str()
}

fn rust(dir: &Dir, workspace: Option<&Dir>, stack: &mut Stack) {
    if !exists(dir, "Cargo.toml") && !exists(dir, "Cargo.lock") {
        return;
    }
    let cargo = toml(dir, "Cargo.toml");
    let workspace_cargo = workspace.and_then(|root| toml(root, "Cargo.toml"));
    let toolchain = text_or_workspace(dir, workspace, "rust-toolchain.toml")
        .and_then(|text| toml::from_str::<Toml>(&text).ok());
    let legacy_toolchain = text_or_workspace(dir, workspace, "rust-toolchain");
    let rust_version = toolchain
        .as_ref()
        .and_then(|value| toml_string(value, &["toolchain", "channel"]))
        .or(legacy_toolchain.as_deref())
        .filter(|input| display_version(input).is_some())
        .or_else(|| toml_string(cargo.as_ref()?, &["package", "rust-version"]))
        .or_else(|| {
            cargo
                .as_ref()?
                .get("package")?
                .get("rust-version")?
                .get("workspace")?
                .as_bool()?
                .then_some(())?;
            toml_string(
                workspace_cargo.as_ref()?,
                &["workspace", "package", "rust-version"],
            )
        });
    stack.add("Rust", rust_version);
    let Some(cargo) = cargo.as_ref() else { return };
    let lock = text_or_workspace(dir, workspace, "Cargo.lock")
        .and_then(|text| toml::from_str::<Toml>(&text).ok());
    let packages = lock
        .as_ref()
        .and_then(|lock| lock.get("package")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let package_name = toml_string(cargo, &["package", "name"]);
    for (dep, label) in [
        ("axum", "Axum"),
        ("actix-web", "Actix Web"),
        ("rocket", "Rocket"),
        ("tokio", "Tokio"),
        ("tauri", "Tauri"),
        ("bevy", "Bevy"),
        ("leptos", "Leptos"),
    ] {
        let Some(declaration) = ["dependencies", "dev-dependencies", "build-dependencies"]
            .iter()
            .filter_map(|section| cargo.get(section)?.as_table())
            .flat_map(|table| table.iter())
            .find_map(|(key, value)| {
                let value = if value.get("workspace").and_then(Toml::as_bool) == Some(true) {
                    workspace_cargo
                        .as_ref()
                        .unwrap_or(cargo)
                        .get("workspace")?
                        .get("dependencies")?
                        .get(key)?
                } else {
                    value
                };
                let real_name = value.get("package").and_then(Toml::as_str).unwrap_or(key);
                (real_name == dep).then_some(value)
            })
        else {
            continue;
        };
        let direct = packages
            .iter()
            .find(|package| package.get("name").and_then(Toml::as_str) == package_name)
            .and_then(|package| package.get("dependencies")?.as_array())
            .into_iter()
            .flatten()
            .filter_map(Toml::as_str)
            .find_map(|reference| {
                reference
                    .strip_prefix(dep)?
                    .strip_prefix(' ')?
                    .split_whitespace()
                    .next()
            });
        let locked = direct.or_else(|| unique_toml_version(packages, dep));
        stack.add(
            label,
            locked.or_else(|| {
                declaration
                    .as_str()
                    .or_else(|| declaration.get("version")?.as_str())
            }),
        );
    }
}

fn unique_toml_version<'a>(packages: &'a [Toml], dependency: &str) -> Option<&'a str> {
    let mut matches = packages.iter().filter_map(|item| {
        (item.get("name")?.as_str()? == dependency).then_some(())?;
        item.get("version")?.as_str()
    });
    let version = matches.next()?;
    matches.all(|other| other == version).then_some(version)
}

fn python(dir: &Dir, workspace: Option<&Dir>, stack: &mut Stack) {
    let requirements = dir.metadata_text("requirements.txt");
    let toolchain = dir.metadata_text(".python-version");
    if ![
        "pyproject.toml",
        "requirements.txt",
        "Pipfile",
        "setup.py",
        "setup.cfg",
        "uv.lock",
        "poetry.lock",
        ".python-version",
    ]
    .into_iter()
    .any(|name| exists(dir, name))
    {
        return;
    }
    let project = toml(dir, "pyproject.toml");
    let version = toolchain
        .as_deref()
        .and_then(|text| text.split_whitespace().next())
        .or_else(|| toml_string(project.as_ref()?, &["project", "requires-python"]))
        .or_else(|| {
            toml_string(
                project.as_ref()?,
                &["tool", "poetry", "dependencies", "python"],
            )
        });
    stack.add("Python", version);
    let lock = ["uv.lock", "poetry.lock"]
        .into_iter()
        .find_map(|name| text_or_workspace(dir, workspace, name))
        .and_then(|text| toml::from_str::<Toml>(&text).ok());
    let packages = lock
        .as_ref()
        .and_then(|value| value.get("package")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let pep_dependencies = project
        .as_ref()
        .and_then(|value| value.get("project")?.get("dependencies")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Toml::as_str);
    let mut deps = BTreeMap::new();
    for requirement in
        pep_dependencies.chain(requirements.as_deref().into_iter().flat_map(str::lines))
    {
        let requirement = requirement.trim();
        let end = requirement
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || "-_.".contains(ch)))
            .unwrap_or(requirement.len());
        if end != 0 {
            let (name, version) = requirement.split_at(end);
            let version = version
                .strip_prefix('[')
                .and_then(|extra| extra.split_once(']').map(|(_, rest)| rest))
                .unwrap_or(version);
            deps.insert(name.to_ascii_lowercase().replace('_', "-"), Some(version));
        }
    }
    if let Some(poetry) = project.as_ref().and_then(|value| {
        value
            .get("tool")?
            .get("poetry")?
            .get("dependencies")?
            .as_table()
    }) {
        for (name, info) in poetry {
            deps.entry(name.to_ascii_lowercase().replace('_', "-"))
                .or_insert_with(|| info.as_str().or_else(|| info.get("version")?.as_str()));
        }
    }
    for (dep, label) in [
        ("django", "Django"),
        ("fastapi", "FastAPI"),
        ("flask", "Flask"),
        ("numpy", "NumPy"),
        ("pandas", "pandas"),
        ("pytest", "pytest"),
        ("torch", "PyTorch"),
        ("streamlit", "Streamlit"),
    ] {
        if let Some(declared) = deps.get(dep) {
            stack.add(label, unique_toml_version(packages, dep).or(*declared));
        }
    }
}

fn go(dir: &Dir, stack: &mut Stack) {
    let Some(go) = dir.metadata_text("go.mod") else {
        if exists(dir, "go.mod") || exists(dir, "go.work") {
            stack.add("Go", None);
        }
        return;
    };
    let lines = || {
        go.lines()
            .map(|line| line.split("//").next().unwrap_or_default().trim())
    };
    let directive = |name| {
        lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()? == name).then_some(())?;
            words.next()
        })
    };
    let version = directive("toolchain")
        .and_then(|value| value.strip_prefix("go"))
        .or_else(|| directive("go"));
    stack.add("Go", version);
    let mut require_block = false;
    for line in lines() {
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else { continue };
        if first == ")" {
            require_block = false;
            continue;
        }
        let module = if first == "require" {
            let Some(next) = words.next() else { continue };
            if next == "(" {
                require_block = true;
                continue;
            }
            next
        } else if require_block {
            first
        } else {
            continue;
        };
        let label = match module {
            "github.com/gin-gonic/gin" => "Gin",
            "github.com/gofiber/fiber"
            | "github.com/gofiber/fiber/v2"
            | "github.com/gofiber/fiber/v3" => "Fiber",
            "github.com/labstack/echo/v4" | "github.com/labstack/echo/v5" => "Echo",
            "google.golang.org/grpc" => "gRPC",
            _ => continue,
        };
        stack.add(label, words.next());
    }
}

fn php(dir: &Dir, stack: &mut Stack) {
    if !exists(dir, "composer.json") && !exists(dir, "composer.lock") {
        return;
    }
    let project = json(dir, "composer.json").unwrap_or_default();
    let lock = json(dir, "composer.lock").unwrap_or_default();
    let dep = |name| {
        ["require", "require-dev"]
            .into_iter()
            .find_map(|section| project[section].get(name)?.as_str())
    };
    stack.add(
        "PHP",
        project["config"]["platform"]["php"]
            .as_str()
            .or_else(|| dep("php"))
            .or_else(|| lock["platform"]["php"].as_str()),
    );
    for (name, label) in [
        ("laravel/framework", "Laravel"),
        ("symfony/framework-bundle", "Symfony"),
        ("symfony/symfony", "Symfony"),
        ("slim/slim", "Slim"),
        ("phpunit/phpunit", "PHPUnit"),
    ] {
        let exact = ["packages", "packages-dev"]
            .into_iter()
            .filter_map(|section| lock[section].as_array())
            .flatten()
            .find(|entry| entry["name"].as_str() == Some(name))
            .and_then(|entry| entry["version"].as_str());
        if exact.is_some() || dep(name).is_some() {
            stack.add(label, exact.or_else(|| dep(name)));
        }
    }
}

fn other(dir: &Dir, stack: &mut Stack) {
    for name in ["Dockerfile", "Containerfile"] {
        if !exists(dir, name) {
            continue;
        }
        stack.add("Docker", None);
        let Some(text) = dir.metadata_text(name) else {
            continue;
        };
        for line in text.lines() {
            let mut words = line.split_whitespace();
            if !words
                .next()
                .is_some_and(|instruction| instruction.eq_ignore_ascii_case("FROM"))
            {
                continue;
            }
            let Some(image) = words.find(|word| !word.starts_with("--")) else {
                continue;
            };
            let image = image.split('@').next().unwrap_or_default();
            let (name, tag) = image.split_once(':').unwrap_or((image, ""));
            let label = match name
                .strip_prefix("docker.io/library/")
                .or_else(|| name.strip_prefix("library/"))
                .unwrap_or(name)
            {
                "node" => "Node.js",
                "python" => "Python",
                "rust" => "Rust",
                "golang" => "Go",
                "php" => "PHP",
                "ruby" => "Ruby",
                _ => continue,
            };
            stack.add(label, Some(tag.split('-').next().unwrap_or_default()));
        }
    }
    if [
        "compose.yaml",
        "compose.yml",
        "docker-compose.yaml",
        "docker-compose.yml",
    ]
    .into_iter()
    .any(|name| exists(dir, name))
    {
        stack.add("Docker Compose", None);
    }
    for (marker, pin, label) in [
        ("Gemfile", ".ruby-version", "Ruby"),
        ("pom.xml", ".java-version", "Java"),
        ("build.gradle", ".java-version", "Gradle"),
        ("build.gradle.kts", ".java-version", "Gradle"),
        ("Makefile", "", "Make"),
        ("justfile", "", "just"),
    ] {
        if exists(dir, marker) {
            let version = if pin.is_empty() || label == "Gradle" {
                None
            } else {
                dir.metadata_text(pin)
            };
            stack.add(label, version.as_deref());
        }
    }
}
