// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn eventually(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !check() {
        assert!(Instant::now() < deadline, "condition did not become true");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn runs_in_a_real_terminal_and_keeps_the_exit_code() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager.start("terminal", root.path(), "test -t 0 && test -t 1 && test -t 2 || exit 1; printf 'out\\n'; printf 'err\\n' >&2; exit 23", BTreeMap::new()).unwrap();
    eventually(|| manager.list()[0]["running"] == false);
    assert_eq!(
        manager.list(),
        serde_json::json!([{"id":id,"label":"terminal","running":false,"ports":[],"exit":23}])
    );
    assert_eq!(manager.logs(id).unwrap(), "out\nerr\n");
}

#[test]
fn stop_kills_descendants_that_ignore_term() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager.start("stop", root.path(), "trap 'exit 0' TERM; (trap '' HUP TERM; while :; do sleep 0.03; printf x >> heartbeat; done) & wait", BTreeMap::new()).unwrap();
    let heartbeat = root.path().join("heartbeat");
    eventually(|| heartbeat.exists());
    manager.stop(id).unwrap();
    assert_eq!(manager.list()[0]["running"], false);
    let len = std::fs::metadata(&heartbeat).unwrap().len();
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(std::fs::metadata(&heartbeat).unwrap().len(), len);
}

#[test]
fn cleans_up_other_process_groups_after_the_leader_exits() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    manager.start("groups", root.path(), "set -m; (trap '' HUP TERM; while :; do sleep 0.03; printf x >> heartbeat; done) & printf '%s %s\\n' \"$$\" \"$!\" > pids; while [ ! -e finish ]; do sleep 0.01; done; exit 37", BTreeMap::new()).unwrap();
    let heartbeat = root.path().join("heartbeat");
    eventually(|| heartbeat.exists());
    let pids: Vec<libc::pid_t> = std::fs::read_to_string(root.path().join("pids"))
        .unwrap()
        .split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect();
    // SAFETY: these queries do not signal either process.
    unsafe {
        assert_eq!(libc::getsid(pids[1]), pids[0]);
        assert_eq!(libc::getpgid(pids[1]), pids[1]);
    }
    std::fs::write(root.path().join("finish"), "").unwrap();
    eventually(|| manager.list()[0]["exit"] == 37);
    let len = std::fs::metadata(&heartbeat).unwrap().len();
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(std::fs::metadata(&heartbeat).unwrap().len(), len);
}

#[test]
fn approved_script_is_not_in_the_shell_argument_list() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager
        .start(
            "argv",
            root.path(),
            ": argv-secret-value; printf '%s\\n' \"$$\"; sleep 30",
            BTreeMap::from([("PRIVATE".into(), "argv-secret-value".into())]),
        )
        .unwrap();
    eventually(|| manager.logs(id).unwrap().ends_with('\n'));
    let pid: libc::pid_t = manager.logs(id).unwrap().trim().parse().unwrap();
    let argv = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
    assert!(!argv.is_empty());
    assert!(!String::from_utf8_lossy(&argv).contains("argv-secret-value"));
    manager.stop(id).unwrap();
}

#[test]
fn shutdown_stops_every_job() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    for _ in 0..2 {
        manager
            .start("stop", root.path(), "sleep 30", BTreeMap::new())
            .unwrap();
    }
    manager.shutdown();
    assert!(
        manager
            .list()
            .as_array()
            .unwrap()
            .iter()
            .all(|job| job["running"] == false)
    );
}

#[test]
fn hidden_environment_values_are_not_inherited() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager.start("env", root.path(), "test -z \"${BH_AGENT_WORKSPACE}${CARGO_TARGET_DIR}${USER}${SHELL}\" && test -n \"$HOME\" && test -n \"$PATH\" && test \"$SELECTED\" = yes", BTreeMap::from([("SELECTED".into(), "yes".into())])).unwrap();
    eventually(|| manager.list()[0]["running"] == false);
    assert_eq!(manager.list()[0]["exit"], 0);
    assert!(manager.logs(id).unwrap().is_empty());
}

