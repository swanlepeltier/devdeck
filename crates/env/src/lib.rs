// SPDX-License-Identifier: AGPL-3.0-only

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File, Metadata, OpenOptions},
    hash::{BuildHasher, RandomState},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::Mutex,
};

// These are predeclared in the workspace. dotenvy's parser expands variables.
use {dotenvy as _, regex as _};

mod syntax;
#[cfg(test)]
mod tests;

const MAX_FILE: u64 = 1024 * 1024;
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
struct Keys<'a> {
    keys: Vec<&'a str>,
    ignored: bool,
    tracked: bool,
}

pub fn keys(root: &Path, relative: &str) -> Result<Value> {
    let target = Target::open(root, relative)?;
    let (text, _) = target.read()?.context("environment file does not exist")?;
    let entries = syntax::parse(&text)?;
    let (ignored, tracked) = git_flags(&target.root, relative)?;
    Ok(serde_json::to_value(Keys {
        keys: entries.keys().copied().collect(),
        ignored,
        tracked,
    })?)
}

pub fn reveal(root: &Path, relative: &str, key: &str) -> Result<String> {
    ensure!(syntax::valid_key(key), "invalid environment key");
    load(root, relative)?
        .remove(key)
        .context("environment key not found")
}

pub fn load(root: &Path, relative: &str) -> Result<BTreeMap<String, String>> {
    let (text, _) = Target::open(root, relative)?
        .read()?
        .context("environment file does not exist")?;
    Ok(syntax::parse(&text)?
        .into_iter()
        .map(|(key, entry)| (key.to_owned(), entry.value))
        .collect())
}

pub fn set(root: &Path, relative: &str, key: &str, value: &str) -> Result<()> {
    ensure!(syntax::valid_key(key), "invalid environment key");
    ensure!(
        !value.contains('\0'),
        "environment value contains a NUL byte"
    );
    ensure!(
        (value.len() as u64) <= MAX_FILE,
        "environment value exceeds size limit"
    );
    let _lock = WRITE_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("environment writer unavailable"))?;
    let target = Target::open(root, relative)?;
    let (mut text, original) = match target.read()? {
        Some((text, metadata)) => (text, Some(metadata)),
        None => (String::new(), None),
    };
    let span = syntax::parse(&text)?.remove(key).map(|entry| entry.span);
    let quoted = syntax::quote(value);
    if let Some(span) = span {
        text.replace_range(span, &quoted);
    } else {
        let newline = match text.find('\n') {
            Some(i) if text[..i].ends_with('\r') => "\r\n",
            _ => "\n",
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(newline);
        }
        text.push_str(key);
        text.push('=');
        text.push_str(&quoted);
        text.push_str(newline);
    }
    ensure!(
        (text.len() as u64) <= MAX_FILE,
        "environment file exceeds size limit"
    );
    target.replace(&text, original.as_ref())
}

// Linux UAPI flags. Open each component by descriptor; never traverse a
// caller-controlled symlink or open a FIFO/device for reading.
#[cfg(any(target_arch = "sparc", target_arch = "sparc64"))]
const O_PATH: i32 = 0x1000000;
#[cfg(not(any(target_arch = "sparc", target_arch = "sparc64")))]
const O_PATH: i32 = 0x200000;
#[cfg(any(
    target_arch = "arm",
    target_arch = "aarch64",
    target_arch = "powerpc",
    target_arch = "powerpc64",
    target_arch = "csky",
    target_arch = "m68k"
))]
const O_NOFOLLOW: i32 = 0x8000;
#[cfg(not(any(
    target_arch = "arm",
    target_arch = "aarch64",
    target_arch = "powerpc",
    target_arch = "powerpc64",
    target_arch = "csky",
    target_arch = "m68k"
)))]
const O_NOFOLLOW: i32 = 0x20000;

fn fd_path(file: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
}

fn open_path(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_NOFOLLOW)
        .open(path)
}

fn open_directory(path: &Path) -> Result<File> {
    let dir = open_path(path).context("cannot open environment directory")?;
    ensure!(
        dir.metadata()
            .context("cannot inspect environment directory")?
            .is_dir(),
        "unsafe environment directory"
    );
    Ok(dir)
}

struct Target<'a> {
    root: File,
    parent: File,
    name: &'a str,
}

