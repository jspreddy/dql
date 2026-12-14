# 03 — User setup: key-store hygiene, rotating leaked secrets, and clearing env overrides

Addresses [`../attacks/03-token-and-cache-key-in-user-stores.md`](../attacks/03-token-and-cache-key-in-user-stores.md)
on the shipped `dqlrs` binary.

## Steps

### 1. Never set `DQLRS_CACHE_KEY_FILE` or `DQLRS_API_TOKEN_FILE` in shell profiles

Audit `~/.zshrc`, `~/.bashrc`, `~/.profile`, and direnv `.envrc` files to ensure neither variable
is exported:

```bash
env | rg '^DQLRS_(CACHE_KEY|API_TOKEN)_FILE='
```

### 2. Rotate the stored API token and cache key after any untrusted agent session

Because `api-token` and `cache.key` never rotate automatically on the shipped binary, rotate them
whenever an untrusted process ran as your OS user or saw terminal output:

- **Linux (file store):**
  ```bash
  rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/dqlrs/api-token" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/dqlrs/cache.key"
  ```
- **Linux (Secret Service):**
  ```bash
  secret-tool clear service dqlrs kind api-token
  secret-tool clear service dqlrs kind cache-key
  ```
- **macOS (Login keychain):**
  ```bash
  security delete-generic-password -s dqlrs-api-token -a dqlrs
  security delete-generic-password -s dqlrs-cache-key -a dqlrs
  ```

Restart `dqlrs web` afterward so a fresh 32-byte secret is generated, and clear old `.dqlrs-cache`
folders (`rm -rf <workspace>/.dqlrs-cache`).

### 3. Separate `XDG_CONFIG_HOME` only helps if paired with permission boundaries

Pointing `dqlrs` at a custom `XDG_CONFIG_HOME` under the same OS user does **not** hide the file
from a same-UID shell agent; pair secret rotation with [`03-isolation`](03-isolation-separate-uid-and-keyring-bus.md).
