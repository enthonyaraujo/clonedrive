# CloneDrive

Native Linux Google Drive client written in Rust.

## Highlights

- **Direct Google OAuth 2.0 + PKCE (`S256`) (BYOC & Personal Mode)** — each user supplies their own Google Cloud Desktop Client ID and Client Secret in the connection form or CLI, with local `127.0.0.1` loopback callback, no intermediary servers, and encrypted token storage in Freedesktop Secret Service (`oo7`).
- **Headless daemon (`clonedrived`)** — background sync, resumable transfers, and unprivileged FUSE3 virtual drive with SQLite WAL state and crash-safe journaling.
- **Native desktop UI (`clonedrive-gui`)** — lightweight `egui`/`eframe` interface communicating with the daemon over D-Bus (`org.clonedrive.*`), with zero idle repaints.
- **CLI (`clonedrive-cli`)** — command-line control (`clonedrive-cli auth login`, sync, files, FUSE mount) and offline diagnostics.
- **Multi-account & integrity first** — isolated per-account state/cache/mounts, 3-way reconciliation, checksum verification, and conservative conflict preservation.

## Quick Start

1. Create a Google Cloud Desktop OAuth Client ID and Client Secret (see [docs/security/OAUTH_BYOC_GUIDE.md](docs/security/OAUTH_BYOC_GUIDE.md)).
2. Open `clonedrive-gui` and paste both values on the welcome screen. Select **Continue in browser** to authorize access.
3. Open **Choose folders**, review the suggested folder and select **Start syncing** once. Full Mirror copies the binary files in My Drive to this folder and uploads local files. Choose Selective to limit what syncs.
4. Close the window whenever you like. The background service watches local changes and periodically checks Drive. See the [user guide](docs/USER_GUIDE.md) for login startup, safety prompts and additional accounts.

To sign in from the CLI instead, run

```bash
export CLONEDRIVE_BYOC_SECRET="your-desktop-client-secret"
clonedrive-cli auth login --mode byoc --client-id "<CLIENT_ID>" --client-secret-env CLONEDRIVE_BYOC_SECRET
```

## Build & Run

```bash
cargo build --release
```

Binaries produced in `target/release/`:

- `clonedrived` — background daemon
- `clonedrive-gui` — desktop interface
- `clonedrive-cli` — CLI client

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