#[test]
fn never_publishes_a_pending_secret_prefix() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager.start("run ABCDEF", root.path(), "printf 'ready\\n'; printf ABC; : > written; while [ ! -e resume ]; do sleep 0.01; done; printf '\\033[31mDEFGHI\\033[0m\\nend ABC'", BTreeMap::from([("SECRET".into(), "ABCDEF".into()), ("OVERLAP".into(), "DEFGHI".into())])).unwrap();
    eventually(|| {
        root.path().join("written").exists() && manager.logs(id).unwrap().starts_with("ready\n")
    });
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(25));
        assert_eq!(manager.logs(id).unwrap(), "ready\n");
    }
    std::fs::write(root.path().join("resume"), "").unwrap();
    eventually(|| manager.list()[0]["running"] == false);
    assert_eq!(manager.list()[0]["label"], "run [REDACTED]");
    assert_eq!(
        manager.logs(id).unwrap(),
        "ready\n[REDACTED]\nend [REDACTED]"
    );
}

#[test]
fn retains_only_the_sanitized_scrollback_tail() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let id = manager.start("tail", root.path(), "printf 'first\\n'; yes line | head -c 180000; printf '\\033]title\\007\\033[31mlast\\033[0m\\n'", BTreeMap::new()).unwrap();
    eventually(|| manager.list()[0]["running"] == false);
    let output = manager.logs(id).unwrap();
    assert!(output.len() <= SCROLLBACK_BYTES);
    assert!(!output.contains("first"));
    assert!(!output.contains("title"));
    assert!(!output.contains('\x1b'));
    assert!(output.ends_with("last\n"));
}

#[test]
fn reports_only_the_job_socket_ports() {
    let root = tempfile::tempdir().unwrap();
    let manager = Manager::default();
    let child = std::env::current_exe()
        .unwrap()
        .into_os_string()
        .into_string()
        .unwrap();
    let id = manager
        .start(
            "port",
            root.path(),
            "\"$TEST_EXE\" --exact tests::socket_fixture --nocapture & wait",
            BTreeMap::from([
                ("TEST_EXE".into(), child),
                ("DEVDECK_SOCKET_FIXTURE".into(), "1".into()),
            ]),
        )
        .unwrap();
    let ports = root.path().join("ports");
    eventually(|| ports.exists());
    let expected: Vec<u16> = std::fs::read_to_string(ports)
        .unwrap()
        .split_whitespace()
        .map(|port| port.parse().unwrap())
        .collect();
    assert!(expected.len() >= 2);
    let _outside = loop {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        if !expected.contains(&socket.local_addr().unwrap().port()) {
            break socket;
        }
    };
    eventually(|| manager.list()[0]["ports"] == serde_json::json!(expected));
    manager.stop(id).unwrap();
    assert_eq!(manager.list()[0]["ports"], serde_json::json!([]));
}

#[test]
fn socket_fixture() {
    if std::env::var_os("DEVDECK_SOCKET_FIXTURE").is_none() {
        return;
    }
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let tcp_port = tcp.local_addr().unwrap().port();
    let udp = loop {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        if socket.local_addr().unwrap().port() != tcp_port {
            break socket;
        }
    };
    let tcp6 = std::net::TcpListener::bind("[::1]:0").ok();
    let mut ports = vec![
        tcp.local_addr().unwrap().port(),
        udp.local_addr().unwrap().port(),
    ];
    if let Some(ref socket) = tcp6 {
        ports.push(socket.local_addr().unwrap().port());
    }
    ports.sort_unstable();
    ports.dedup();
    let text = ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    std::fs::write("ports.new", text).unwrap();
    std::fs::rename("ports.new", "ports").unwrap();
    std::thread::sleep(Duration::from_secs(30));
    drop((tcp, tcp6, udp));
}
