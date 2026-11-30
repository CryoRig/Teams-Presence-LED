//! Selects where the bridge keeps `config.json` and its single-instance lock.
//!
//! Default: `%LOCALAPPDATA%\TeamsPresenceBridge\`. Portable mode (a `config.portable.json` next to the
//! exe) uses that file and additionally locks the exe directory. Without a usable AppData directory the
//! legacy exe-directory files are used.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "TeamsPresenceBridge";
pub const CONFIG_FILE: &str = "config.json";
pub const PORTABLE_CONFIG_FILE: &str = "config.portable.json";
pub const LOCK_FILE: &str = ".bridge.lock";
const MIGRATION_TMP_FILE: &str = "config.json.migrate.tmp";

const ERROR_SHARING_VIOLATION: i32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMode {
    AppData,
    Portable,
    /// AppData unusable; legacy `config.json` and `.bridge.lock` next to the exe.
    LegacyFallback,
}

#[derive(Debug)]
pub enum StorageError {
    AlreadyRunning {
        lock_path: PathBuf,
    },
    Lock {
        lock_path: PathBuf,
        source: io::Error,
    },
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StorageError::AlreadyRunning { lock_path } => {
                write!(f, "another instance holds {}", lock_path.display())
            }
            StorageError::Lock { lock_path, source } => {
                write!(
                    f,
                    "cannot create lock file {} ({})",
                    lock_path.display(),
                    source
                )
            }
        }
    }
}

impl std::error::Error for StorageError {}

#[derive(Debug, PartialEq, Eq)]
pub enum MigrationOutcome {
    NotNeeded,
    Migrated,
    /// Migrated, but the legacy file could not be deleted; AppData stays authoritative.
    MigratedSourceKept,
    /// Migration failed; the legacy file is untouched and is used for this run.
    Failed,
}

#[derive(Debug)]
pub struct Storage {
    pub mode: StorageMode,
    pub config_path: PathBuf,
    pub migration: MigrationOutcome,
    /// Exclusive handles; dropping them releases the single-instance locks.
    _locks: Vec<File>,
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn appdata_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|base| PathBuf::from(base).join(APP_DIR_NAME))
}

/// Acquires the locks and selects (and if needed migrates) the config file.
pub fn resolve(exe_dir: &Path, appdata_dir: Option<&Path>) -> Result<Storage, StorageError> {
    let portable_config = exe_dir.join(PORTABLE_CONFIG_FILE);
    let legacy_config = exe_dir.join(CONFIG_FILE);
    let exe_lock = exe_dir.join(LOCK_FILE);

    let appdata = match appdata_dir {
        Some(dir) => prepare_appdata(dir)?.map(|lock| (dir, lock)),
        None => {
            eprintln!("[Storage] LOCALAPPDATA is not set.");
            None
        }
    };

    let Some((appdata_dir, appdata_lock)) = appdata else {
        let lock = acquire_lock(&exe_lock, true)?;
        let config_path = if portable_config.exists() {
            portable_config
        } else {
            legacy_config
        };
        eprintln!(
            "[Storage] AppData unavailable; falling back to {} and {}. This cannot detect an instance locked only in AppData.",
            config_path.display(),
            exe_lock.display()
        );
        return Ok(Storage {
            mode: StorageMode::LegacyFallback,
            config_path,
            migration: MigrationOutcome::NotNeeded,
            _locks: vec![lock],
        });
    };

    let mut locks = vec![appdata_lock];

    if portable_config.exists() {
        // On error the AppData lock in `locks` is dropped and released.
        locks.push(acquire_lock(&exe_lock, true)?);
        eprintln!(
            "[Storage] Portable mode: using {}",
            portable_config.display()
        );
        return Ok(Storage {
            mode: StorageMode::Portable,
            config_path: portable_config,
            migration: MigrationOutcome::NotNeeded,
            _locks: locks,
        });
    }

    // Guard against an older build that only locks the exe directory; never create the file here.
    if exe_lock.exists() {
        match acquire_lock(&exe_lock, false) {
            Ok(lock) => locks.push(lock),
            Err(e @ StorageError::AlreadyRunning { .. }) => return Err(e),
            Err(e) => eprintln!("[Storage] Ignoring legacy lock: {}", e),
        }
    }

    let appdata_config = appdata_dir.join(CONFIG_FILE);
    let migration = migrate_legacy_config(&legacy_config, &appdata_config);
    let config_path = if migration == MigrationOutcome::Failed {
        legacy_config
    } else {
        appdata_config
    };
    eprintln!("[Storage] Using {}", config_path.display());
    Ok(Storage {
        mode: StorageMode::AppData,
        config_path,
        migration,
        _locks: locks,
    })
}

