// SPDX-License-Identifier: AGPL-3.0-only

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, ReadDir};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

// Linux UAPI flags from asm/fcntl.h and asm-generic/fcntl.h.
const O_PATH: i32 = if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) {
    1 << 24
} else {
    1 << 21
};
const O_NOFOLLOW: i32 = if cfg!(any(
    target_arch = "arm",
    target_arch = "aarch64",
    target_arch = "m68k",
    target_arch = "powerpc",
    target_arch = "powerpc64"
)) {
    1 << 15
} else {
    1 << 17
};

pub(crate) const MANIFEST_LIMIT: u64 = 256 * 1024;
const METADATA_LIMIT: u64 = 8 * 1024 * 1024;

/// A pinned directory. Children are opened individually without following symlinks.
pub(crate) struct Dir(File);

impl Dir {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        let path: PathBuf = root.components().collect();
        let file = open_metadata(&path).context("could not open project root")?;
        ensure!(
            file.metadata()?.is_dir(),
            "project root must be a directory, not a symlink"
        );
        Ok(Self(file))
    }

    pub(crate) fn subdir(&self, relative: &str) -> Result<Self> {
        let mut directory = Self(self.0.try_clone()?);
        if relative != "." {
            for part in relative.split('/') {
                let file = open_metadata(&directory.child(part))
                    .context("directory does not exist or cannot be accessed")?;
                ensure!(
                    file.metadata()?.is_dir(),
                    "path must refer to a directory, not a symlink"
                );
                directory = Self(file);
            }
        }
        Ok(directory)
    }

    pub(crate) fn child(&self, name: impl AsRef<OsStr>) -> PathBuf {
        let name = Path::new(name.as_ref());
        // Every caller passes one normal component, never a repository-provided path.
        assert!(
            matches!(
                name.components().next(),
                Some(std::path::Component::Normal(_))
            ) && name.file_name() == Some(name.as_os_str())
        );
        fd_path(&self.0).join(name)
    }

    pub(crate) fn read(&self, name: &str, limit: u64) -> Result<Option<String>> {
        let file = match open_metadata(&self.child(name)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "expected a regular file, not a link"
        );
        ensure!(metadata.len() <= limit, "file exceeds size limit");
        // Reopen the exact inode already checked. Never open special files for I/O.
        let mut text = String::new();
        File::open(fd_path(&file))?
            .take(limit + 1)
            .read_to_string(&mut text)?;
        ensure!(text.len() as u64 <= limit, "file exceeds size limit");
        Ok(Some(text))
    }

    pub(crate) fn metadata_text(&self, name: &str) -> Option<String> {
        self.read(name, METADATA_LIMIT).ok().flatten()
    }

    pub(crate) fn regular(&self, name: &str) -> Result<bool> {
        match fs::symlink_metadata(self.child(name)) {
            Ok(metadata) => {
                ensure!(
                    metadata.is_file() && metadata.nlink() == 1,
                    "expected a regular file, not a link"
                );
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn entries(&self) -> io::Result<ReadDir> {
        fs::read_dir(fd_path(&self.0))
    }

    pub(crate) fn name(&self) -> Option<String> {
        let path = fs::read_link(fd_path(&self.0)).ok()?;
        Some(path.file_name()?.to_string_lossy().into_owned())
    }
}

fn fd_path(file: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
}

fn open_metadata(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_NOFOLLOW)
        .open(path)
}

// Reject any spelling that could introduce navigation or platform-specific roots.
pub(crate) fn safe_relative(path: &str, allow_dot: bool) -> bool {
    (allow_dot && path == ".")
        || (!path.contains(['\\', ':'])
            && !path.chars().any(char::is_control)
            && path
                .split('/')
                .all(|part| !part.is_empty() && !matches!(part, "." | "..")))
}

pub(crate) fn env_filename(name: &str) -> bool {
    name == ".env"
        || (!name.contains('/')
            && safe_relative(name, false)
            && name
                .strip_prefix(".env.")
                .is_some_and(|suffix| !suffix.is_empty()))
}
