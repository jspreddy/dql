# 15 — User setup: require per-exec MFA or touch in `aws-vault`, disable session caching, and lock the vault immediately

Addresses [`../attacks/15-agent-runs-aws-vault.md`](../attacks/15-agent-runs-aws-vault.md).

## Goal

Ensure that running `aws-vault exec <profile> …` or `aws-vault export <profile>` from an agent
shell **never** returns credentials without an unmistakable, out-of-band physical action from you
(hardware MFA touch or GUI dialog naming `aws-vault`).

## Recommended `aws-vault` configuration

### 1. Turn off `aws-vault` session caching (`--no-session`) and require MFA on the role

The #1 silent leak with `aws-vault` is its **cached STS session**: once you unlock `aws-vault` to
launch `dqlrs`, `aws-vault` caches the minted STS session in the same keychain/keyring, so a second
`aws-vault exec <profile>` run by the agent seconds later reuses the cached session while the
keychain is still unlocked—without asking for MFA again.

Prevent that in two ways:

1. Require `mfa_serial` on every profile in `~/.aws/config` (hardware FIDO2/TOTP or YubiKey OATH
   touch preferred):
   ```ini
   [profile prod-ro]
   role_arn = arn:aws:iam::111122223333:role/dql-readonly
   source_profile = base-identity
   mfa_serial = arn:aws:iam::111122223333:mfa/hardware-key
   region = us-east-1
   ```
2. Launch `dqlrs` with `--no-session` (for role assumption, `aws-vault` calls `AssumeRole` directly
   with MFA for `dqlrs` and writes **no** reusable session entry back to the vault) or pass a short
   `--duration=15m` and immediately lock the keychain after `dqlrs` starts:
   ```sh
   aws-vault exec --no-session --duration=15m --prompt=osascript prod-ro -- /usr/local/bin/dqlrs web --mcp
   ```
   *(Note: `--no-session` works directly when assuming an IAM role via `role_arn`; if your profile
   uses `GetSessionToken` without a role, clear cached sessions with `aws-vault clear` or lock the
   keychain right after startup.)*

   **Do not use `--no-session` on a profile without `role_arn`.** There, it skips
   `GetSessionToken` and passes your long-lived master access keys to `dqlrs`. Those keys then sit in
   the `dqlrs` environment ([`14`](../attacks/14-credentials-in-process-environment.md)) and never
   expire. Give every `dqlrs` profile a role, so `--no-session` always vends a temporary session.

### 2. Use a dedicated, fast-locking keychain (macOS) or hardware-backed backend

On macOS, `aws-vault` uses a separate keychain (`aws-vault.keychain-db`), which stays unlocked for
5 minutes by default. Set it to lock after **10–15 seconds** and on sleep, and lock it immediately
after `dqlrs` boots:

```sh
# Lock aws-vault keychain after 15 seconds and on sleep
security set-keychain-settings -lut 15 ~/Library/Keychains/aws-vault.keychain-db

# Helper function: start dqlrs, then immediately re-lock aws-vault.keychain-db
dql_prod() {
  aws-vault exec --no-session --duration=15m --prompt=osascript prod-ro -- \
    sh -c 'security lock-keychain ~/Library/Keychains/aws-vault.keychain-db 2>/dev/null; exec /usr/local/bin/dqlrs "$@"' sh "$@"
}
```

Notice what `sh -c 'security lock-keychain …; exec /usr/local/bin/dqlrs "$@"'` achieves: by the
time `dqlrs` is listening, `aws-vault` has already minted the credentials and **`aws-vault`'s
keychain is locked again**. Any subsequent `aws-vault exec` by an agent triggers a macOS Keychain
password prompt on screen.

On Linux, avoid storing `aws-vault` secrets in the default unlocked login `gnome-keyring`
collection; use `--backend=pass` backed by a YubiKey OpenPGP card requiring physical touch
(`gpg-agent` with `max-cache-ttl 5`) or a separate locked Secret Service collection.

### 3. Never enable silent-vending options

- **Never** set `AWS_VAULT_FILE_PASSPHRASE` or `AWS_VAULT_PASS_PASSWORD` in shell startup files.
- **Never** use `aws-vault exec --ec2-server`.
- **Never** put `credential_process = aws-vault export …` in `~/.aws/config`.
- **Never** launch your IDE, terminal emulator, `tmux` server, or coding agent from *inside* an
  `aws-vault exec` subshell.

## Verification

While `dqlrs` is running, run the definitive check from a non-interactive shell:

```sh
aws-vault exec --prompt=terminal prod-ro -- aws sts get-caller-identity </dev/null
```

It must **fail** without printing an ARN or account ID. Use `--prompt=terminal` with stdin closed
for this check, not `--prompt=pass` or `--prompt=ykman`: those drivers fetch the MFA code by
themselves (from the `pass` store or a plugged-in YubiKey), so the check could succeed with nobody
at the keyboard, which is exactly what it is meant to rule out.