/// Returns the AppData lock, or `None` when the directory cannot be used.
fn prepare_appdata(dir: &Path) -> Result<Option<File>, StorageError> {
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("[Storage] Cannot create {}: {}", dir.display(), e);
        return Ok(None);
    }
    match acquire_lock(&dir.join(LOCK_FILE), true) {
        Ok(lock) => Ok(Some(lock)),
        Err(e @ StorageError::AlreadyRunning { .. }) => Err(e),
        Err(e) => {
            eprintln!("[Storage] {}", e);
            Ok(None)
        }
    }
}

/// The lock is the exclusive open handle; the file itself carries no meaning.
fn acquire_lock(path: &Path, create: bool) -> Result<File, StorageError> {
    let mut opts = OpenOptions::new();
    if create {
        opts.read(true).write(true).create(true);
    } else {
        // Read access is enough for a share-mode-0 handle and works on read-only folders.
        opts.read(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0);
    }
    opts.open(path).map_err(|source| {
        if source.raw_os_error() == Some(ERROR_SHARING_VIOLATION) {
            StorageError::AlreadyRunning {
                lock_path: path.to_path_buf(),
            }
        } else {
            StorageError::Lock {
                lock_path: path.to_path_buf(),
                source,
            }
        }
    })
}

/// Moves a legacy exe-directory config into AppData. Never overwrites an existing destination.
pub fn migrate_legacy_config(legacy: &Path, dest: &Path) -> MigrationOutcome {
    if !legacy.exists() {
        return MigrationOutcome::NotNeeded;
    }

    if dest.exists() {
        // Finish an earlier migration whose cleanup failed, but only if nothing changed since.
        match (fs::read(legacy), fs::read(dest)) {
            (Ok(a), Ok(b)) if a == b => match fs::remove_file(legacy) {
                Ok(()) => eprintln!(
                    "[Storage] Removed migrated legacy config {}",
                    legacy.display()
                ),
                Err(e) => eprintln!(
                    "[Storage] Still cannot remove migrated legacy config {}: {}",
                    legacy.display(),
                    e
                ),
            },
            (Ok(_), Ok(_)) => eprintln!(
                "[Storage] Ignoring {} because {} already exists and differs.",
                legacy.display(),
                dest.display()
            ),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!(
                    "[Storage] Cannot compare legacy config with {}: {}",
                    dest.display(),
                    e
                )
            }
        }
        return MigrationOutcome::NotNeeded;
    }

    let tmp = dest.with_file_name(MIGRATION_TMP_FILE);
    match copy_and_verify(legacy, dest, &tmp) {
        Ok(()) => {}
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            // `dest` did not exist before (checked above, under the AppData lock).
            if dest.exists() {
                let _ = fs::remove_file(dest);
            }
            eprintln!(
                "[Storage] Config migration from {} failed ({}); keeping the original and using it for this run.",
                legacy.display(),
                e
            );
            return MigrationOutcome::Failed;
        }
    }

    match fs::remove_file(legacy) {
        Ok(()) => {
            eprintln!(
                "[Storage] Migrated {} to {}",
                legacy.display(),
                dest.display()
            );
            MigrationOutcome::Migrated
        }
        Err(e) => {
            eprintln!(
                "[Storage] Migrated config to {} but could not remove {} ({}); the AppData copy is used.",
                dest.display(),
                legacy.display(),
                e
            );
            MigrationOutcome::MigratedSourceKept
        }
    }
}

