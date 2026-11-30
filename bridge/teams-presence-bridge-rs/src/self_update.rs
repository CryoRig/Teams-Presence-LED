//! Replaces the running bridge executable with a verified release build and restarts it.
//!
//! Windows cannot overwrite a running exe but can rename it. The new build is written next to it as
//! `<exe>.new`, the running exe is renamed to `<exe>.old`, and `.new` takes its place. The path stays
//! the same, so autostart and portable mode keep working. The next instance deletes `.old`.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

/// Passed to the restarted exe so it waits for the previous instance to release its locks.
pub const POST_UPDATE_ARG: &str = "--post-update";

const CLEANUP_ATTEMPTS: u32 = 20;
const CLEANUP_RETRY_INTERVAL: Duration = Duration::from_millis(500);

static RESTART_EXE: OnceLock<PathBuf> = OnceLock::new();

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(exe.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Puts `new_bytes` in place of `exe`. On error the original exe is left (or put back) in place.
pub fn install(exe: &Path, new_bytes: &[u8]) -> io::Result<()> {
    let new = sibling(exe, ".new");
    let old = sibling(exe, ".old");

    // A leftover from an earlier update would make the rename below fail.
    remove_if_exists(&old)?;
    if let Err(e) = write_synced(&new, new_bytes) {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = fs::rename(exe, &old) {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    if let Err(e) = fs::rename(&new, exe) {
        if let Err(restore) = fs::rename(&old, exe) {
            eprintln!(
                "[SelfUpdate] Could not restore {} from {}: {}",
                exe.display(),
                old.display(),
                restore
            );
        }
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    Ok(())
}

/// Removes files left by an update. The old exe stays locked until the previous process has exited,
/// so this retries for a while; call it from a background thread.
pub fn cleanup_leftovers(exe: &Path) {
    let _ = remove_if_exists(&sibling(exe, ".new"));
    let old = sibling(exe, ".old");
    for attempt in 1..=CLEANUP_ATTEMPTS {
        match remove_if_exists(&old) {
            Ok(()) => return,
            Err(e) if attempt == CLEANUP_ATTEMPTS => {
                eprintln!("[SelfUpdate] Could not remove {}: {}", old.display(), e)
            }
            Err(_) => thread::sleep(CLEANUP_RETRY_INTERVAL),
        }
    }
}

/// Marks `exe` to be started once this process has shut down and released its locks.
pub fn request_restart(exe: PathBuf) {
    let _ = RESTART_EXE.set(exe);
}

pub fn restart_if_requested() {
    if let Some(exe) = RESTART_EXE.get() {
        match Command::new(exe).arg(POST_UPDATE_ARG).spawn() {
            Ok(_) => eprintln!("[SelfUpdate] Restarted {}", exe.display()),
            Err(e) => eprintln!("[SelfUpdate] Could not restart {}: {}", exe.display(), e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_swaps_exe_and_keeps_old_copy_until_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("TeamsPresenceBridge.exe");
        fs::write(&exe, b"old build").unwrap();
        // A stale .old from an earlier update must not block the next one.
        fs::write(sibling(&exe, ".old"), b"older build").unwrap();

        install(&exe, b"new build").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new build");
        assert_eq!(fs::read(sibling(&exe, ".old")).unwrap(), b"old build");
        assert!(!sibling(&exe, ".new").exists());

        cleanup_leftovers(&exe);
        assert!(!sibling(&exe, ".old").exists());
        assert_eq!(fs::read(&exe).unwrap(), b"new build");
    }

    #[test]
    fn failed_install_leaves_no_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("missing.exe");
        assert!(install(&exe, b"new build").is_err());
        assert!(!sibling(&exe, ".new").exists());
        assert!(!sibling(&exe, ".old").exists());
        assert!(!exe.exists());
    }

    #[cfg(windows)]
    #[test]
    fn locked_stale_old_copy_aborts_before_touching_exe() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("TeamsPresenceBridge.exe");
        fs::write(&exe, b"current").unwrap();
        let old = sibling(&exe, ".old");
        fs::write(&old, b"still running").unwrap();
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&old)
            .unwrap();

        assert!(install(&exe, b"new build").is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"current");
        assert!(!sibling(&exe, ".new").exists());
    }
}
