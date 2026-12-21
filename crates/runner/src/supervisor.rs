// SPDX-License-Identifier: AGPL-3.0-only

use crate::{
    Runtime,
    output::{Filter, Patterns},
    procfs,
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, ExitStatus},
    sync::{atomic::Ordering, mpsc::SyncSender},
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(15);
const TERM_GRACE: Duration = Duration::from_millis(500);
const KILL_GRACE: Duration = Duration::from_millis(250);
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

pub(super) fn run(
    runtime: &Runtime,
    cwd: &Path,
    script: &str,
    vars: BTreeMap<String, String>,
    patterns: &Patterns,
    ready: &SyncSender<Result<procfs::Pid>>,
) {
    let (mut child, mut master) = match spawn(cwd, script, vars) {
        Ok(process) => process,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let pid = child.id() as procfs::Pid;
    if ready.send(Ok(pid)).is_err() {
        runtime.stop.store(true, Ordering::Release);
    }
    let mut stopping = None;
    let mut buffer = [0u8; 8192];
    let mut terminal_open = true;
    let mut filter = Filter::default();
    loop {
        drain(
            runtime,
            &mut master,
            &mut buffer,
            &mut terminal_open,
            &mut filter,
            patterns,
        );
        let exited = match child_exited(pid) {
            Ok(exited) => exited,
            // An external reaper removed the child. Its numeric group ID is no
            // longer anchored, so don't risk sending signals to a recycled ID.
            Err(_) => break,
        };
        if exited || runtime.stop.load(Ordering::Acquire) {
            let now = Instant::now();
            let since = *stopping.get_or_insert_with(|| {
                procfs::signal_session(pid, libc::SIGTERM);
                now
            });
            if exited && !procfs::has_descendants(pid) {
                // Close the race with a final fork in the original group
                // before reaping the leader and releasing the group ID.
                procfs::signal_session(pid, libc::SIGKILL);
                break;
            }
            if now.duration_since(since) >= TERM_GRACE {
                procfs::signal_session(pid, libc::SIGKILL);
                if exited && now.duration_since(since) >= TERM_GRACE + KILL_GRACE {
                    break;
                }
            }
        }
        thread::sleep(TICK);
    }
    // Publish the exit only after the PTY tail has been consumed.
    drain(
        runtime,
        &mut master,
        &mut buffer,
        &mut terminal_open,
        &mut filter,
        patterns,
    );
    let tail = filter.push(patterns, &[], true);
    let mut snapshot = runtime.snapshot.lock().unwrap();
    snapshot.append(&tail);
    snapshot.exit = Some(child.wait().ok().map(exit_code).unwrap_or(1));
}

fn drain(
    runtime: &Runtime,
    master: &mut File,
    buffer: &mut [u8],
    open: &mut bool,
    filter: &mut Filter,
    patterns: &Patterns,
) {
    // A busy child must not starve cancellation or exit handling.
    for _ in 0..16 {
        if !*open {
            break;
        }
        match master.read(buffer) {
            Ok(0) => *open = false,
            Ok(n) => {
                let bytes = filter.push(patterns, &buffer[..n], false);
                runtime.snapshot.lock().unwrap().append(&bytes);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => (),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
            // Linux PTY masters return EIO when their last slave closes.
            Err(_) => *open = false,
        }
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

fn child_exited(pid: libc::pid_t) -> io::Result<bool> {
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: info is writable and waitid initializes it on success. On no
        // state change, Linux leaves si_pid zero (also initialized above).
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(unsafe { info.assume_init().si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn spawn(cwd: &Path, script: &str, vars: BTreeMap<String, String>) -> Result<(Child, File)> {
    let (master, slave) = open_terminal().context("cannot open terminal")?;
    // Keep the approved script out of the process argument list. This file
    // has no name in the project's filesystem and remains private until exec.
    let mut script_fd =
        owned_fd(unsafe { libc::memfd_create(c"devdeck-command".as_ptr(), libc::MFD_CLOEXEC) })
            .context("cannot create terminal script")?;
    script_fd
        .write_all(script.as_bytes())
        .context("cannot prepare terminal script")?;
    let fd = script_fd.as_raw_fd();
    let mut cmd = Command::new("/bin/sh");
    cmd.arg(format!("/proc/self/fd/{fd}"))
        .current_dir(cwd)
        .env_clear()
        .env(
            "PATH",
            env::var_os("PATH").unwrap_or_else(|| DEFAULT_PATH.into()),
        )
        .env("TERM", "xterm")
        .env("LANG", "C.UTF-8")
        .envs(env::var_os("HOME").map(|home| ("HOME", home)))
        .envs(vars)
        .stdin(
            slave
                .try_clone()
                .context("cannot configure terminal input")?,
        )
        .stdout(
            slave
                .try_clone()
                .context("cannot configure terminal output")?,
        )
        .stderr(slave);
    // SAFETY: pre_exec runs only simple async-signal-safe libc operations in
    // the forked child. fd stays open in the parent until spawn returns.
    unsafe {
        cmd.pre_exec(move || {
            check(libc::setsid())?;
            check(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0))?;
            let mut mask = MaybeUninit::<libc::sigset_t>::uninit();
            check(libc::sigemptyset(mask.as_mut_ptr()))?;
            check(libc::sigprocmask(
                libc::SIG_SETMASK,
                mask.as_ptr(),
                std::ptr::null_mut(),
            ))?;
            if libc::signal(libc::SIGTERM, libc::SIG_DFL) == libc::SIG_ERR
                || libc::signal(libc::SIGHUP, libc::SIG_DFL) == libc::SIG_ERR
            {
                return Err(io::Error::last_os_error());
            }
            check(libc::fcntl(fd, libc::F_SETFD, 0))?;
            Ok(())
        });
    }
    Ok((
        cmd.spawn().context("cannot launch terminal command")?,
        master,
    ))
}

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn owned_fd(fd: libc::c_int) -> io::Result<File> {
    // SAFETY: caller passes a fresh fd returned by an fd-creating syscall.
    Ok(unsafe { File::from_raw_fd(check(fd)?) })
}

fn open_terminal() -> io::Result<(File, File)> {
    // SAFETY: successful calls return fresh, close-on-exec file descriptors.
    unsafe {
        let master = owned_fd(libc::posix_openpt(
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK,
        ))?;
        let fd = master.as_raw_fd();
        check(libc::grantpt(fd))?;
        check(libc::unlockpt(fd))?;
        let slave = owned_fd(libc::ioctl(
            fd,
            libc::TIOCGPTPEER,
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        ))?;
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        check(libc::ioctl(slave.as_raw_fd(), libc::TIOCSWINSZ, &size))?;
        Ok((master, slave))
    }
}
