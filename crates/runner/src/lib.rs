// SPDX-License-Identifier: AGPL-3.0-only

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

// Predeclared dependencies. Linux-specific PTY setup and waitid semantics are
// needed to keep process group IDs anchored until shutdown completes.
use {portable_pty as _, regex as _};

mod output;
mod procfs;
mod supervisor;
#[cfg(test)]
mod tests;

const SCROLLBACK_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub struct Manager {
    jobs: Mutex<Jobs>,
}

#[derive(Default)]
struct Jobs {
    next_id: u64,
    entries: BTreeMap<u64, Arc<Job>>,
}

struct Job {
    pid: procfs::Pid,
    label: String,
    runtime: Arc<Runtime>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Runtime {
    stop: AtomicBool,
    snapshot: Mutex<Snapshot>,
}

#[derive(Default)]
struct Snapshot {
    exit: Option<i32>,
    output: VecDeque<u8>,
}

impl Snapshot {
    fn append(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(SCROLLBACK_BYTES)..];
        let excess = (self.output.len() + bytes.len()).saturating_sub(SCROLLBACK_BYTES);
        self.output.drain(..excess);
        self.output.extend(bytes);
        // Eviction can land inside the first UTF-8 character.
        while self.output.front().is_some_and(|b| b & 0xc0 == 0x80) {
            self.output.pop_front();
        }
    }
}

impl Job {
    fn cancel(&self) {
        self.runtime.stop.store(true, Ordering::Release);
    }

    fn join(&self) -> Result<()> {
        if let Some(worker) = self.worker.lock().unwrap().take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("terminal supervisor stopped unexpectedly"))?;
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Entry<'a> {
    id: u64,
    label: &'a str,
    running: bool,
    ports: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit: Option<i32>,
}

impl Manager {
    pub fn start(
        &self,
        label: &str,
        cwd: &Path,
        exec: &str,
        vars: BTreeMap<String, String>,
    ) -> Result<u64> {
        ensure!(
            !exec.trim().is_empty() && !exec.contains('\0'),
            "invalid terminal command"
        );
        ensure!(
            vars.iter().all(|(key, value)| !key.is_empty()
                && !key.contains(['\0', '='])
                && !value.contains('\0')),
            "invalid terminal environment"
        );
        let patterns = output::Patterns::new(vars.values());
        let label = output::Filter::default().push(&patterns, label.as_bytes(), true);
        let label = String::from_utf8_lossy(&label).into_owned();
        let mut jobs = self.jobs.lock().unwrap();
        let id = jobs
            .next_id
            .checked_add(1)
            .context("terminal IDs exhausted")?;
        let cwd = cwd.to_owned();
        let script = exec.to_owned();
        let runtime = Arc::new(Runtime::default());
        let (ready, started) = mpsc::sync_channel(0);
        let shared = Arc::clone(&runtime);
        let worker = thread::Builder::new()
            .name("devdeck-pty".into())
            .spawn(move || supervisor::run(&shared, &cwd, &script, vars, &patterns, &ready))
            .context("cannot start terminal supervisor")?;
        let pid = match started.recv() {
            Ok(Ok(pid)) => pid,
            Ok(Err(err)) => {
                let _ = worker.join();
                return Err(err);
            }
            Err(err) => {
                let _ = worker.join();
                return Err(err).context("terminal supervisor could not start");
            }
        };
        jobs.next_id = id;
        jobs.entries.insert(
            id,
            Arc::new(Job {
                pid,
                label,
                runtime,
                worker: Mutex::new(Some(worker)),
            }),
        );
        Ok(id)
    }

    pub fn stop(&self, id: u64) -> Result<()> {
        let job = self.job(id)?;
        job.cancel();
        job.join()
    }

    pub fn shutdown(&self) {
        let jobs = self.jobs.lock().unwrap();
        for job in jobs.entries.values() {
            job.cancel();
        }
        for job in jobs.entries.values() {
            let _ = job.join();
        }
    }

    pub fn list(&self) -> Value {
        let jobs: Vec<_> = self
            .jobs
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|(&id, job)| (id, Arc::clone(job)))
            .collect();
        let sessions: BTreeSet<_> = jobs
            .iter()
            .filter(|(_, job)| job.runtime.snapshot.lock().unwrap().exit.is_none())
            .map(|(_, job)| job.pid)
            .collect();
        let ports = procfs::ports(&sessions);
        let entries: Vec<_> = jobs
            .iter()
            .map(|(id, job)| {
                let exit = job.runtime.snapshot.lock().unwrap().exit;
                let running = exit.is_none();
                let ports = if running {
                    ports.get(&job.pid).into_iter().flatten().copied().collect()
                } else {
                    Vec::new()
                };
                Entry {
                    id: *id,
                    label: &job.label,
                    running,
                    ports,
                    exit,
                }
            })
            .collect();
        serde_json::to_value(entries).expect("terminal metadata is serializable")
    }

    pub fn logs(&self, id: u64) -> Result<String> {
        let job = self.job(id)?;
        let snapshot = job.runtime.snapshot.lock().unwrap();
        let bytes: Vec<_> = snapshot.output.iter().copied().collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn job(&self, id: u64) -> Result<Arc<Job>> {
        self.jobs
            .lock()
            .unwrap()
            .entries
            .get(&id)
            .cloned()
            .context("unknown terminal ID")
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
