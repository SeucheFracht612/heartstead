//! The folder of a world.

use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use crate::OpenError;

const DATABASE: &str = "world.db";
const LOCK: &str = "lock";

/// Removes it at the end if it is only temporary.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    is_temporary: bool,
}

impl Folder {
    /// Creates it if there is none. Whoever has the file is the only one who may write to the
    /// world. The system takes it away from a program that ends in any way.
    pub fn open(path: &Path) -> Result<(Self, File), OpenError> {
        let failed = |source| OpenError::Folder {
            path: path.to_owned(),
            source,
        };
        fs::create_dir_all(path).map_err(failed)?;
        let is_foreign = !path.join(DATABASE).exists()
            && fs::read_dir(path)
                .map_err(failed)?
                .any(|file| file.is_ok_and(|file| file.file_name() != LOCK));
        if is_foreign {
            return Err(OpenError::Foreign(path.to_owned()));
        }
        let lock = File::create(path.join(LOCK)).map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(OpenError::Open(path.to_owned())),
            Err(TryLockError::Error(source)) => return Err(failed(source)),
        }
        let folder = Self {
            path: path.to_owned(),
            is_temporary: false,
        };
        Ok((folder, lock))
    }

    /// A new one. Also removes those of programs that did not get to it themselves.
    pub fn temporary() -> Result<(Self, File), OpenError> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let all = std::env::temp_dir().join("heartstead");
        let failed = |source| OpenError::Folder {
            path: all.clone(),
            source,
        };
        fs::create_dir_all(&all).map_err(failed)?;
        // Otherwise, another program could take one that is just being made for an old one.
        let alone = File::create(all.join(LOCK)).map_err(failed)?;
        alone.lock().map_err(failed)?;
        for old in fs::read_dir(&all).map_err(failed)?.flatten() {
            let old = old.path();
            if old.is_dir() && !is_in_use(&old) {
                remove(&old);
            }
        }
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let (mut folder, lock) = Self::open(&all.join(format!("{}-{count}", process::id())))?;
        folder.is_temporary = true;
        Ok((folder, lock))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn database(&self) -> PathBuf {
        self.path.join(DATABASE)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if self.is_temporary {
            remove(&self.path);
        }
    }
}

fn is_in_use(folder: &Path) -> bool {
    File::open(folder.join(LOCK)).is_ok_and(|lock| lock.try_lock().is_err())
}

fn remove(folder: &Path) {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(folder = %folder.display(), %error, "cannot remove a temporary world");
        }
        _ => {}
    }
}
