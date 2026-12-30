//! Protected storage for user secrets (tokens, cookies, extension credentials).
//!
//! Windows seals entries with DPAPI (bound to the user's logon); Linux uses the
//! desktop keyring (Secret Service or the Flatpak portal). Elsewhere it is
//! unsupported, so nothing secret is ever written in the clear.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

#[cfg(windows)]
const ENTROPY: &[u8] = b"Heronite secret v1";

#[cfg(windows)]
mod imp {
    use super::ENTROPY;
    use std::io;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: DPAPI filled `out` with a LocalAlloc'd buffer of cbData bytes.
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        // SAFETY: freed once, with the allocator DPAPI used.
        unsafe { LocalFree(out.pbData as _) };
        bytes
    }

    pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
        let (input, entropy) = (blob(data), blob(ENTROPY));
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: the blobs point at live slices for the call; `out` is written by it.
        let ok = unsafe {
            CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
        unprotect_with(data, Some(ENTROPY))
    }

    pub fn unprotect_with(data: &[u8], entropy: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let input = blob(data);
        let entropy = entropy.map(blob);
        let entropy_ptr = entropy.as_ref().map_or(std::ptr::null(), |e| e as *const CRYPT_INTEGER_BLOB);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: as in `protect`; `entropy` outlives the call.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                entropy_ptr,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(take(out))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;

    pub fn protect(_: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no protected storage on this system"))
    }

    pub fn unprotect(_: &[u8]) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no protected storage on this system"))
    }

    pub fn unprotect_with(_: &[u8], _: Option<&[u8]>) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no protected storage on this system"))
    }
}

/// `data` sealed for this Windows user.
pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    imp::protect(data)
}

/// What [`protect`] sealed, when this user sealed it on this PC.
pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    imp::unprotect(data)
}

/// What another program sealed for this Windows user with `CryptProtectData`
/// and no extra entropy (Ubisoft Connect's cache keys). Unsupported off Windows.
pub fn unprotect_foreign(data: &[u8]) -> io::Result<Vec<u8>> {
    imp::unprotect_with(data, None)
}

fn validate_key(service: &str, key: &str) -> io::Result<()> {
    if service.is_empty() || key.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "secret service and key must not be empty"));
    }
    Ok(())
}

/// Keyed secret store backed by private files sealed with [`protect`] /
/// [`unprotect`] (DPAPI on Windows).
#[derive(Debug, Clone)]
pub struct SealedFileStore {
    dir: PathBuf,
}

impl SealedFileStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Default per-user directory (`<heronite data>/secrets`).
    pub fn default_store() -> io::Result<Self> {
        let dir = crate::dirs::data("heronite")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "could not locate Heronite data directory"))?
            .join("secrets");
        Ok(Self { dir })
    }

    /// Stores `value` sealed under `(service, key)`, replacing any prior entry.
    pub fn store(&self, service: &str, key: &str, value: &[u8]) -> io::Result<()> {
        self.store_with(service, key, value, protect)
    }

    /// Loads and unseals `(service, key)`, returning `Ok(None)` when absent.
    pub fn load(&self, service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        self.load_with(service, key, unprotect)
    }

    /// Removes `(service, key)`. Succeeds if already absent.
    pub fn delete(&self, service: &str, key: &str) -> io::Result<()> {
        validate_key(service, key)?;
        let path = self.entry_path(service, key);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn store_with(&self, service: &str, key: &str, value: &[u8], seal: impl FnOnce(&[u8]) -> io::Result<Vec<u8>>) -> io::Result<()> {
        validate_key(service, key)?;
        let sealed = seal(value)?;
        std::fs::create_dir_all(&self.dir)?;
        let _ = crate::fs::make_private(&self.dir);
        let target = self.entry_path(service, key);
        write_private_atomic(&target, &sealed)
    }

    fn load_with(&self, service: &str, key: &str, unseal: impl FnOnce(&[u8]) -> io::Result<Vec<u8>>) -> io::Result<Option<Vec<u8>>> {
        validate_key(service, key)?;
        let path = self.entry_path(service, key);
        let sealed = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        unseal(&sealed).map(Some)
    }

    fn entry_path(&self, service: &str, key: &str) -> PathBuf {
        self.dir.join(format!("{}.bin", secret_digest(service, key)))
    }
}

