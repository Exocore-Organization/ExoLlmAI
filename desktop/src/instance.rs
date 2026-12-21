use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct InstanceLock {
    path: PathBuf,
    pid: u32,
}

impl InstanceLock {
    pub fn acquire() -> io::Result<Self> {
        Self::acquire_at(lock_path()?)
    }

    pub fn acquire_at(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }

        let mut reclaimed_stale_lock = false;
        let mut file = loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let contents = fs::read_to_string(&path).ok();
                    let owner = contents
                        .as_deref()
                        .and_then(|contents| contents.trim().parse::<u32>().ok());
                    let unchanged = contents.as_ref().is_some_and(|before| {
                        fs::read_to_string(&path).is_ok_and(|after| after == *before)
                    });
                    if !reclaimed_stale_lock
                        && unchanged
                        && owner.is_some_and(|pid| !process_is_running(pid))
                        && fs::remove_file(&path).is_ok()
                    {
                        reclaimed_stale_lock = true;
                        continue;
                    }

                    let detail = owner
                        .map(|pid| format!(" (recorded process {pid})"))
                        .unwrap_or_default();
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!(
                            "native runner lock already exists{detail}: {}",
                            path.display()
                        ),
                    ));
                }
                Err(error) => return Err(error),
            }
        };

        let pid = std::process::id();
        if let Err(error) = writeln!(file, "{pid}").and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        Ok(Self { path, pid })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let still_ours = fs::read_to_string(&self.path)
            .map(|contents| contents.trim() == self.pid.to_string())
            .unwrap_or(false);
        if still_ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn process_is_running(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new("/proc").join(pid.to_string()).exists()
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

pub fn lock_path() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("EXOLLMAPI_DESKTOP_LOCK_PATH") {
        return Ok(PathBuf::from(path));
    }

    #[cfg(target_os = "windows")]
    let root = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let root = std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
    });
    #[cfg(all(unix, not(target_os = "macos")))]
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("state"))
        });

    root.map(|root| root.join("exollmai").join("desktop.lock"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not determine desktop state directory; set EXOLLMAPI_DESKTOP_LOCK_PATH",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_lock_path(label: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target")
            .join(format!("desktop-lock-test-{label}-{}", std::process::id()))
    }

    #[test]
    fn lock_is_exclusive_and_removed_after_drop() {
        let path = test_lock_path("exclusive");
        let _ = fs::remove_file(&path);

        let lock = InstanceLock::acquire_at(&path).unwrap();
        assert_eq!(
            fs::read_to_string(lock.path()).unwrap().trim(),
            std::process::id().to_string()
        );
        assert_eq!(
            InstanceLock::acquire_at(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        drop(lock);
        assert!(!path.exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn stale_lock_is_reclaimed_when_owner_has_exited() {
        let path = test_lock_path("stale");
        let _ = fs::remove_file(&path);
        fs::write(&path, "4294967295\n").unwrap();

        let lock = InstanceLock::acquire_at(&path).unwrap();
        assert_eq!(
            fs::read_to_string(lock.path()).unwrap().trim(),
            std::process::id().to_string()
        );
        drop(lock);
        assert!(!path.exists());
    }
}
