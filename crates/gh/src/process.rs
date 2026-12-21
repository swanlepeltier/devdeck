// SPDX-License-Identifier: AGPL-3.0-only

use anyhow::{Result, bail, ensure};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const MAX_OUTPUT: u64 = 8 * 1024 * 1024;

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

pub(crate) fn run(mut command: Command, operation: &str, timeout: Duration) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| anyhow::anyhow!("could not start {operation}"))?;
    let pgid = child.id() as i32;
    let stdout = child.stdout.take().expect("stdout was piped");
    let (send, receive) = mpsc::sync_channel(1);
    let deadline = Instant::now() + timeout;
    let result = (|| {
        thread::Builder::new()
            .spawn(move || {
                let mut data = Vec::new();
                let result = stdout.take(MAX_OUTPUT + 1).read_to_end(&mut data);
                let _ = send.send(result.map(|_| data));
            })
            .map_err(|_| anyhow::anyhow!("could not read {operation} output"))?;
        let output = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| anyhow::anyhow!("{operation} did not complete within the time limit"))?
            .map_err(|_| anyhow::anyhow!("could not read {operation} output"))?;
        ensure!(
            output.len() as u64 <= MAX_OUTPUT,
            "{operation} exceeded its output limit"
        );
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(output),
                Ok(Some(_)) => bail!("{operation} failed"),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Ok(None) => bail!("{operation} did not complete within the time limit"),
                Err(_) => bail!("could not wait for {operation}"),
            }
        }
    })();
    if result.is_err() {
        // Linux kill with a negative PID targets the process group created above.
        // SIGKILL also stops subprocesses holding the stdout pipe open.
        unsafe { kill(-pgid, 9) };
        let _ = child.wait();
    }
    result
}

pub(crate) fn command(program: &str, network_protocols: &str) -> Command {
    let mut command = Command::new(program);
    // Never resolve executables through entries relative to a project directory.
    if let Some(path) = std::env::var_os("PATH") {
        let absolute = std::env::split_paths(&path).filter(|entry| entry.is_absolute());
        if let Ok(path) = std::env::join_paths(absolute) {
            command.env(
                "PATH",
                if path.is_empty() {
                    "/usr/bin:/bin".into()
                } else {
                    path
                },
            );
        }
    }
    // Clear routing/trace overrides, including inherited GIT_CONFIG_* values.
    for (key, _) in std::env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(key);
        }
    }
    let config = [
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("core.untrackedCache", "false"),
        ("core.attributesFile", "/dev/null"),
        ("core.fileMode", "true"),
        ("core.trustctime", "true"),
        ("core.checkStat", "default"),
        ("core.protectHFS", "true"),
        ("core.protectNTFS", "true"),
        ("core.ignoreStat", "false"),
        ("core.sparseCheckout", "false"),
        ("submodule.recurse", "false"),
        ("fetch.recurseSubmodules", "false"),
        ("fetch.prune", "false"),
        ("fetch.pruneTags", "false"),
        ("credential.helper", ""),
        ("credential.interactive", "false"),
        ("http.followRedirects", "false"),
        ("http.sslVerify", "true"),
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
        ("color.ui", "never"),
    ];
    command.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (key, value)) in config.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{i}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    command
        .env_remove("GH_DEBUG")
        .env_remove("GH_REPO")
        .env_remove("GH_FORCE_TTY")
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("NO_COLOR", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/bin/false")
        .env("GIT_SSH_COMMAND", "ssh")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GIT_PAGER", "cat")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_ALLOW_PROTOCOL", network_protocols);
    command
}
