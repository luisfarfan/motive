//! Secrets for connectors. Tokens and client secrets live in the login
//! Keychain under an opaque `ct_<uuid>` reference; stream keys are written to
//! the same Keychain service the secure sheet uses (`kc_<uuid>`, exact v2
//! destination binding) and can never be read back from Rust.
use std::ffi::{CStr, CString, c_char};

pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // Volatile so the store is not optimised away before the buffer is freed.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

/// Plaintext held only inside a connector worker. No Clone, Serialize or
/// Display; Debug prints nothing useful. This type is never placed in a
/// Command, a reply, a status document or an error.
pub struct Secret(Vec<u8>);
impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
    pub fn from_string(text: String) -> Self {
        Self(text.into_bytes())
    }
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
    /// Tokens and keys here are ASCII; anything else is treated as empty.
    pub fn expose_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

pub fn valid_token_ref(value: &str) -> bool {
    value
        .strip_prefix("ct_")
        .is_some_and(|uuid| crate::core::output::valid_credential_ref(&format!("kc_{uuid}")))
}
/// The secure sheet's policy for a stream key: 1-512 ASCII alphanumerics or `-_.~`.
pub fn valid_stream_key(key: &[u8]) -> bool {
    (1..=512).contains(&key.len())
        && key
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(b))
}

pub trait Vault: Send + Sync {
    fn store_token(&self, binding: &str, secret: &Secret) -> anyhow::Result<String>;
    fn replace_token(&self, reference: &str, binding: &str, secret: &Secret) -> anyhow::Result<()>;
    fn load_token(&self, reference: &str, binding: &str) -> anyhow::Result<Secret>;
    /// Write-only: returns the opaque `kc_` reference, and no method reads it back.
    fn store_stream_key(&self, binding: &str, key: &Secret) -> anyhow::Result<String>;
    fn delete(&self, reference: &str, binding: &str) -> anyhow::Result<()>;
}

unsafe extern "C" {
    fn motive_connector_secret_store(
        kind: i32,
        binding: *const c_char,
        secret: *const u8,
        length: usize,
        reference: *mut c_char,
    ) -> i32;
    fn motive_connector_secret_replace(
        reference: *const c_char,
        binding: *const c_char,
        secret: *const u8,
        length: usize,
    ) -> i32;
    fn motive_connector_secret_load(
        reference: *const c_char,
        binding: *const c_char,
        secret: *mut *mut u8,
        length: *mut usize,
    ) -> i32;
    fn motive_connector_secret_delete(reference: *const c_char, binding: *const c_char) -> i32;
    fn motive_connector_buffer_free(bytes: *mut u8, length: usize);
}

fn keychain(code: i32) -> anyhow::Result<()> {
    anyhow::ensure!(
        code == 0,
        "{}",
        match code {
            1 => "CONNECTOR_SECRET_MISSING",
            2 => "CONNECTOR_KEYCHAIN_ACCESS_DENIED",
            4 => "CONNECTOR_SECRET_INVALID",
            5 => "CONNECTOR_SECRET_BINDING_MISMATCH",
            6 => "CREDENTIAL_SIGNED_IDENTITY_REQUIRED",
            _ => "CONNECTOR_KEYCHAIN_UNAVAILABLE",
        }
    );
    Ok(())
}

pub struct KeychainVault;
impl KeychainVault {
    fn store(kind: i32, binding: &str, secret: &Secret) -> anyhow::Result<String> {
        let binding = CString::new(binding)?;
        let mut reference = [0 as c_char; 40];
        keychain(unsafe {
            motive_connector_secret_store(
                kind,
                binding.as_ptr(),
                secret.expose().as_ptr(),
                secret.expose().len(),
                reference.as_mut_ptr(),
            )
        })?;
        Ok(unsafe { CStr::from_ptr(reference.as_ptr()) }
            .to_str()?
            .to_owned())
    }
}
impl Vault for KeychainVault {
    fn store_token(&self, binding: &str, secret: &Secret) -> anyhow::Result<String> {
        let reference = Self::store(0, binding, secret)?;
        anyhow::ensure!(
            valid_token_ref(&reference),
            "CONNECTOR_KEYCHAIN_UNAVAILABLE"
        );
        Ok(reference)
    }
    fn replace_token(&self, reference: &str, binding: &str, secret: &Secret) -> anyhow::Result<()> {
        let (reference, binding) = (CString::new(reference)?, CString::new(binding)?);
        keychain(unsafe {
            motive_connector_secret_replace(
                reference.as_ptr(),
                binding.as_ptr(),
                secret.expose().as_ptr(),
                secret.expose().len(),
            )
        })
    }
    fn load_token(&self, reference: &str, binding: &str) -> anyhow::Result<Secret> {
        anyhow::ensure!(valid_token_ref(reference), "CONNECTOR_SECRET_INVALID");
        let (reference, binding) = (CString::new(reference)?, CString::new(binding)?);
        let (mut bytes, mut length) = (std::ptr::null_mut(), 0usize);
        keychain(unsafe {
            motive_connector_secret_load(
                reference.as_ptr(),
                binding.as_ptr(),
                &mut bytes,
                &mut length,
            )
        })?;
        let secret = Secret::new(unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec());
        unsafe { motive_connector_buffer_free(bytes, length) };
        Ok(secret)
    }
    fn store_stream_key(&self, binding: &str, key: &Secret) -> anyhow::Result<String> {
        anyhow::ensure!(
            valid_stream_key(key.expose()),
            "STREAM_KEY_FORMAT_UNSUPPORTED"
        );
        let reference = Self::store(1, binding, key)?;
        anyhow::ensure!(
            crate::core::output::valid_credential_ref(&reference),
            "CONNECTOR_KEYCHAIN_UNAVAILABLE"
        );
        Ok(reference)
    }
    fn delete(&self, reference: &str, binding: &str) -> anyhow::Result<()> {
        let (reference, binding) = (CString::new(reference)?, CString::new(binding)?);
        keychain(unsafe { motive_connector_secret_delete(reference.as_ptr(), binding.as_ptr()) })
    }
}

