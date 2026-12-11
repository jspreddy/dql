//! Presence-gated unwrap of the cache key.
//!
//! macOS decrypts with a Secure Enclave key, or with a keychain item whose
//! access control is user presence. Windows decrypts with a CNG key whose UI
//! policy requires consent. The private key is not exportable. The prompt is
//! the decrypt, not a check that runs before a silent read.

#[cfg(target_os = "macos")]
mod macos {
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::item::{
        ItemClass, ItemSearchOptions, KeyClass, Reference, SearchResult,
    };
    use security_framework::key::{Algorithm, GenerateKeyOptions, KeyType, SecKey, Token};
    use security_framework::passwords::{
        generic_password, set_generic_password_options, AccessControlOptions, PasswordOptions,
    };
    use security_framework_sys::base::errSecItemNotFound;

    use super::Opened;

    const ENCLAVE_LABEL: &str = "dqlrs-cache-wrap";
    const PRESENCE_SERVICE: &str = "dqlrs-cache-key-presence";
    const ACCOUNT: &str = "dqlrs";
    const ALG: Algorithm = Algorithm::ECIESEncryptionCofactorVariableIVX963SHA256AESGCM;

    pub(super) fn open_or_create(existing_wrap: Option<&[u8]>) -> Result<Opened, String> {
        match enclave_private() {
            Ok(private) => enclave_open(&private, existing_wrap),
            Err(enclave_err) => user_presence_item().map_err(|err| format!("{enclave_err}; {err}")),
        }
    }

    fn enclave_open(private: &SecKey, existing_wrap: Option<&[u8]>) -> Result<Opened, String> {
        if let Some(blob) = existing_wrap {
            let plain = private
                .decrypt_data(ALG, blob)
                .map_err(|err| format!("Secure Enclave decrypt failed ({err})"))?;
            return Ok(Opened {
                key: exact(&plain)?,
                new_wrap: None,
            });
        }
        let key = random_key()?;
        let public = private
            .public_key()
            .ok_or_else(|| "the Secure Enclave key has no public half".to_string())?;
        let wrap = public
            .encrypt_data(ALG, &key)
            .map_err(|err| format!("Secure Enclave encrypt failed ({err})"))?;
        Ok(Opened {
            key,
            new_wrap: Some(wrap),
        })
    }

    fn enclave_private() -> Result<SecKey, String> {
        if let Some(found) = find_enclave()? {
            return Ok(found);
        }
        create_enclave()
    }

    fn find_enclave() -> Result<Option<SecKey>, String> {
        let mut search = ItemSearchOptions::new();
        search
            .class(ItemClass::key())
            .key_class(KeyClass::private())
            .label(ENCLAVE_LABEL)
            .load_refs(true)
            .ignore_legacy_keychains();
        match search.search() {
            Ok(results) => {
                for result in results {
                    if let SearchResult::Ref(Reference::Key(key)) = result {
                        return Ok(Some(key));
                    }
                }
                Ok(None)
            }
            Err(err) if err.code() == errSecItemNotFound => Ok(None),
            Err(err) => Err(format!("Secure Enclave lookup failed ({err})")),
        }
    }

