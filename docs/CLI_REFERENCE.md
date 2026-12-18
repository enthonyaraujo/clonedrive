# CloneDrive CLI Reference (`clonedrive-cli`)

[Português (Brasil)](pt-BR/CLI_REFERENCE.md)

`clonedrive-cli` controls the headless `clonedrived` daemon over Linux session D-Bus (`org.clonedrive.*`) and provides offline configuration, Workspace stub opening, shell completions, and diagnostics (`LNX-08`).

## Global Flags

| Flag | Description |
|---|---|
| `--json` | Emit machine-readable JSON output for scripts and automation. |
| `--lang <en\|pt-BR>` | Override display language (`en` or `pt-BR`). |
| `--account <UUID>` | Select target account when multiple Google accounts are linked. |
| `--bus-name <NAME>` | Override session D-Bus service name (default: `org.clonedrive.Daemon1`). |

## Exit Codes

- `0`: Operation succeeded (or `doctor` reported only `ok` / `warn` checks).
- `1`: Operational error, daemon unreachable, invalid input, rejected untrusted URL (`T-E03`), or `doctor` critical error.
- `2`: Invalid CLI arguments / `clap` usage error.

---

## 1. Daemon Lifecycle

```bash
clonedrive-cli ping
clonedrive-cli status --json
clonedrive-cli version --json
clonedrive-cli pause
clonedrive-cli resume
clonedrive-cli reload
```

## 2. Authentication & Accounts (`auth`)

```bash
# List and inspect linked accounts:
clonedrive-cli auth list --json
clonedrive-cli auth status <ACCOUNT_ID> --json

# Authenticate with your own Google Cloud Desktop OAuth Client ID + Client Secret (BYOC / Personal):
export CLONEDRIVE_BYOC_SECRET="your-desktop-client-secret"
clonedrive-cli auth login --mode byoc --client-id <CLIENT_ID> --client-secret-env CLONEDRIVE_BYOC_SECRET
clonedrive-cli auth login --mode personal --client-id <CLIENT_ID> --client-secret-stdin

# Sign out & revoke:
clonedrive-cli auth logout <ACCOUNT_ID>
```

> Never pass OAuth client secrets as CLI flags — use `--client-secret-env` or `--client-secret-stdin` so secrets never appear in `/proc/<pid>/cmdline`.

## 3. Cloud File Manager (`ls`, `search`, `mkdir`, `mv`, `cp`, `trash`, `restore`, `info`, `export`, `quota`, `upload`, `download`)

```bash
clonedrive-cli ls --view my-drive --json
clonedrive-cli ls --view shared-drives --json
clonedrive-cli search "quarterly" --local-only --json
clonedrive-cli mkdir "Reports" --parent root
clonedrive-cli mv --to <DEST_FOLDER_ID> <FILE_ID_1> <FILE_ID_2>
clonedrive-cli cp --to <DEST_FOLDER_ID> <FILE_ID>
clonedrive-cli trash <FILE_ID_1> <FILE_ID_2>
clonedrive-cli restore <FILE_ID_1>
clonedrive-cli info <FILE_ID> --refresh --json
clonedrive-cli export <WORKSPACE_FILE_ID> --mime application/pdf --out ./spec.pdf
clonedrive-cli quota --refresh --json
clonedrive-cli upload --parent root ./archive.tar.zst
clonedrive-cli download --out ./downloads <FILE_ID>
# Malware-flagged files require explicit per-invocation consent (T-I05):
clonedrive-cli download --out ./sample.bin --acknowledge-abuse <FILE_ID>
```

## 4. Persistent Transfers (`transfers`)

```bash
clonedrive-cli transfers list --json
clonedrive-cli transfers pause <JOB_ID>
clonedrive-cli transfers resume <JOB_ID>
clonedrive-cli transfers cancel <JOB_ID>
clonedrive-cli transfers limit --upload-kib-s 2048 --download-kib-s 0
clonedrive-cli transfers upload ./big.iso --parent root
clonedrive-cli transfers download <FILE_ID> --out ./big.iso
```

## 5. Bidirectional Sync, Conflicts & Mass-Delete Gates (`sync`)

```bash
clonedrive-cli sync status --json
clonedrive-cli sync now
clonedrive-cli sync pause --root <ROOT_ID>
clonedrive-cli sync resume --root <ROOT_ID>
clonedrive-cli sync roots list --json
clonedrive-cli sync roots add --local ~/DriveSync --remote-folder root --mode mirror
clonedrive-cli sync roots selective --root <ROOT_ID> --include Work --exclude Archive
clonedrive-cli sync conflicts list --json
clonedrive-cli sync conflicts resolve <CONFLICT_ID> --strategy keep-both
# Mass-deletion gate requires explicit fail-closed confirmation (T-D01):
clonedrive-cli sync confirm-delete <GATE_ID> --i-understand-permanent-propagation
```

## 6. Offline Pinning & Bounded Cache (`offline`)

```bash
clonedrive-cli offline pin <FILE_OR_FOLDER_ID> --json
clonedrive-cli offline unpin <FILE_OR_FOLDER_ID> --json
clonedrive-cli offline list --json
clonedrive-cli offline cache-stats --json
clonedrive-cli offline refresh --json
clonedrive-cli offline evict --json
```

## 7. Unprivileged Virtual Drive (`fuse` / alias `mount`)

```bash
clonedrive-cli mount status --json
clonedrive-cli mount mount --mountpoint "$HOME/Google Drive/work"
clonedrive-cli mount mount --read-only
clonedrive-cli mount unmount
```

## 8. Offline Configuration, Desktop Integration, Completions & Diagnostics

All commands below work **offline** without requiring `clonedrived` to be running:

```bash
# Configuration (`config.toml`, atomic 0600 saves, zero secrets)
clonedrive-cli config path --json
clonedrive-cli config show --json
clonedrive-cli config set theme dark
clonedrive-cli config set desktop.tray_enabled true
clonedrive-cli config set cache.max_cache_bytes 10737418240

# Login autostart (`systemd --user` with XDG fallback)
clonedrive-cli autostart status --json
clonedrive-cli autostart enable
clonedrive-cli autostart disable

# Safe Google Workspace stub opener (used by org.clonedrive.WorkspaceOpener.desktop)
clonedrive-cli open-stub ~/Google\ Drive/main/My\ Drive/Roadmap.gdoc
clonedrive-cli open-stub --dry-run --json ./Roadmap.gdoc

# Shell completions (`clap_complete`)
clonedrive-cli completions bash > ~/.local/share/bash-completion/completions/clonedrive-cli
clonedrive-cli completions zsh  > ~/.zfunc/_clonedrive-cli
clonedrive-cli completions fish > ~/.config/fish/completions/clonedrive-cli.fish

# Comprehensive offline diagnostics (secret-redacted)
clonedrive-cli doctor
clonedrive-cli --json doctor
```