/// Collision-free hex digest of `(service, key)` (length-prefixed so
/// `("ab", "c")` and `("a", "bc")` never collide).
fn secret_digest(service: &str, key: &str) -> String {
    let mut h = Sha256::new();
    h.update((service.len() as u64).to_le_bytes());
    h.update(service.as_bytes());
    h.update((key.len() as u64).to_le_bytes());
    h.update(key.as_bytes());
    let digest = h.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn write_private_atomic(target: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = target.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "secret path has no parent directory"))?;
    let tmp = dir.join(format!(".tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let res = (|| -> io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.flush()?;
        drop(file);
        crate::fs::make_private(&tmp)?;
        crate::fs::rename_replacing(&tmp, target)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(target_os = "linux")]
mod keyring_imp {
    use super::validate_key;
    use std::io;
    use std::sync::{Arc, OnceLock};

    // The Secret portal can prompt even to open the encrypted file. Reuse
    // the keyring opened by a user action for the rest of this session.
    static PORTAL: OnceLock<Arc<oo7::Keyring>> = OnceLock::new();

    pub(super) fn needs_portal_unlock() -> bool {
        ashpd::is_sandboxed() && PORTAL.get().is_none()
    }

    fn attrs<'a>(service: &'a str, key: &'a str) -> [(&'static str, &'a str); 3] {
        [("application", "heronite"), ("service", service), ("key", key)]
    }

    fn map_err(e: oo7::Error) -> io::Error {
        io::Error::other(e.to_string())
    }

    /// Preserve the normal interactive behaviour for sign-ins. An automatic sync
    /// must never prompt for an unlock or wait indefinitely for Secret Service.
    fn with_keyring<T, F: std::future::Future<Output = io::Result<T>>>(
        interactive: bool,
        action: impl FnOnce(Arc<oo7::Keyring>) -> F,
    ) -> io::Result<T> {
        let operation = async {
            // Keyring::new creates a missing default collection and can show a
            // password prompt before is_locked. An automatic read must only
            // open an existing collection. Sandboxed apps use the file portal.
            let keyring = if let Some(open) = PORTAL.get() {
                open.clone()
            } else if interactive {
                Arc::new(oo7::Keyring::new().await.map_err(map_err)?)
            } else if needs_portal_unlock() {
                return Err(io::ErrorKind::WouldBlock.into());
            } else {
                use oo7::dbus::Service;
                let service = Service::new().await.map_err(io::Error::other)?;
                let collection =
                    service.with_alias(Service::DEFAULT_COLLECTION).await.map_err(io::Error::other)?.ok_or(io::ErrorKind::NotFound)?;
                Arc::new(oo7::Keyring::DBus(collection))
            };
            if keyring.is_locked().await.map_err(map_err)? {
                if !interactive {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                keyring.unlock().await.map_err(map_err)?;
            }
            if interactive && ashpd::is_sandboxed() {
                return action(PORTAL.get_or_init(|| keyring).clone()).await;
            }
            action(keyring).await
        };
        let timeout = if interactive { 120 } else { 5 };
        pollster::block_on(futures_lite::future::or(operation, async {
            async_io::Timer::after(std::time::Duration::from_secs(timeout)).await;
            Err(io::ErrorKind::TimedOut.into())
        }))
    }

    pub fn store_secret(service: &str, key: &str, value: &[u8]) -> io::Result<()> {
        validate_key(service, key)?;
        with_keyring(true, |keyring| async move {
            let label = format!("{service}: {key}");
            keyring.create_item(&label, &attrs(service, key), oo7::Secret::blob(value), true).await.map_err(map_err)
        })
    }

    pub(super) fn load(service: &str, key: &str, interactive: bool) -> io::Result<Option<Vec<u8>>> {
        validate_key(service, key)?;
        with_keyring(interactive, |keyring| async move {
            let items = keyring.search_items(&attrs(service, key)).await.map_err(map_err)?;
            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };
            if item.is_locked().await.map_err(map_err)? {
                if !interactive {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                item.unlock().await.map_err(map_err)?;
            }
            let secret = item.secret().await.map_err(map_err)?;
            Ok(Some(secret.as_bytes().to_vec()))
        })
    }

    pub(super) fn delete(service: &str, key: &str, interactive: bool) -> io::Result<()> {
        validate_key(service, key)?;
        with_keyring(interactive, |keyring| async move { keyring.delete(&attrs(service, key)).await.map_err(map_err) })
    }

    pub fn load_secret(service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        load(service, key, true)
    }

    pub fn delete_secret(service: &str, key: &str) -> io::Result<()> {
        delete(service, key, true)
    }
}

#[cfg(windows)]
mod keyring_imp {
    use super::SealedFileStore;
    use std::io;

    pub fn store_secret(service: &str, key: &str, value: &[u8]) -> io::Result<()> {
        SealedFileStore::default_store()?.store(service, key, value)
    }

    pub fn load_secret(service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        SealedFileStore::default_store()?.load(service, key)
    }

    pub fn delete_secret(service: &str, key: &str) -> io::Result<()> {
        SealedFileStore::default_store()?.delete(service, key)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod keyring_imp {
    use super::validate_key;
    use std::io;

    pub fn store_secret(service: &str, key: &str, _value: &[u8]) -> io::Result<()> {
        validate_key(service, key)?;
        Err(io::Error::new(io::ErrorKind::Unsupported, "no secret store on this system"))
    }

    pub fn load_secret(service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
        validate_key(service, key)?;
        Err(io::Error::new(io::ErrorKind::Unsupported, "no secret store on this system"))
    }

    pub fn delete_secret(service: &str, key: &str) -> io::Result<()> {
        validate_key(service, key)?;
        Err(io::Error::new(io::ErrorKind::Unsupported, "no secret store on this system"))
    }
}

/// Stores `value` under `(service, key)` in the OS secret store, replacing any
/// existing secret for that pair.
pub fn store_secret(service: &str, key: &str, value: &[u8]) -> io::Result<()> {
    keyring_imp::store_secret(service, key, value)
}

/// Loads the secret stored under `(service, key)`, or `Ok(None)` when absent.
pub fn load_secret(service: &str, key: &str) -> io::Result<Option<Vec<u8>>> {
    keyring_imp::load_secret(service, key)
}

/// Deletes the secret stored under `(service, key)`. Succeeds if absent.
pub fn delete_secret(service: &str, key: &str) -> io::Result<()> {
    keyring_imp::delete_secret(service, key)
}

/// For background jobs and forms that handle a locked keyring themselves.
/// Windows DPAPI already runs without UI.
pub mod unattended {
    /// The sandbox does not have a non-interactive portal request. A user
    /// action must open the keyring before automatic reads can use it.
    pub fn needs_portal_unlock() -> bool {
        #[cfg(target_os = "linux")]
        {
            super::keyring_imp::needs_portal_unlock()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub use super::{delete_secret, load_secret};

    #[cfg(target_os = "linux")]
    pub fn load_secret(service: &str, key: &str) -> std::io::Result<Option<Vec<u8>>> {
        super::keyring_imp::load(service, key, false)
    }

    #[cfg(target_os = "linux")]
    pub fn delete_secret(service: &str, key: &str) -> std::io::Result<()> {
        super::keyring_imp::delete(service, key, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_service_or_key_is_rejected() {
        assert_eq!(validate_key("", "k").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(validate_key("svc", "").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(store_secret("", "k", b"x").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(load_secret("svc", "").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(delete_secret("", "k").unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn digest_avoids_boundary_collisions_and_path_traversal() {
        assert_ne!(secret_digest("ab", "c"), secret_digest("a", "bc"));
        let d = secret_digest("../etc/passwd", "a/b\\c");
        assert_eq!(d.len(), 64);
        assert!(d.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn sealed_file_store_round_trips_overwrites_and_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let store = SealedFileStore::new(dir.path().join("secrets"));
        let xor_seal = |b: &[u8]| Ok(b.iter().map(|x| x ^ 0x5A).collect::<Vec<u8>>());

        assert_eq!(store.load_with("ext.demo", "token", xor_seal).unwrap(), None);
        store.store_with("ext.demo", "token", b"secret-1", xor_seal).unwrap();
        let path = store.entry_path("ext.demo", "token");
        let raw = std::fs::read(&path).unwrap();
        assert_ne!(raw, b"secret-1", "must not write plaintext");
        #[cfg(unix)]
        {
            let mode = crate::fs::mode(&std::fs::metadata(&path).unwrap()).unwrap();
            assert_eq!(mode, 0o600, "secret file must be owner-only");
        }
        assert_eq!(store.load_with("ext.demo", "token", xor_seal).unwrap().as_deref(), Some(b"secret-1".as_slice()));

        store.store_with("ext.demo", "token", b"secret-2", xor_seal).unwrap();
        assert_eq!(store.load_with("ext.demo", "token", xor_seal).unwrap().as_deref(), Some(b"secret-2".as_slice()));

        store.delete("ext.demo", "token").unwrap();
        assert_eq!(store.load_with("ext.demo", "token", xor_seal).unwrap(), None);
        store.delete("ext.demo", "token").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn round_trips_and_refuses_what_it_did_not_seal() {
        let sealed = protect(b"refresh token").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"refresh"), "not in the clear");
        assert_eq!(unprotect(&sealed).unwrap(), b"refresh token");
        assert!(unprotect(b"not a blob").is_err());
        let mut broken = sealed.clone();
        let last = broken.len() - 1;
        broken[last] ^= 0xFF;
        assert!(unprotect(&broken).is_err());
    }
}