fn copy_and_verify(src: &Path, dest: &Path, tmp: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = fs::read(src)?;
    {
        let mut f = File::create(tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, dest)?;
    if fs::read(dest)? != bytes {
        return Err("copied config does not match the original".into());
    }
    crate::config::load_config(dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, save_config};

    struct Dirs {
        _root: tempfile::TempDir,
        exe: PathBuf,
        appdata: PathBuf,
    }

    fn dirs() -> Dirs {
        let root = tempfile::tempdir().unwrap();
        let exe = root.path().join("exe");
        let appdata = root.path().join("local").join(APP_DIR_NAME);
        fs::create_dir_all(&exe).unwrap();
        Dirs {
            _root: root,
            exe,
            appdata,
        }
    }

    fn valid_config_bytes(brightness: u8) -> Vec<u8> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("c.json");
        save_config(
            &path,
            &Config {
                brightness,
                ..Config::default()
            },
        )
        .unwrap();
        fs::read(path).unwrap()
    }

    #[test]
    fn appdata_is_default_and_defaults_are_left_to_the_loader() {
        let d = dirs();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.mode, StorageMode::AppData);
        assert_eq!(s.config_path, d.appdata.join(CONFIG_FILE));
        assert_eq!(s.migration, MigrationOutcome::NotNeeded);
        // AppData mode must not create the exe-directory lock.
        assert!(!d.exe.join(LOCK_FILE).exists());
    }

    #[test]
    fn portable_config_takes_precedence_and_is_not_touched() {
        let d = dirs();
        let legacy = valid_config_bytes(10);
        fs::write(d.exe.join(PORTABLE_CONFIG_FILE), b"portable").unwrap();
        fs::write(d.exe.join(CONFIG_FILE), &legacy).unwrap();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.mode, StorageMode::Portable);
        assert_eq!(s.config_path, d.exe.join(PORTABLE_CONFIG_FILE));
        assert_eq!(
            fs::read(d.exe.join(PORTABLE_CONFIG_FILE)).unwrap(),
            b"portable"
        );
        assert_eq!(fs::read(d.exe.join(CONFIG_FILE)).unwrap(), legacy);
        assert!(!d.appdata.join(CONFIG_FILE).exists());
    }

    #[test]
    fn valid_legacy_config_migrates_byte_for_byte() {
        let d = dirs();
        let legacy = valid_config_bytes(42);
        fs::write(d.exe.join(CONFIG_FILE), &legacy).unwrap();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.migration, MigrationOutcome::Migrated);
        assert_eq!(s.config_path, d.appdata.join(CONFIG_FILE));
        assert_eq!(fs::read(d.appdata.join(CONFIG_FILE)).unwrap(), legacy);
        assert!(!d.exe.join(CONFIG_FILE).exists());
        assert!(!d.appdata.join(MIGRATION_TMP_FILE).exists());
    }

    #[test]
    fn existing_appdata_config_is_never_overwritten() {
        let d = dirs();
        fs::create_dir_all(&d.appdata).unwrap();
        let current = valid_config_bytes(1);
        let legacy = valid_config_bytes(2);
        fs::write(d.appdata.join(CONFIG_FILE), &current).unwrap();
        fs::write(d.exe.join(CONFIG_FILE), &legacy).unwrap();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.config_path, d.appdata.join(CONFIG_FILE));
        assert_eq!(fs::read(d.appdata.join(CONFIG_FILE)).unwrap(), current);
        assert_eq!(fs::read(d.exe.join(CONFIG_FILE)).unwrap(), legacy);
    }

    #[test]
    fn identical_leftover_legacy_config_is_cleaned_up_later() {
        let d = dirs();
        fs::create_dir_all(&d.appdata).unwrap();
        let bytes = valid_config_bytes(7);
        fs::write(d.appdata.join(CONFIG_FILE), &bytes).unwrap();
        fs::write(d.exe.join(CONFIG_FILE), &bytes).unwrap();
        resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert!(!d.exe.join(CONFIG_FILE).exists());
        assert_eq!(fs::read(d.appdata.join(CONFIG_FILE)).unwrap(), bytes);
    }

    #[test]
    fn invalid_legacy_config_is_kept_and_migration_retried() {
        let d = dirs();
        fs::write(d.exe.join(CONFIG_FILE), b"{ not json").unwrap();
        // Stale temp file from an interrupted earlier run.
        fs::create_dir_all(&d.appdata).unwrap();
        fs::write(d.appdata.join(MIGRATION_TMP_FILE), b"partial").unwrap();

        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.migration, MigrationOutcome::Failed);
        assert_eq!(s.config_path, d.exe.join(CONFIG_FILE));
        assert_eq!(fs::read(d.exe.join(CONFIG_FILE)).unwrap(), b"{ not json");
        assert!(!d.appdata.join(CONFIG_FILE).exists());
        assert!(!d.appdata.join(MIGRATION_TMP_FILE).exists());
        drop(s);

        let fixed = valid_config_bytes(9);
        fs::write(d.exe.join(CONFIG_FILE), &fixed).unwrap();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.migration, MigrationOutcome::Migrated);
        assert_eq!(fs::read(d.appdata.join(CONFIG_FILE)).unwrap(), fixed);
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_legacy_config_is_kept() {
        let d = dirs();
        let legacy = d.exe.join(CONFIG_FILE);
        fs::write(&legacy, valid_config_bytes(3)).unwrap();
        let _holder = acquire_lock(&legacy, false).unwrap();
        assert_eq!(
            migrate_legacy_config(&legacy, &d.appdata.join(CONFIG_FILE)),
            MigrationOutcome::Failed
        );
        assert!(legacy.exists());
        assert!(!d.appdata.join(CONFIG_FILE).exists());
    }

    #[cfg(windows)]
    #[test]
    fn failed_source_delete_keeps_appdata_authoritative() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        let d = dirs();
        fs::create_dir_all(&d.appdata).unwrap();
        let legacy = d.exe.join(CONFIG_FILE);
        let dest = d.appdata.join(CONFIG_FILE);
        let bytes = valid_config_bytes(5);
        fs::write(&legacy, &bytes).unwrap();
        // Allows reading but not deleting the legacy file.
        let holder = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&legacy)
            .unwrap();

        assert_eq!(
            migrate_legacy_config(&legacy, &dest),
            MigrationOutcome::MigratedSourceKept
        );
        assert_eq!(fs::read(&dest).unwrap(), bytes);

        // AppData edits made before cleanup succeeds must survive a later launch.
        let edited = valid_config_bytes(6);
        fs::write(&dest, &edited).unwrap();
        drop(holder);
        assert_eq!(
            migrate_legacy_config(&legacy, &dest),
            MigrationOutcome::NotNeeded
        );
        assert_eq!(fs::read(&dest).unwrap(), edited);
        assert!(legacy.exists());
    }

    #[cfg(windows)]
    #[test]
    fn second_instance_is_rejected_in_appdata_and_portable_modes() {
        let d = dirs();
        let first = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert!(matches!(
            resolve(&d.exe, Some(&d.appdata)),
            Err(StorageError::AlreadyRunning { .. })
        ));
        drop(first);

        fs::write(d.exe.join(PORTABLE_CONFIG_FILE), b"{}").unwrap();
        let first = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(first.mode, StorageMode::Portable);
        assert!(matches!(
            resolve(&d.exe, Some(&d.appdata)),
            Err(StorageError::AlreadyRunning { .. })
        ));
        // A fallback-mode instance of the same portable copy is blocked by the exe-directory lock.
        assert!(matches!(
            resolve(&d.exe, None),
            Err(StorageError::AlreadyRunning { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn portable_lock_failure_releases_appdata_lock() {
        let d = dirs();
        fs::write(d.exe.join(PORTABLE_CONFIG_FILE), b"{}").unwrap();
        let old_build = acquire_lock(&d.exe.join(LOCK_FILE), true).unwrap();
        assert!(matches!(
            resolve(&d.exe, Some(&d.appdata)),
            Err(StorageError::AlreadyRunning { .. })
        ));
        // The AppData lock must not be left held by the failed attempt.
        drop(acquire_lock(&d.appdata.join(LOCK_FILE), true).unwrap());
        drop(old_build);
    }

    #[cfg(windows)]
    #[test]
    fn legacy_exe_lock_held_by_older_build_blocks_appdata_mode() {
        let d = dirs();
        let old_build = acquire_lock(&d.exe.join(LOCK_FILE), true).unwrap();
        assert!(matches!(
            resolve(&d.exe, Some(&d.appdata)),
            Err(StorageError::AlreadyRunning { .. })
        ));
        drop(old_build);
        assert_eq!(
            resolve(&d.exe, Some(&d.appdata)).unwrap().mode,
            StorageMode::AppData
        );
    }

    #[test]
    fn unusable_appdata_falls_back_to_exe_directory() {
        let d = dirs();
        // A file where the AppData directory should be makes it unusable.
        fs::create_dir_all(d.appdata.parent().unwrap()).unwrap();
        fs::write(&d.appdata, b"not a dir").unwrap();
        let s = resolve(&d.exe, Some(&d.appdata)).unwrap();
        assert_eq!(s.mode, StorageMode::LegacyFallback);
        assert_eq!(s.config_path, d.exe.join(CONFIG_FILE));
        assert!(d.exe.join(LOCK_FILE).exists());

        let s2 = resolve(&d.exe, None);
        #[cfg(windows)]
        assert!(matches!(s2, Err(StorageError::AlreadyRunning { .. })));
        drop((s, s2));
    }
}
