// SPDX-License-Identifier: AGPL-3.0-only

use std::fs;

use serde_json::json;
use tempfile::tempdir;

use super::{generate, inspect};

const HEADER: &str = "version: 1\nid: sample\nname: Sample\n";

#[test]
fn committed_json_schema_matches_manifest_types() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/devdeck.schema.json");
    let checked_in: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let generated = serde_json::to_value(schemars::schema_for!(super::Manifest)).unwrap();
    assert_eq!(checked_in, generated, "generated schema:\n{generated:#}");
}

#[test]
fn examples_use_the_yaml_contract() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let simple = inspect(&examples.join("simple")).unwrap();
    assert_eq!(simple["id"], "simple");
    assert_eq!(
        simple["commands"]["check"]["exec"],
        "printf '%s\\n' 'Simple example is ready.'"
    );
    assert_eq!(simple["subprojects"], json!([]));

    let monorepo = inspect(&examples.join("monorepo")).unwrap();
    assert_eq!(monorepo["id"], "monorepo");
    assert_eq!(monorepo["subprojects"].as_array().unwrap().len(), 2);
    assert_eq!(
        monorepo["subprojects"][0]["commands"]["check"]["env_file"],
        "local"
    );
    assert_eq!(
        monorepo["subprojects"][1]["commands"]["check"]["cwd"],
        "src"
    );
}

#[test]
fn explicit_null_is_not_an_omitted_collection() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join(".devdeck.yml"),
        format!("{HEADER}commands: null\n"),
    )
    .unwrap();
    assert!(
        inspect(root.path())
            .unwrap_err()
            .to_string()
            .contains("null")
    );
}

#[test]
fn concurrent_generation_has_one_winner() {
    let root = tempdir().unwrap();
    let path = root.path();
    let wins = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| generate(path).is_ok()))
            .collect();
        writers
            .into_iter()
            .map(|writer| writer.join().unwrap())
            .filter(|win| *win)
            .count()
    });
    assert_eq!(wins, 1);
    assert_eq!(inspect(path).unwrap()["version"], 1);
}

#[test]
fn root_node_metadata_does_not_label_unrelated_subprojects() {
    let root = tempdir().unwrap();
    fs::create_dir(root.path().join("api")).unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"packageManager":"pnpm@10.1.2"}"#,
    )
    .unwrap();
    fs::write(root.path().join(".node-version"), "22.2.1\n").unwrap();
    fs::write(
        root.path().join("api/go.mod"),
        "module local/api\ngo 1.24.2\n",
    )
    .unwrap();
    fs::write(
        root.path().join(".devdeck.yml"),
        format!("{HEADER}subprojects: [{{id: api, name: API, path: api}}]\n"),
    )
    .unwrap();
    let result = inspect(root.path()).unwrap();
    assert_eq!(result["stack"], json!(["Node.js 22.2.1", "pnpm 10.1.2"]));
    assert_eq!(result["subprojects"][0]["stack"], json!(["Go 1.24.2"]));
}

#[test]
fn discovery_allows_ordinary_dotenv_suffixes_and_refuses_hardlinks() {
    let root = tempdir().unwrap();
    fs::write(root.path().join(".env.local profile"), [0xff]).unwrap();
    fs::write(
        root.path().join(".env.linked"),
        r#"{"dependencies":{"react":"19"}}"#,
    )
    .unwrap();
    fs::hard_link(
        root.path().join(".env.linked"),
        root.path().join("package.json"),
    )
    .unwrap();
    let snapshot = inspect(root.path()).unwrap();
    assert_eq!(snapshot["env_files"][0]["path"], ".env.local profile");
    assert_eq!(snapshot["env_files"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["stack"], json!([]));
}

#[test]
fn docker_image_tags_supply_runtime_versions_not_docker_versions() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("Dockerfile"),
        "FROM --platform=$BUILDPLATFORM node:22.3.1-alpine AS build\nFROM python:3.12-slim\n",
    )
    .unwrap();
    assert_eq!(
        inspect(root.path()).unwrap()["stack"],
        json!(["Docker", "Node.js 22.3.1", "Python 3.12"])
    );
}

