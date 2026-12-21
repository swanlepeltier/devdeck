// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use axum::{body::Body, http::Request};
use tower::ServiceExt;
#[tokio::test]
async fn boundaries() {
    let d = tempfile::tempdir().unwrap();
    let router = app(StateData::new(d.path().into(), 7340, "secret".into()).unwrap());
    for (host, origin, token, code) in [
        ("evil.org", "http://127.0.0.1:7340", "secret", 403),
        ("127.0.0.1:7340", "null", "secret", 403),
        ("127.0.0.1:7340", "https://evil.org", "secret", 403),
        ("127.0.0.1:7340", "http://127.0.0.1:7340", "wrong", 401),
        ("127.0.0.1:7340", "http://127.0.0.1:7340", "secret", 200),
    ] {
        let res = router
            .clone()
            .oneshot(
                Request::post("/api/scan")
                    .header("host", host)
                    .header("origin", origin)
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), code);
        assert_eq!(res.headers()["cache-control"], "no-store");
    }
    let ws = router
        .oneshot(
            Request::get("/events")
                .header("host", "127.0.0.1:7340")
                .header("origin", "http://127.0.0.1:7340")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ws.status(), 401);
}
#[test]
fn known_projects_only() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("a");
    std::fs::create_dir(&root).unwrap();
    std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .arg(&root)
        .status()
        .unwrap();
    let mut w = Workspace::default();
    w.roots.push(t.path().to_path_buf());
    let ps = w.scan();
    assert_eq!(ps.len(), 1);
    assert!(w.resolve("../../etc").is_err());
    assert_eq!(w.resolve(ps[0]["key"].as_str().unwrap()).unwrap(), root);
}
#[test]
fn generate_requires_discovery() {
    let t = tempfile::tempdir().unwrap();
    let state = StateData::new(t.path().into(), 7340, "abc".into()).unwrap();
    assert!(state.action("generate", json!({"key":"../"})).is_err());
    assert!(!t.path().join(".devdeck.yml").exists());
}
#[test]
fn diff_never_returns_environment_contents() {
    let diff = "diff --git a/web/.env.local b/web/.env.local\n--- a/web/.env.local\n+++ b/web/.env.local\n@@ -1 +1 @@\n+TEST=canary\ndiff --git a/app b/app\n+visible";
    let filtered = forge::visible_diff(diff);
    assert!(!filtered.contains("canary"));
    assert!(filtered.contains("+visible"));
}

#[test]
fn worktree_and_job_fail_closed_on_bad_registry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join(".devdeck.yml"),
        "version: 1\nid: test\nname: Test\ncommands:\n  run:\n    exec: sleep 10\n",
    )
    .unwrap();
    for args in [
        vec!["init", "-q", "-b", "feature"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "initial",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let state = StateData::new(tmp.path().into(), 7340, "test".into()).unwrap();
    state.ws.lock().unwrap().roots = vec![root.clone()];
    let projects = state.action("scan", json!({})).unwrap();
    let p = &projects["projects"][0];
    let key = &p["key"];
    let prepare = json!({"key":key,"branch":"feature","sha":p["git"]["sha"]});
    assert!(
        state
            .action("prepare", json!({"key":key,"branch":"feature"}))
            .is_err()
    );
    assert!(
        state
            .action(
                "prepare",
                json!({"key":key,"branch":"feature","sha":"1".repeat(40)})
            )
            .is_err()
    );
    fs::create_dir(tmp.path().join("runtime.json")).unwrap();
    assert!(state.action("prepare", prepare).is_err());
    assert_eq!(
        fs::read_dir(tmp.path().join("worktrees")).unwrap().count(),
        0
    );
    let plan = state
        .action("plan", json!({"key":key,"name":"run"}))
        .unwrap();
    let req = json!({"key":key,"name":"run","fingerprint":plan["fingerprint"],"approved":true,"remember":true});
    assert!(state.action("start", req.clone()).is_err());
    assert_eq!(state.action("plan", req.clone()).unwrap()["trusted"], false);
    let registry = state.action("runtime", json!({})).unwrap();
    assert_eq!(registry["trees"], json!({}));
    assert!(
        !registry["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|j| j["running"] == true)
    );
    fs::remove_dir(tmp.path().join("runtime.json")).unwrap();
    state.action("start", req.clone()).unwrap();
    state.action("stopAll", json!({})).unwrap();
    let clean = state.action("plan", req.clone()).unwrap();
    assert_eq!(clean["trusted"], true);
    fs::write(root.join("changed"), "untracked").unwrap();
    let auto = json!({"key":key,"name":"run","fingerprint":clean["fingerprint"],"approved":false});
    assert!(state.action("start", auto).is_err());
}

#[test]
fn approval_bound_to_revision_and_command() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("repo");
    fs::create_dir(&root).unwrap();
    let path = root.join(".devdeck.yml");
    let yaml =
        "version: 1\nid: example\nname: Example\ncommands:\n  run:\n    exec: 'printf safe'\n";
    fs::write(&path, yaml).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "initial",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .status()
                .unwrap()
                .success()
        )
    }
    let state = StateData::new(t.path().into(), 7340, "abc".into()).unwrap();
    state.ws.lock().unwrap().roots = vec![root];
    let data = state.action("scan", json!({})).unwrap();
    let key = &data["projects"][0]["key"];
    let mut req = json!({"key":key,"name":"run"});
    let plan = state.action("plan", req.clone()).unwrap();
    assert_eq!(plan["trusted"], false);
    req["fingerprint"] = plan["fingerprint"].clone();
    assert!(state.action("start", req.clone()).is_err());
    req["approved"] = json!(true);
    fs::write(&path, yaml.replace("safe", "different")).unwrap();
    assert!(state.action("start", req).is_err());
    assert!(
        state
            .action("plan", json!({"key":key,"name":"printf anything"}))
            .is_err()
    );
    assert!(
        state
            .action(
                "reveal",
                json!({"key":key,"env":"../../.env","variable":"DEMO"})
            )
            .is_err()
    );
}
