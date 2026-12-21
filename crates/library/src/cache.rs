//! Provider replies kept on disk, so looking at a model again spares the
//! provider's rate limit. Only metadata replies are kept (never downloads,
//! link requests, logins, or searches); a broken entry is a miss, never an
//! error. Entries older than the cache's age are removed as new ones come.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Where replies are kept and how old a kept one may be.
#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
    max_age: Duration,
    /// Whether kept replies answer; when not, new replies are still kept.
    read: bool,
}

impl Cache {
    pub fn new(dir: PathBuf, max_age: Duration, read: bool) -> Self {
        Self { dir, max_age, read }
    }

    /// `$XDG_CACHE_HOME/slicecraft/library`, else `~/.cache/…`.
    pub fn user_dir() -> Option<PathBuf> {
        let env = |name| std::env::var_os(name).filter(|v| !v.is_empty());
        let base = env("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
        Some(base.join("slicecraft").join("library"))
    }

    /// One file per provider and request: everything that tells replies
    /// apart hashed. `DefaultHasher` may change between Rust releases; a
    /// changed hash is only a miss.
    fn path(&self, provider: &str, key: &[&str]) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        self.dir
            .join(provider)
            .join(format!("{:016x}.json", hasher.finish()))
    }

    fn fresh(&self, path: &Path) -> bool {
        fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age <= self.max_age)
    }

    pub fn get(&self, provider: &str, key: &[&str]) -> Option<String> {
        let path = self.path(provider, key);
        (self.read && self.fresh(&path))
            .then(|| fs::read_to_string(&path).ok())
            .flatten()
    }

    pub fn put(&self, provider: &str, key: &[&str], reply: &str) {
        let path = self.path(provider, key);
        let dir = path.parent().unwrap_or(&self.dir);
        let _ = private_dir(dir).and_then(|()| {
            for old in fs::read_dir(dir)?.flatten() {
                if !self.fresh(&old.path()) {
                    let _ = fs::remove_file(old.path());
                }
            }
            let (part, mut file) = unique_part(&path)?;
            file.write_all(reply.as_bytes())?;
            fs::rename(&part, &path)
        });
    }
}

/// A new file beside `path`, created only if nothing is there (never
/// through a planted link), named for this process and call.
pub(crate) fn unique_part(path: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = path.with_file_name(format!(".{name}.{}-{n}.part", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok((part.clone(), options.open(&part)?))
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn scratch(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("slicecraft-cache-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn replies_are_kept_per_request_until_they_are_too_old() {
        let dir = scratch("keep");
        let cache = Cache::new(dir.clone(), Duration::from_secs(60), true);
        assert_eq!(cache.get("p", &["GET", "u"]), None);
        cache.put("p", &["GET", "u"], "{\"a\":1}");
        assert_eq!(cache.get("p", &["GET", "u"]).as_deref(), Some("{\"a\":1}"));
        assert_eq!(cache.get("p", &["GET", "v"]), None);
        assert_eq!(cache.get("q", &["GET", "u"]), None);
        // Writing only: kept, not read.
        let writing = Cache::new(dir.clone(), Duration::from_secs(60), false);
        assert_eq!(writing.get("p", &["GET", "u"]), None);
        let file = cache.path("p", &["GET", "u"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Too old: not read, and removed when another reply is kept.
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        assert_eq!(cache.get("p", &["GET", "u"]), None);
        cache.put("p", &["GET", "w"], "{}");
        assert!(!file.exists());
        assert_eq!(fs::read_dir(dir.join("p")).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