#[test]
fn manifest_normalizes_omitted_collections_at_both_levels() {
    let root = tempdir().unwrap();
    fs::create_dir(root.path().join("apps")).unwrap();
    fs::write(
        root.path().join(".devdeck.yml"),
        "version: 1\nid: sample\nname: Sample\nsubprojects:\n  - id: api\n    name: API\n    path: apps\n",
    )
    .unwrap();
    assert_eq!(
        inspect(root.path()).unwrap(),
        json!({"version": 1, "id": "sample", "name": "Sample", "description": "",
            "tags": [], "stack": [], "links": [], "commands": {}, "env_files": [],
            "subprojects": [{"id": "api", "name": "API", "path": "apps", "stack": [],
                "commands": {}, "links": []}]})
    );
}

#[test]
fn rejects_invalid_manifests_without_echoing_inputs() {
    let root = tempdir().unwrap();
    for (yaml, diagnostic) in [
        (
            "version: 2\nid: sample\nname: Sample\n",
            "version must be 1",
        ),
        (
            "version: 1\nid: sample\nname: Sample\nCANARY: CANARY\n",
            "line 4",
        ),
        (
            "version: 1\nid: sample\nname: Sample\ncommands: {dev: {exec: echo}, dev: {exec: CANARY}}\n",
            "duplicate",
        ),
        (
            "version: 1\nid: sample\nname: Sample\ncommands: {dev: {exec: echo, cwd: null}}\n",
            "invalid YAML",
        ),
        (
            "version: 1\nid: sample\nname: Sample\ncommands: {dev: {exec: echo, env_file: CANARY}}\n",
            "root env_files",
        ),
        (
            "version: 1\nid: sample\nname: Sample\ncommands: {dev: {exec: echo, cwd: ../CANARY}}\n",
            "cwd must be relative",
        ),
        (
            "version: 1\nid: sample\nname: Sample\nstack: [React 19.2]\n",
            "versions are detected",
        ),
    ] {
        fs::write(root.path().join(".devdeck.yml"), yaml).unwrap();
        let message = format!("{:#}", inspect(root.path()).unwrap_err());
        assert!(
            message.contains(diagnostic),
            "expected {diagnostic:?}: {message}"
        );
        assert!(!message.contains("CANARY"));
    }
}

