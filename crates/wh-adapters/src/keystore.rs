//! Where this machine keeps its two secrets: the database key and the
//! signing key. The keychain is the default; a file store exists for Linux
//! hosts without a keychain and for tests.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub trait Keystore: Send + Sync {
    fn name(&self) -> &'static str;
    fn get(&self, item: &str) -> Result<Option<String>>;
    fn set(&self, item: &str, value: &str) -> Result<()>;
}

/// Return the stored secret, creating it with `make` on first use.
pub fn get_or_create(ks: &dyn Keystore, item: &str, make: impl FnOnce() -> String) -> Result<String> {
    if let Some(v) = ks.get(item)? {
        return Ok(v);
    }
    let v = make();
    ks.set(item, &v)?;
    Ok(v)
}

/// Secrets as files readable only by the owner.
pub struct FileKeystore {
    dir: PathBuf,
}

impl FileKeystore {
    pub fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }
}

impl Keystore for FileKeystore {
    fn name(&self) -> &'static str {
        "file"
    }

    fn get(&self, item: &str) -> Result<Option<String>> {
        match std::fs::read_to_string(self.dir.join(item)) {
            Ok(s) => Ok(Some(s.trim().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("reading key file"),
        }
    }

    fn set(&self, item: &str, value: &str) -> Result<()> {
        use std::io::Write;
        std::fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(self.dir.join(item))?;
            f.write_all(value.as_bytes())?;
        }
        #[cfg(not(unix))]
        std::fs::File::create(self.dir.join(item))?.write_all(value.as_bytes())?;
        Ok(())
    }
}

/// The macOS login keychain. Items are named for the data directory they
/// belong to, so two installs on one account do not share keys.
#[cfg(target_os = "macos")]
pub struct Keychain {
    account_prefix: String,
}

/// The name the keys are filed under. It is the daemon's first name and stays
/// as it is: renaming it would leave every machine unable to find its own keys.
#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.wheelhouse.wheelhoused";

#[cfg(target_os = "macos")]
impl Keychain {
    pub fn new(home: &Path) -> Self {
        Self { account_prefix: home.display().to_string() }
    }
}

#[cfg(target_os = "macos")]
impl Keystore for Keychain {
    fn name(&self) -> &'static str {
        "keychain"
    }

    fn get(&self, item: &str) -> Result<Option<String>> {
        let account = format!("{}#{item}", self.account_prefix);
        match security_framework::passwords::get_generic_password(SERVICE, &account) {
            Ok(bytes) => Ok(Some(String::from_utf8(bytes).context("keychain item is not text")?)),
            // errSecItemNotFound
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(anyhow::anyhow!("keychain: {e}")),
        }
    }

    fn set(&self, item: &str, value: &str) -> Result<()> {
        let account = format!("{}#{item}", self.account_prefix);
        security_framework::passwords::set_generic_password(SERVICE, &account, value.as_bytes())
            .map_err(|e| anyhow::anyhow!("keychain: {e}"))
    }
}

/// A keystore that asks the store beneath it for each item once and
/// remembers the answer, a refusal included. The keychain can stop to ask the
/// person for permission, and a read that waits on them must not happen in
/// the middle of serving requests: the daemon reads what it needs as it
/// starts, and every later read is answered from memory.
pub struct Remembered {
    inner: Box<dyn Keystore>,
    seen: std::sync::Mutex<std::collections::HashMap<String, std::result::Result<Option<String>, String>>>,
}

impl Remembered {
    pub fn new(inner: Box<dyn Keystore>) -> Self {
        Self { inner, seen: Default::default() }
    }
}

impl Keystore for Remembered {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn get(&self, item: &str) -> Result<Option<String>> {
        let mut seen = self.seen.lock().unwrap();
        if let Some(v) = seen.get(item) {
            return v.clone().map_err(|e| anyhow::anyhow!("{e} (restart the daemon to try again)"));
        }
        let got = self.inner.get(item);
        seen.insert(item.to_string(), got.as_ref().map(|v| v.clone()).map_err(|e| format!("{e:#}")));
        got
    }

    fn set(&self, item: &str, value: &str) -> Result<()> {
        let mut seen = self.seen.lock().unwrap();
        self.inner.set(item, value)?;
        seen.insert(item.to_string(), Ok(Some(value.to_string())));
        Ok(())
    }
}

/// Open the keystore named in the configuration: "keychain" or "file".
pub fn open(kind: &str, home: &Path) -> Result<Box<dyn Keystore>> {
    let store: Box<dyn Keystore> = match kind {
        "file" => Box::new(FileKeystore::new(&home.join("keys"))),
        #[cfg(target_os = "macos")]
        "keychain" => Box::new(Keychain::new(home)),
        #[cfg(not(target_os = "macos"))]
        "keychain" => anyhow::bail!("no keychain backend on this platform yet; set keystore = \"file\""),
        other => anyhow::bail!("unknown keystore \"{other}\""),
    };
    Ok(Box::new(Remembered::new(store)))
}

pub fn default_kind() -> &'static str {
    if cfg!(target_os = "macos") {
        "keychain"
    } else {
        "file"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Counting(Arc<AtomicUsize>, FileKeystore);

    impl Keystore for Counting {
        fn name(&self) -> &'static str {
            "counting"
        }
        fn get(&self, item: &str) -> Result<Option<String>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            self.1.get(item)
        }
        fn set(&self, item: &str, value: &str) -> Result<()> {
            self.1.set(item, value)
        }
    }

    #[test]
    fn each_item_is_read_from_the_store_once() {
        let dir = std::env::temp_dir().join(format!("wh-keystore-{}", std::process::id()));
        let reads = Arc::new(AtomicUsize::new(0));
        let ks = Remembered::new(Box::new(Counting(reads.clone(), FileKeystore::new(&dir))));
        assert_eq!(ks.get("a").unwrap(), None);
        assert_eq!(ks.get("a").unwrap(), None);
        ks.set("a", "one").unwrap();
        assert_eq!(ks.get("a").unwrap().as_deref(), Some("one"));
        assert_eq!(ks.get("b").unwrap(), None);
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
