// SPDX-License-Identifier: AGPL-3.0-only

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
};

pub(super) type Pid = libc::pid_t;

struct Process {
    pid: Pid,
    session: Pid,
    group: Pid,
}

impl Process {
    fn live(pid: Pid) -> Option<Self> {
        let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
        // comm is parenthesized and may itself contain spaces, ')' or non-UTF-8.
        let end = stat.iter().rposition(|&b| b == b')')?;
        let mut fields = std::str::from_utf8(&stat[end + 1..])
            .ok()?
            .split_whitespace();
        if matches!(fields.next()?, "Z" | "X" | "x") {
            return None;
        }
        let group = fields.nth(1)?.parse().ok()?;
        let session = fields.next()?.parse().ok()?;
        Some(Self {
            pid,
            session,
            group,
        })
    }
}

fn live_processes() -> io::Result<impl Iterator<Item = Process>> {
    Ok(fs::read_dir("/proc")?
        .flatten()
        .filter_map(|entry| Process::live(entry.file_name().to_str()?.parse().ok()?)))
}

pub(super) fn has_descendants(leader: Pid) -> bool {
    live_processes()
        .map(|mut processes| {
            processes.any(|process| process.session == leader && process.pid != leader)
        })
        .unwrap_or(true)
}

pub(super) fn signal_session(leader: Pid, signal: libc::c_int) {
    // SAFETY: the supervisor owns the not-yet-reaped, positive session leader
    // PID, so its original process group cannot be recycled under this call.
    unsafe {
        libc::kill(-leader, signal);
    }
    // Terminal job control can create other process groups within the same
    // session. Pin those processes by pidfd so signaling cannot race PID reuse.
    if let Ok(processes) = live_processes() {
        for process in processes.filter(|p| p.session == leader && p.group != leader) {
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, process.pid, 0) };
            if fd < 0 {
                continue;
            }
            // SAFETY: pidfd_open returned a fresh owned file descriptor.
            let fd = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
            if unsafe { libc::getsid(process.pid) } == leader {
                unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        fd.as_raw_fd(),
                        signal,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    );
                }
            }
        }
    }
}

pub(super) fn ports(sessions: &BTreeSet<Pid>) -> BTreeMap<Pid, BTreeSet<u16>> {
    if sessions.is_empty() {
        return BTreeMap::new();
    }
    let sockets = listening_sockets();
    let mut ports = BTreeMap::<_, BTreeSet<_>>::new();
    if let Ok(processes) = live_processes() {
        for process in processes.filter(|p| sessions.contains(&p.session)) {
            let Ok(fds) = fs::read_dir(format!("/proc/{}/fd", process.pid)) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(target) = fs::read_link(fd.path()) else {
                    continue;
                };
                let Some(socket) = socket_inode(&target) else {
                    continue;
                };
                if let Some(&port) = sockets.get(&socket) {
                    ports.entry(process.session).or_default().insert(port);
                }
            }
        }
    }
    ports
}

fn socket_inode(path: &Path) -> Option<u64> {
    path.to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

fn listening_sockets() -> HashMap<u64, u16> {
    let mut sockets = HashMap::new();
    for (table, state) in [("tcp", "0A"), ("tcp6", "0A"), ("udp", "07"), ("udp6", "07")] {
        let Ok(text) = fs::read_to_string(format!("/proc/net/{table}")) else {
            continue;
        };
        sockets.extend(
            text.lines()
                .skip(1)
                .filter_map(|line| parse_socket(line, state)),
        );
    }
    sockets
}

fn parse_socket(line: &str, state: &str) -> Option<(u64, u16)> {
    let mut fields = line.split_whitespace();
    let (_, local_port) = fields.nth(1)?.rsplit_once(':')?;
    let remote = fields.next()?;
    if fields.next()? != state {
        return None;
    }
    if state == "07" && !remote.bytes().all(|b| matches!(b, b'0' | b':')) {
        return None;
    }
    let inode = fields.nth(5)?.parse().ok()?;
    let port = u16::from_str_radix(local_port, 16).ok()?;
    (port != 0 && inode != 0).then_some((inode, port))
}