impl<'a> Target<'a> {
    fn open(root: &Path, relative: &'a str) -> Result<Self> {
        let mut parts = relative.rsplit('/');
        let name = parts.next().unwrap_or_default();
        ensure!(
            name == ".env"
                || name
                    .strip_prefix(".env.")
                    .is_some_and(|suffix| !suffix.is_empty()),
            "invalid environment filename"
        );
        ensure!(
            !relative.contains('\0') && parts.clone().all(|part| !matches!(part, "" | "." | "..")),
            "unsafe environment path"
        );

        let root_path = std::path::absolute(root).context("cannot locate environment root")?;
        let mut directory = open_directory(Path::new("/"))?;
        for component in root_path.components() {
            match component {
                Component::RootDir => (),
                Component::Normal(part) => {
                    directory = open_directory(&fd_path(&directory).join(part))?
                }
                _ => bail!("unsafe environment root"),
            }
        }
        let mut parent = directory
            .try_clone()
            .context("cannot retain environment directory")?;
        if let Some((parents, _)) = relative.rsplit_once('/') {
            for part in parents.split('/') {
                parent = open_directory(&fd_path(&parent).join(part))?;
            }
        }
        Ok(Self {
            root: directory,
            parent,
            name,
        })
    }

    fn locate(&self) -> Result<Option<(File, Metadata)>> {
        let handle = match open_path(&fd_path(&self.parent).join(self.name)) {
            Ok(handle) => handle,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).context("cannot locate environment file"),
        };
        let metadata = handle
            .metadata()
            .context("cannot inspect environment file")?;
        ensure!(metadata.is_file(), "unsafe environment file");
        Ok(Some((handle, metadata)))
    }

    fn read(&self) -> Result<Option<(String, Metadata)>> {
        let Some((handle, metadata)) = self.locate()? else {
            return Ok(None);
        };
        let file =
            File::open(fd_path(&handle)).context("cannot open environment file for reading")?;
        let mut text = String::new();
        file.take(MAX_FILE + 1)
            .read_to_string(&mut text)
            .context("cannot read environment file")?;
        ensure!(
            (text.len() as u64) <= MAX_FILE,
            "environment file exceeds size limit"
        );
        Ok(Some((text, metadata)))
    }

    fn replace(&self, text: &str, original: Option<&Metadata>) -> Result<()> {
        let directory = fd_path(&self.parent);
        let dest = directory.join(self.name);
        let mut temp;
        let mut file = loop {
            let nonce = RandomState::new().hash_one(std::process::id());
            temp = directory.join(format!(".devdeck-env-{nonce:016x}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
            {
                Ok(file) => break file,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err).context("cannot create environment file replacement"),
            }
        };
        let result = (|| -> Result<()> {
            file.write_all(text.as_bytes())
                .context("cannot write environment file replacement")?;
            file.sync_all()
                .context("cannot sync environment file replacement")?;
            if let Some(original) = original {
                let (_, current) = self
                    .locate()?
                    .context("environment file changed during update")?;
                ensure!(
                    original.dev() == current.dev()
                        && original.ino() == current.ino()
                        && original.ctime() == current.ctime()
                        && original.ctime_nsec() == current.ctime_nsec(),
                    "environment file changed during update"
                );
                fs::rename(&temp, &dest).context("cannot replace environment file")?;
            } else {
                // Like rename, but cannot overwrite an entry created since the read.
                fs::hard_link(&temp, &dest).context("cannot install environment file")?;
            }
            Ok(())
        })();
        let _ = fs::remove_file(&temp);
        result
    }
}

fn git_flags(root: &File, relative: &str) -> Result<(bool, bool)> {
    let directory = fd_path(root);
    let run = |args: &[&str]| -> Result<ExitStatus> {
        let mut git = Command::new("git");
        git.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_OPTIONAL_LOCKS", "0");
        for key in ["HOME", "XDG_CONFIG_HOME"] {
            if let Some(value) = env::var_os(key) {
                git.env(key, value);
            }
        }
        git.current_dir(&directory)
            .args([
                "--no-pager",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("could not inspect Git environment file status")
    };
    if !run(&["rev-parse", "--show-toplevel"])?.success() {
        return Ok((false, false));
    }
    // Report the ignore rule independently of tracked status (e.g. after add -f).
    let ignored = run(&["check-ignore", "--quiet", "--no-index", "--", relative])?;
    let tracked = run(&[
        "--literal-pathspecs",
        "ls-files",
        "--error-unmatch",
        "--",
        relative,
    ])?;
    ensure!(
        matches!(ignored.code(), Some(0 | 1)) && matches!(tracked.code(), Some(0 | 1)),
        "could not determine Git environment file status"
    );
    Ok((ignored.success(), tracked.success()))
}
