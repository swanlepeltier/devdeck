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