/// Test-only vault with the same contract: opaque references, exact binding,
/// and no way to read a stream key except the explicit test inspector.
#[cfg(test)]
pub mod memory {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct MemoryVault {
        items: Mutex<BTreeMap<String, (String, Vec<u8>)>>,
        next: Mutex<u64>,
        pub fail_store: std::sync::atomic::AtomicBool,
    }
    impl MemoryVault {
        fn add(&self, prefix: &str, binding: &str, secret: &Secret) -> anyhow::Result<String> {
            anyhow::ensure!(
                !self.fail_store.load(std::sync::atomic::Ordering::Relaxed),
                "CREDENTIAL_SIGNED_IDENTITY_REQUIRED"
            );
            let mut next = self.next.lock().unwrap();
            *next += 1;
            let reference = format!("{prefix}00000000-0000-4000-8000-{:012x}", *next);
            self.items.lock().unwrap().insert(
                reference.clone(),
                (binding.into(), secret.expose().to_vec()),
            );
            Ok(reference)
        }
        /// What a test asserts was stored; production has no equivalent.
        pub fn inspect(&self, reference: &str) -> Option<(String, String)> {
            self.items
                .lock()
                .unwrap()
                .get(reference)
                .map(|(binding, bytes)| (binding.clone(), String::from_utf8_lossy(bytes).into()))
        }
        pub fn references(&self) -> Vec<String> {
            self.items.lock().unwrap().keys().cloned().collect()
        }
    }
    impl Vault for MemoryVault {
        fn store_token(&self, binding: &str, secret: &Secret) -> anyhow::Result<String> {
            self.add("ct_", binding, secret)
        }
        fn replace_token(
            &self,
            reference: &str,
            binding: &str,
            secret: &Secret,
        ) -> anyhow::Result<()> {
            let mut items = self.items.lock().unwrap();
            let item = items
                .get_mut(reference)
                .ok_or_else(|| anyhow::anyhow!("CONNECTOR_SECRET_MISSING"))?;
            anyhow::ensure!(item.0 == binding, "CONNECTOR_SECRET_BINDING_MISMATCH");
            item.1 = secret.expose().to_vec();
            Ok(())
        }
        fn load_token(&self, reference: &str, binding: &str) -> anyhow::Result<Secret> {
            anyhow::ensure!(valid_token_ref(reference), "CONNECTOR_SECRET_INVALID");
            let items = self.items.lock().unwrap();
            let item = items
                .get(reference)
                .ok_or_else(|| anyhow::anyhow!("CONNECTOR_SECRET_MISSING"))?;
            anyhow::ensure!(item.0 == binding, "CONNECTOR_SECRET_BINDING_MISMATCH");
            Ok(Secret::new(item.1.clone()))
        }
        fn store_stream_key(&self, binding: &str, key: &Secret) -> anyhow::Result<String> {
            anyhow::ensure!(
                valid_stream_key(key.expose()),
                "STREAM_KEY_FORMAT_UNSUPPORTED"
            );
            self.add("kc_", binding, key)
        }
        fn delete(&self, reference: &str, binding: &str) -> anyhow::Result<()> {
            let mut items = self.items.lock().unwrap();
            let item = items
                .get(reference)
                .ok_or_else(|| anyhow::anyhow!("CONNECTOR_SECRET_MISSING"))?;
            anyhow::ensure!(item.0 == binding, "CONNECTOR_SECRET_BINDING_MISMATCH");
            items.remove(reference);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_and_key_policy_match_the_secure_sheet() {
        assert!(valid_token_ref("ct_12345678-1234-1234-1234-123456789abc"));
        for value in [
            "kc_12345678-1234-1234-1234-123456789abc",
            "ct_12345678-1234-1234-1234-123456789ABC",
            "ct_",
            "token",
        ] {
            assert!(!valid_token_ref(value), "{value}");
        }
        assert!(valid_stream_key(b"live_123_AbC-d.e~f"));
        for key in [
            &b""[..],
            b"key?sign=1",
            b"key&x",
            b"a b",
            "clavé".as_bytes(),
        ] {
            assert!(!valid_stream_key(key));
        }
        assert!(!valid_stream_key(&[b'a'; 513]));
        assert_eq!(
            format!("{:?}", Secret::from_string("hunter2".into())),
            "Secret(<redacted>)"
        );
    }
}
