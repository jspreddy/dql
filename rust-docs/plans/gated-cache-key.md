# Gated cache key

The cache key stays sealed. A prompt inside `dqlrs` that then reads an already
unlocked store does not seal it. Touch ID and Windows Hello gate a hardware key
that never leaves the chip. `dqlrs` uses that key once per process to unwrap the
32-byte cache key, then holds the cache key in memory until the process exits.
Another process that wants the same wrapped blob has to pass the same gesture.

## What is stored

The cache key seals table and result caches (AES-256-GCM). It is not an AWS
credential and it is not the MCP token. The token is only a hash.

Generate the cache key once. Wrap it. Store the wrapped blob in a `0600` file
(`cache.key.wrap` under the dqlrs config folder, or `%LOCALAPPDATA%\dqlrs` on
Windows). On the first cache use in a process, unwrap once into the existing
in-memory slot. Do not touch the store again in that process.

Do not copy an old cache key into the new wrap. Those bytes were readable by
any process of this user. The first successful unwrap mints a new cache key when
no wrap exists yet, and deletes the old copies (the raw `cache.key` file, the
`dqlrs-cache-key` and `dqlrs-cache-key-protected` keychain items, the Secret
Service `kind=cache-key` item, and the DPAPI blob). Caches sealed with the old
key miss until they are written again. A miss is already how a bad seal is
treated.

## macOS

Prefer a Secure Enclave P-256 key (`SecKeyCreateRandomKey`,
`kSecAttrTokenIDSecureEnclave`) in the data-protection keychain, with access
control `kSecAccessControlUserPresence` and `kSecAccessControlPrivateKeyUsage`.
Encrypt the cache key to the public key with ECIES. That does not prompt.
Decrypt with the private key. That prompts for Touch ID or the login password,
and the private key is not exportable.

The data-protection keychain requires a signed binary. The enclave item is not
the cache key. Another process that reads it cannot decipher the cache. The
cache key is the ciphertext in `cache.key.wrap`. Decrypting that file with the
enclave key prompts. If the person approves the prompt for that process, it
receives the cache key.

When enclave key creation fails, store the cache key itself as a generic
password whose access control is `kSecAccessControlUserPresence`
(`dqlrs-cache-key-presence`). Every read prompts, including a read by another
program. There is no silent `security find-generic-password` path. Once the
person approves, the reader has the cache key in the clear and can decipher the
cache. Do not lock the login keychain after the read. That would lock every
other app. The item itself is the lock.

`SecKeychainAddGenericPassword` cannot express user presence. Do not use it for
this key.

## Windows

Create a non-exportable RSA key in the Microsoft Passport key storage provider
and set `NCRYPT_UI_PROTECT_KEY_FLAG`, so `NCryptDecrypt` requires Windows Hello.
Wrap the cache key with OAEP and write the ciphertext to
`%LOCALAPPDATA%\dqlrs\cache.key.wrap`. Hello runs as part of the decrypt.

If the Passport provider is unavailable, use the software key storage provider
with the same UI policy, so decrypt still raises a consent dialog. Do not use
`UserConsentVerifier` or `CryptProtectData` as the gate. DPAPI with
`CRYPTPROTECT_UI_FORBIDDEN` is decryptable by any process of this user. The
legacy MCP token may still be unwrapped with DPAPI once, so it can be hashed
and deleted.

## Linux

A Secret Service collection cannot do this. `Unlock` opens the collection for
every client on the session bus until `Lock`, and gnome-keyring's "Automatically
unlock" box stores the collection password in the login keyring.

Wrap the cache key with a passphrase `dqlrs` reads from `/dev/tty`, through
Argon2id (19 MiB, 2 iterations, parallelism 1), then AES-256-GCM. The
passphrase never goes onto the session bus. No terminal means caches stay off.
A TPM key whose use requires a PIN would be the same shape where a TPM exists.
`fprintd` does not produce a key.

## After the unwrap

A same-user debugger can still read the key from the process. That window is
the process lifetime. `PR_SET_DUMPABLE` covers Linux. macOS needs the hardened
runtime so an injected library cannot call decrypt before the prompt.

## Code

- `key_wrap.rs`: the passphrase blob and the `/dev/tty` prompt.
- `gated_store.rs`: the macOS enclave or user-presence item, and the Windows
  CNG key.
- `cache_seal.rs`: `cache_key()` still keeps the unwrapped key for the process.
  The first call is the only unwrap.