    fn create_enclave() -> Result<SecKey, String> {
        let flags =
            (AccessControlOptions::USER_PRESENCE | AccessControlOptions::PRIVATE_KEY_USAGE).bits();
        let access = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            flags,
        )
        .map_err(|err| format!("Secure Enclave access control failed ({err})"))?;
        let mut options = GenerateKeyOptions::default();
        options
            .set_key_type(KeyType::ec())
            .set_size_in_bits(256)
            .set_token(Token::SecureEnclave)
            .set_label(ENCLAVE_LABEL)
            .set_location(security_framework::item::Location::DataProtectionKeychain)
            .set_access_control(access);
        SecKey::new(&options).map_err(|err| format!("Secure Enclave key was not created ({err})"))
    }

    fn user_presence_item() -> Result<Opened, String> {
        let options = presence_options();
        match generic_password(options) {
            Ok(bytes) => Ok(Opened {
                key: exact(&bytes)?,
                new_wrap: None,
            }),
            Err(err) if err.code() == errSecItemNotFound => {
                let key = random_key()?;
                set_generic_password_options(&key, presence_options())
                    .map_err(|err| format!("keychain store failed ({err})"))?;
                Ok(Opened {
                    key,
                    new_wrap: None,
                })
            }
            Err(err) => Err(format!("keychain lookup failed ({err})")),
        }
    }

    fn presence_options() -> PasswordOptions {
        let mut options = PasswordOptions::new_generic_password(PRESENCE_SERVICE, ACCOUNT);
        options.set_access_control_options(AccessControlOptions::USER_PRESENCE);
        options
    }

    fn exact(bytes: &[u8]) -> Result<[u8; 32], String> {
        if bytes.len() != 32 {
            return Err("cache key is not 32 bytes".to_string());
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(bytes);
        Ok(key)
    }

    fn random_key() -> Result<[u8; 32], String> {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).map_err(|err| err.to_string())?;
        Ok(key)
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use windows::Win32::Security::Cryptography::{
        NCryptCreatePersistedKey, NCryptDecrypt, NCryptEncrypt, NCryptFinalizeKey,
        NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSetProperty,
        BCRYPT_OAEP_PADDING_INFO, BCRYPT_RSA_ALGORITHM, BCRYPT_SHA256_ALGORITHM, CERT_KEY_SPEC,
        MS_KEY_STORAGE_PROVIDER, MS_NGC_KEY_STORAGE_PROVIDER, NCRYPT_ALLOW_DECRYPT_FLAG,
        NCRYPT_FLAGS, NCRYPT_KEY_HANDLE, NCRYPT_KEY_USAGE_PROPERTY, NCRYPT_LENGTH_PROPERTY,
        NCRYPT_PAD_OAEP_FLAG, NCRYPT_PROV_HANDLE, NCRYPT_UI_POLICY, NCRYPT_UI_POLICY_PROPERTY,
        NCRYPT_UI_PROTECT_KEY_FLAG,
    };

    use super::Opened;

    const KEY_NAME: windows::core::PCWSTR = windows::core::w!("dqlrs-cache-wrap");

    pub(super) fn open_or_create(existing_wrap: Option<&[u8]>) -> Result<Opened, String> {
        let held = open_wrapping_key()?;
        if let Some(blob) = existing_wrap {
            let plain = rsa_decrypt(&held.key, blob)?;
            return Ok(Opened {
                key: exact(&plain)?,
                new_wrap: None,
            });
        }
        let cache = random_key()?;
        let wrap = rsa_encrypt(&held.key, &cache)?;
        Ok(Opened {
            key: cache,
            new_wrap: Some(wrap),
        })
    }

    struct Held {
        provider: NCRYPT_PROV_HANDLE,
        key: NCRYPT_KEY_HANDLE,
    }

    impl Drop for Held {
        fn drop(&mut self) {
            unsafe {
                if !self.key.is_invalid() {
                    let _ = NCryptFreeObject(self.key.into());
                }
                if !self.provider.is_invalid() {
                    let _ = NCryptFreeObject(self.provider.into());
                }
            }
        }
    }

    fn open_wrapping_key() -> Result<Held, String> {
        let mut errors = Vec::new();
        for provider in [MS_NGC_KEY_STORAGE_PROVIDER, MS_KEY_STORAGE_PROVIDER] {
            match provider_key(provider) {
                Ok(key) => return Ok(key),
                Err(err) => errors.push(err),
            }
        }
        Err(errors.join("; "))
    }

    fn provider_key(provider_name: windows::core::PCWSTR) -> Result<Held, String> {
        let mut provider = NCRYPT_PROV_HANDLE::default();
        unsafe { NCryptOpenStorageProvider(&mut provider, provider_name, 0) }
            .map_err(|err| format!("key storage provider failed ({err})"))?;
        let mut key = NCRYPT_KEY_HANDLE::default();
        let opened = unsafe {
            NCryptOpenKey(
                provider,
                &mut key,
                KEY_NAME,
                CERT_KEY_SPEC(0),
                NCRYPT_FLAGS(0),
            )
        };
        if opened.is_ok() && !key.is_invalid() {
            return Ok(Held { provider, key });
        }
        if let Err(err) = unsafe {
            NCryptCreatePersistedKey(
                provider,
                &mut key,
                BCRYPT_RSA_ALGORITHM,
                KEY_NAME,
                CERT_KEY_SPEC(0),
                NCRYPT_FLAGS(0),
            )
        } {
            return fail(
                provider,
                key,
                format!("could not create the cache wrapping key ({err})"),
            );
        }
        if let Err(err) = set_u32(&key, NCRYPT_LENGTH_PROPERTY, 2048) {
            return fail(provider, key, err);
        }
        if let Err(err) = set_u32(&key, NCRYPT_KEY_USAGE_PROPERTY, NCRYPT_ALLOW_DECRYPT_FLAG) {
            return fail(provider, key, err);
        }
        if let Err(err) = set_ui_policy(&key) {
            return fail(provider, key, err);
        }
        if let Err(err) = unsafe { NCryptFinalizeKey(key, NCRYPT_FLAGS(0)) } {
            return fail(
                provider,
                key,
                format!("could not store the cache wrapping key ({err})"),
            );
        }
        Ok(Held { provider, key })
    }

    fn fail(
        provider: NCRYPT_PROV_HANDLE,
        key: NCRYPT_KEY_HANDLE,
        err: String,
    ) -> Result<Held, String> {
        drop(Held { provider, key });
        Err(err)
    }

    fn set_u32(
        key: &NCRYPT_KEY_HANDLE,
        property: windows::core::PCWSTR,
        value: u32,
    ) -> Result<(), String> {
        let bytes = value.to_le_bytes();
        unsafe { NCryptSetProperty((*key).into(), property, &bytes, NCRYPT_FLAGS(0)) }
            .map_err(|err| format!("could not set the wrapping key ({err})"))
    }

    fn set_ui_policy(key: &NCRYPT_KEY_HANDLE) -> Result<(), String> {
        let policy = NCRYPT_UI_POLICY {
            dwVersion: 1,
            dwFlags: NCRYPT_UI_PROTECT_KEY_FLAG,
            pszCreationTitle: windows::core::w!("dqlrs"),
            pszFriendlyName: windows::core::w!("dqlrs cache key"),
            pszDescription: windows::core::w!("unlock the dqlrs cache key"),
        };
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&policy as *const NCRYPT_UI_POLICY).cast::<u8>(),
                std::mem::size_of::<NCRYPT_UI_POLICY>(),
            )
        };
        unsafe {
            NCryptSetProperty(
                (*key).into(),
                NCRYPT_UI_POLICY_PROPERTY,
                bytes,
                NCRYPT_FLAGS(0),
            )
        }
        .map_err(|err| format!("could not require consent for the wrapping key ({err})"))
    }

    fn rsa_encrypt(key: &NCRYPT_KEY_HANDLE, plain: &[u8]) -> Result<Vec<u8>, String> {
        rsa_op(key, plain, true)
    }

    fn rsa_decrypt(key: &NCRYPT_KEY_HANDLE, blob: &[u8]) -> Result<Vec<u8>, String> {
        rsa_op(key, blob, false)
    }

    fn rsa_op(key: &NCRYPT_KEY_HANDLE, input: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
        let pad = BCRYPT_OAEP_PADDING_INFO {
            pszAlgId: BCRYPT_SHA256_ALGORITHM,
            pbLabel: std::ptr::null_mut(),
            cbLabel: 0,
        };
        let pad_ptr = &pad as *const BCRYPT_OAEP_PADDING_INFO as *const core::ffi::c_void;
        let mut size = 0u32;
        let call = |out: Option<&mut [u8]>, size: *mut u32| {
            if encrypt {
                unsafe {
                    NCryptEncrypt(
                        *key,
                        Some(input),
                        Some(pad_ptr),
                        out,
                        size,
                        NCRYPT_PAD_OAEP_FLAG,
                    )
                }
            } else {
                unsafe {
                    NCryptDecrypt(
                        *key,
                        Some(input),
                        Some(pad_ptr),
                        out,
                        size,
                        NCRYPT_PAD_OAEP_FLAG,
                    )
                }
            }
        };
        call(None, &mut size).map_err(|err| format!("cache key wrap failed ({err})"))?;
        let mut out = vec![0u8; size as usize];
        call(Some(&mut out), &mut size)
            .map_err(|err| format!("cache key unwrap failed ({err})"))?;
        out.truncate(size as usize);
        Ok(out)
    }

    fn exact(bytes: &[u8]) -> Result<[u8; 32], String> {
        if bytes.len() != 32 {
            return Err("cache key is not 32 bytes".to_string());
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(bytes);
        Ok(key)
    }

    fn random_key() -> Result<[u8; 32], String> {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).map_err(|err| err.to_string())?;
        Ok(key)
    }
}

/// An unwrapped cache key. `new_wrap` is ciphertext the caller stores, when this
/// process created the key.
pub(crate) struct Opened {
    pub key: [u8; 32],
    pub new_wrap: Option<Vec<u8>>,
}

#[cfg(target_os = "macos")]
pub(crate) fn open_or_create(existing_wrap: Option<&[u8]>) -> Result<Opened, String> {
    macos::open_or_create(existing_wrap)
}

#[cfg(target_os = "windows")]
pub(crate) fn open_or_create(existing_wrap: Option<&[u8]>) -> Result<Opened, String> {
    windows::open_or_create(existing_wrap)
}