#[test]
fn detects_node_versions_from_locks_without_reading_dotenv() {
    for (lock_name, lock) in [
        (
            "package-lock.json",
            r#"{"packages":{"node_modules/react":{"version":"19.2.1"}}}"#,
        ),
        ("yarn.lock", "react@^19.0.0:\n  version \"19.2.1\"\n"),
        ("yarn.lock", "\"react@npm:^19.0.0\":\n  version: 19.2.1\n"),
        (
            "pnpm-lock.yaml",
            "importers:\n  .:\n    dependencies:\n      react:\n        specifier: ^19.0.0\n        version: 19.2.1(foo@1.0.0)\n",
        ),
    ] {
        let root = tempdir().unwrap();
        fs::write(root.path().join("package.json"), r#"{"dependencies":{"react":"^19.0.0"},"engines":{"node":">=22"},"scripts":{"dev":"not run"}}"#).unwrap();
        fs::write(root.path().join(lock_name), lock).unwrap();
        fs::write(root.path().join(".env"), [0xff, 0xfe]).unwrap();
        fs::write(root.path().join(".env.local"), "TOKEN=CANARY").unwrap();
        let snapshot = inspect(root.path()).unwrap();
        let display = snapshot["stack"].as_array().unwrap();
        assert!(display.contains(&json!("React 19.2.1")), "{snapshot}");
        assert!(display.contains(&json!("Node.js 22")), "{snapshot}");
        assert_eq!(snapshot["env_files"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["env_files"][1]["path"], ".env.local");
        assert!(!snapshot.to_string().contains("CANARY"));
        assert!(!root.path().join(".devdeck.yml").exists());
    }
}

#[test]
fn detects_versions_from_rust_python_go_php_and_docker_metadata() {
    let root = tempdir().unwrap();
    for (name, content) in [
        (
            "Cargo.toml",
            "[package]\nname = 'sample'\nrust-version = '1.85'\n[dependencies]\naxum = '0.8'\n",
        ),
        (
            "Cargo.lock",
            "[[package]]\nname = 'sample'\nversion = '0.1.0'\ndependencies = ['axum 0.8.3']\n[[package]]\nname = 'axum'\nversion = '0.8.3'\n[[package]]\nname = 'axum'\nversion = '0.7.2'\n",
        ),
        (
            "pyproject.toml",
            "[project]\nrequires-python = '>=3.12'\ndependencies = ['fastapi>=0.110']\n",
        ),
        (
            "uv.lock",
            "[[package]]\nname = 'fastapi'\nversion = '0.115.2'\n",
        ),
        (
            "go.mod",
            "module local/sample\n\ngo 1.24.2\nrequire github.com/gin-gonic/gin v1.10.1\n",
        ),
        (
            "composer.json",
            r#"{"require":{"php":"^8.3","laravel/framework":"^12"}}"#,
        ),
        (
            "composer.lock",
            r#"{"packages":[{"name":"laravel/framework","version":"v12.2.1"}]}"#,
        ),
        ("Dockerfile", "FROM alpine:3.21\nRUN echo CANARY\n"),
        ("compose.yaml", "services: {}\n"),
    ] {
        fs::write(root.path().join(name), content).unwrap();
    }
    let snapshot = inspect(root.path()).unwrap();
    let stack = snapshot["stack"].as_array().unwrap();
    for name in [
        "Rust 1.85",
        "Axum 0.8.3",
        "Python 3.12",
        "FastAPI 0.115.2",
        "Go 1.24.2",
        "Gin 1.10.1",
        "PHP 8.3",
        "Laravel 12.2.1",
        "Docker",
        "Docker Compose",
    ] {
        assert!(stack.contains(&json!(name)), "missing {name}: {stack:?}");
    }
}

#[test]
fn subproject_uses_root_env_and_its_own_working_directory_and_stack() {
    let root = tempdir().unwrap();
    fs::create_dir_all(root.path().join("apps/web/src")).unwrap();
    fs::write(
        root.path().join("apps/web/package.json"),
        r#"{"dependencies":{"react":"^19"}}"#,
    )
    .unwrap();
    fs::write(root.path().join("package-lock.json"), r#"{"packages":{"apps/web/node_modules/react":{"version":"19.2.0"},"node_modules/react":{"version":"18.3.0"}}}"#).unwrap();
    fs::write(root.path().join(".devdeck.yml"), format!("{HEADER}env_files:\n  - {{id: local, path: .env.local, label: Local}}\nsubprojects:\n  - id: web\n    name: Web\n    path: apps/web\n    stack: [React, Web]\n    commands:\n      dev: {{exec: npm run dev, cwd: src, env_file: local}}\n")).unwrap();
    let snapshot = inspect(root.path()).unwrap();
    assert_eq!(snapshot["stack"], json!(["npm"]));
    assert_eq!(
        snapshot["subprojects"][0]["stack"],
        json!(["Node.js", "npm", "React 19.2", "Web"])
    );
    assert_eq!(snapshot["subprojects"][0]["commands"]["dev"]["cwd"], "src");
    assert_eq!(
        snapshot["subprojects"][0]["commands"]["dev"]["env_file"],
        "local"
    );
}

#[test]
fn npm_subprojects_only_inherit_versions_the_root_lock_applies_to() {
    for (case, workspaces, entries, expected) in [
        ("independent", json!(null), json!({}), "React 18"),
        (
            "excluded despite stale lockfile",
            json!(["apps/*", "!apps/web"]),
            json!({"":{"workspaces":["apps/*"]},"apps/web":{},"apps/web/node_modules/react":{"version":"19.0.0"}}),
            "React 18",
        ),
        (
            "different workspace path",
            json!(["services/*"]),
            json!({}),
            "React 18",
        ),
        ("nonmatching depth", json!(["*"]), json!({}), "React 18"),
        (
            "excluded workspace",
            json!(["apps/*", "!apps/web"]),
            json!({}),
            "React 18",
        ),
        (
            "lock importer",
            json!(null),
            json!({"apps/web": {"dependencies": {"react": "^18"}}}),
            "React 18.3.1",
        ),
        (
            "explicit path",
            json!(["./apps/web/"]),
            json!({}),
            "React 18.3.1",
        ),
        (
            "workspace glob",
            json!(["apps/*"]),
            json!({}),
            "React 18.3.1",
        ),
        (
            "scoped dependency",
            json!(null),
            json!({"apps/web/node_modules/react": {"version": "18.2.0"}}),
            "React 18.2",
        ),
        (
            "unrelated scoped dependency",
            json!(null),
            json!({"apps/web/node_modules/vite": {"version": "6.0.0"}}),
            "React 18",
        ),
        (
            "ancestor scoped dependency",
            json!(null),
            json!({"apps/node_modules/react": {"version": "18.2.0"}}),
            "React 18",
        ),
        (
            "lock workspace metadata",
            json!(null),
            json!({"": {"workspaces": ["apps/**"]}}),
            "React 18.3.1",
        ),
    ] {
        let root = tempdir().unwrap();
        let child = root.path().join("apps/web");
        fs::create_dir_all(&child).unwrap();
        let hoisted = if expected == "React 18.3.1" {
            "18.3.1"
        } else {
            "19.2.0"
        };
        let mut packages = entries.as_object().unwrap().clone();
        packages.insert("node_modules/react".into(), json!({"version": hoisted}));
        let mut package = json!({"dependencies": {"react": hoisted}});
        if !workspaces.is_null() {
            package["workspaces"] = workspaces;
        }
        fs::write(root.path().join("package.json"), package.to_string()).unwrap();
        fs::write(
            root.path().join("package-lock.json"),
            json!({"packages": packages}).to_string(),
        )
        .unwrap();
        fs::write(
            child.join("package.json"),
            r#"{"dependencies":{"react":"^18"}}"#,
        )
        .unwrap();
        fs::write(
            root.path().join(".devdeck.yml"),
            format!("{HEADER}subprojects: [{{id: web, name: Web, path: apps/web}}]\n"),
        )
        .unwrap();

        let snapshot = inspect(root.path()).unwrap();
        let stack = snapshot["subprojects"][0]["stack"].as_array().unwrap();
        assert_eq!(
            stack
                .iter()
                .find(|tag| tag.as_str().unwrap().starts_with("React ")),
            Some(&json!(expected)),
            "{case}: {stack:?}"
        );
        if case == "independent" {
            assert!(!stack.contains(&json!("npm")), "{case}: {stack:?}");
        }
    }
}

#[test]
fn rejects_symlinked_paths_and_excludes_linked_metadata() {
    use std::os::unix::fs::symlink;

    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    fs::write(
        outside.path().join("package.json"),
        r#"{"dependencies":{"react":"19"}}"#,
    )
    .unwrap();
    symlink(
        outside.path().join("package.json"),
        root.path().join("package.json"),
    )
    .unwrap();
    symlink(outside.path(), root.path().join("escape")).unwrap();
    symlink(
        outside.path().join("package.json"),
        root.path().join(".env"),
    )
    .unwrap();
    assert_eq!(inspect(root.path()).unwrap()["stack"], json!([]));
    assert_eq!(inspect(root.path()).unwrap()["env_files"], json!([]));
    for entry in [
        "commands: {dev: {exec: echo, cwd: escape}}\n",
        "env_files: [{id: local, label: Local, path: .env}]\n",
        "subprojects: [{id: api, name: API, path: escape}]\n",
    ] {
        fs::write(root.path().join(".devdeck.yml"), format!("{HEADER}{entry}")).unwrap();
        let message = format!("{:#}", inspect(root.path()).unwrap_err());
        assert!(
            message.contains("symlink") || message.contains("not a link"),
            "{message}"
        );
    }
    fs::remove_file(root.path().join(".devdeck.yml")).unwrap();
    symlink(
        outside.path().join("absent.yaml"),
        root.path().join(".devdeck.yml"),
    )
    .unwrap();
    assert!(inspect(root.path()).is_err());
    assert!(generate(root.path()).is_err());
    assert!(!outside.path().join("absent.yaml").exists());
}

#[test]
fn generation_round_trips_without_overwriting_or_copying_versions() {
    let root = tempdir().unwrap();
    fs::write(
        root.path().join("package.json"),
        r#"{"dependencies":{"react":"^19.2"}}"#,
    )
    .unwrap();
    fs::write(root.path().join(".env"), "TOKEN=CANARY").unwrap();
    let detected = inspect(root.path()).unwrap();
    generate(root.path()).unwrap();
    let path = root.path().join(".devdeck.yml");
    let yaml = fs::read_to_string(&path).unwrap();
    assert!(!yaml.contains("19.2") && !yaml.contains("CANARY"));
    assert_eq!(inspect(root.path()).unwrap(), detected);
    assert!(generate(root.path()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), yaml);
}
