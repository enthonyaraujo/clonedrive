# CloneDrive User Guide (Linux)

[Português (Brasil)](pt-BR/USER_GUIDE.md)

**CloneDrive** is a native, unprivileged Linux client for Google Drive built in Rust (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`). It communicates directly with official Google OAuth 2.0 and Google Drive API v3 endpoints over HTTPS/TLS with no intermediary servers, no Electron/WebView runtime, and zero root privileges required at runtime.

---

## 1. Architecture & Background Daemon (`clonedrived`)

CloneDrive separates background orchestration from the desktop interface:
- **`clonedrived`** runs headlessly as a `systemd --user` service (or XDG autostart entry), managing OAuth token refresh, encrypted Secret Service (`oo7`) credentials, SQLite WAL state, resumable transfers, bidirectional folder sync, and FUSE3 virtual mounts.
- **`clonedrive-gui`** is a lightweight native `egui`/`eframe` desktop app communicating strictly over session D-Bus (`org.clonedrive.*`). Closing `clonedrive-gui` **never** stops syncing, active transfers, or mounted FUSE3 drives.
- **`clonedrive-cli`** provides complete scriptable automation (`--json`), shell completions (`bash`, `zsh`, `fish`), and offline diagnostics (`doctor`).

### Automatic startup on login

Fresh profiles enable background startup when the first active folder is linked. Existing profiles keep their saved preference. The installed service uses the systemd user unit or an XDG autostart entry. To check or change the setting, use one of these options.

- **GUI:** Open **Accounts & Settings → Linux** and toggle **Start CloneDrive in the background when I sign in**.
- **CLI:**
  ```bash
  clonedrive-cli autostart enable
  clonedrive-cli autostart status --json
  ```
- **Manual `systemd --user` installation:**
  ```bash
  install -Dm644 packaging/systemd/clonedrived.service ~/.config/systemd/user/clonedrived.service
  install -Dm644 packaging/dbus/org.clonedrive.Daemon1.service ~/.local/share/dbus-1/services/org.clonedrive.Daemon1.service
  systemctl --user daemon-reload
  systemctl --user enable --now clonedrived.service
  ```

---

## 2. Linking a Google Account (BYOC & Personal Mode)

CloneDrive supports multiple strictly isolated Google accounts (separate `0700` state/cache directories, SQLite WAL databases, Secret Service entries, API pacers, and FUSE mountpoints), with each user providing their own Google Cloud Desktop OAuth credentials:

1. Start `clonedrive-gui`. With no linked accounts, the connection form opens automatically. If the service is unavailable, start it with `systemctl --user start clonedrived.service` and select **Reconnect**. For a source build, run `target/release/clonedrived` in the same desktop session.
2. Expand **Where do I get these credentials?** to open Google Cloud and follow the [Desktop OAuth guide](security/OAUTH_BYOC_GUIDE.md). Paste the **Client ID** and **Client secret** from the same desktop client. Select **My project is in testing** if applicable.
3. Choose **Continue in browser**. Sign in to Google only in the browser. After authorization, the overview opens automatically. Select **Choose folders** to configure sync, or **My Drive** to browse files. Add another account under **Accounts & Settings → Accounts** (`Ctrl+9`).
4. Tokens are persisted exclusively inside your Linux Freedesktop Secret Service (`oo7` / GNOME Keyring / KWallet). CloneDrive fails closed and never writes plaintext OAuth tokens to disk.

### Disconnect an account

In **Accounts & Settings → Accounts**, select **Sign out / Remove**. Check the email in the dialog. Revoking CloneDrive access at Google is selected by default. Deleting the account’s local cache and database is optional and starts unchecked. Disconnecting stops sync for this account and preserves files in the synced folders and Google Drive.

Choose **Cancel** or press Esc to close the dialog without sending a request. Choose **Confirm Removal** to proceed. Wait for the result before retrying. Disconnecting the last account returns you to the connection screen.

> **Testing Mode Caveat:** Personal Google Cloud apps left in External `Testing` status expire refresh tokens after 7 days. CloneDrive surfaces a clear re-authentication alert without deleting any local files or sync state.

---

## 3. Cloud File Manager & Google Workspace Documents

**Overview** shows sync status and transfer progress. The green connection indicator refers to the background service. A linked folder can still be paused. Choose **Manage folders** to inspect each folder. The queue follows active or paused jobs, queued jobs, errors or cancellations, then completed jobs until you choose a tab. Batch actions appear when several jobs qualify. Use the sliders beside **Transfers** to change bandwidth limits.

Binary downloads from the file browser appear in **Transfers**. When both the size and a measured rate are available, the row estimates time remaining. Independent mirror downloads can overlap within the existing account and global limits. New installations allow up to eight simultaneous transfers globally and per account. Existing profiles keep their saved limits. For files of at least 16 MiB with a Drive SHA-256, the service can borrow spare slots to read up to eight parts concurrently. The service adjusts the amount of work according to network response time, disk writes, bandwidth caps and Linux resource pressure. Smaller files get priority within a queue lane until older jobs have waited 30 seconds. A changed local destination or a checksum error stops replacement. Review the error and local edits before retrying.

The sidebar shows the selected account’s cloud storage. Hover over the usage figures for Drive and Trash details. In narrow or short windows, open the storage icon at the bottom of the navigation rail. **Accounts & Settings → Storage** covers the local cache and virtual drive. Change the language or theme under **Appearance** (`Ctrl+,`).

- In **My Drive**, open the destination folder and choose **New → Upload**. Select a local file in the Linux file chooser and confirm to start the upload. Cancelling sends nothing. If you switch accounts, drives, folders or views before confirming, start the selection again in the intended folder.
- If the desktop file chooser is unavailable, enter the full local path in the fallback field and choose **Upload**. The native chooser uses the XDG desktop portal and your desktop environment’s file chooser backend.
- Choose **New → New folder** to create a folder.
- Press `Ctrl+F` in a file view, type a query and press Enter. The sliders in the search field control local-only search.
- In list view, choose a column heading to sort. Choose it again to reverse the order. The arrow beside **Name** opens additional sort fields. In grid view, use the sort menu.
- Select an item to replace the view controls with selection actions. **Details** opens properties, revisions and sharing beside or above the listing. **More options** contains actions available for the selection, including rename, move, copy, starring and trash. Clear the selection with the cross to restore the view controls.

- Browse **My Drive**, **Shared Drives**, **Shared**, **Recents**, **Starred**, and **Trash** directly inside `clonedrive-gui` or via `clonedrive-cli ls` / `search`.
- **Binary files** support resumable chunked upload/download with streaming SHA-256/MD5 verification and bandwidth limits.
- **Google Workspace documents** (Docs, Sheets, Slides, Drawings, Forms) have no binary content on Google's servers:
  - Export up to 10 MiB via `files.export` (plus best-effort streaming `exportLinks` fallback with HTML redirect detection and byte-cap guard).
  - Open directly in your default browser via validated `https://docs.google.com/...` URLs (`T-E03`).
- **Trash-First Safety:** Deleting files moves them to Google Drive Trash (`trashed = true`). Permanent deletion (`files.delete`) is only available through explicit confirmed Trash emptying.

---

## 4. Bidirectional Folder Sync & Conflict Safety

Open **Choose folders** and check the account. The first setup suggests an unused folder such as `~/CloneDrive`. You can change the path. Files already in a folder you choose can be uploaded, so check its contents first. Use separate folders for each account. Nested and duplicate links are rejected.

**Full Mirror** syncs ordinary files in both directions with My Drive by default. Select **Selective** to limit the download to specific subtrees. Native Google Docs, Sheets and Slides remain available through the file browser. Expand **Advanced options** for exclusion rules and custom Drive or folder IDs. Select **Start syncing** once.

The service scans the linked folder on startup and watches for local edits. It checks Drive every 30 seconds by default, relaxing to one minute after three quiet cycles. Missing network access, system sleep or transient errors can delay a pass. The service retries automatically and reconciles changes made while it was stopped. The GUI can stay closed. Pausing a folder suspends its automatic sync until you resume it. Unlinking stops future sync for that folder.

In **Sync**, use **Add folder** to link another location. The pause or resume icon applies to its own row. Open **More options** on that row to edit folder rules or unlink the folder. Safety controls remain available in **Sync**.

- **Mirror or Selective Subtree Sync:** Deselecting a remote folder removes only its local mirror copy — it **never** deletes files from Google Drive (`SYNC-02`).
- **Exclusion Rules (`.clonedriveignore`):** Standard `.gitignore`-style patterns plus safe defaults excluding editor swap/temp files.
- **Two-Stage Conflict Defense (`T-T03`):** CloneDrive never silently overwrites concurrent edits. Both pre-flight `headRevisionId` checks and post-upload `revisions.list` lineage checks preserve conflicting versions deterministically and surface guided resolution (**Keep Both**, **Keep Local**, **Keep Remote**) in GUI and CLI.
- **Mass-Deletion Circuit Breaker (`T-D01`):** Any single batch deleting `> 50` files or `> 20%` of a sync root halts automatically until explicitly confirmed.

---

## 5. Offline Pinning & Bounded Local Cache

- Pin individual files or entire folders recursively for guaranteed zero-network offline availability via **My Drive → Details → Properties → Make available offline** or `clonedrive-cli offline pin <file_id>`.
- Review cache usage and refresh pinned items in **Accounts & Settings → Storage**. Use `clonedrive-cli config set` to configure cache limits (`max_cache_bytes`, `min_free_space_bytes`).
- Two-phase LRU eviction strictly protects pinned files (`pinned=1`), unsynced dirty edits (`dirty=1`), and open FUSE file handles.

---

## 6. Virtual Drive (FUSE3 — Unprivileged)

Mount your entire Google Drive at `~/Google Drive/<account>/` without root privileges (`fuser` + `fusermount3`, `0700`, owner-only ACL):
- **Mount / Unmount:** Use **Accounts & Settings → Storage → Virtual Drive (FUSE3)** or `clonedrive-cli mount mount` / `clonedrive-cli mount unmount`.
- **On-Demand Streaming:** Opening large files streams only requested byte ranges (`1 MiB -> 32 MiB` adaptive prefetch with sparse disk allocation).
- **Workspace Stubs (`.gdoc`, `.gsheet`, `.gslides`):** Double-clicking a stub in Nautilus/Dolphin/Thunar invokes `org.clonedrive.WorkspaceOpener.desktop` (`clonedrive-cli open-stub %f`), which strictly validates the HTTPS URL before launching your browser.
- **Safe Write-Back (Phase 07b RW):** Local edits stage to `dirty=1` blobs at native disk speed, upload after a short debounce with 2-stage TOCTOU conflict defense, support `unlink`-while-open and editor atomic safe-saves (LibreOffice, Vim, VS Code), and move deletions to Drive Trash.
- **Crash & Suspend Recovery:** Stale `ENOTCONN` mounts inside CloneDrive's managed directory are safely cleaned on daemon boot (`fusermount3 -uz`), and `logind` `PrepareForSleep` suspends/checkpoints WAL before sleep and polls `changes.list` immediately on wake.

---

## 7. Desktop Notifications, Optional Tray & Troubleshooting

- **Desktop Notifications:** Critical alerts (conflicts, mass-delete halt, OAuth reauth, low disk space) appear natively via `org.freedesktop.Notifications` without exposing file contents or secrets.
- **Optional System Tray (SNI):** Automatically activates when a `StatusNotifierWatcher` is available (KDE Plasma, Waybar, or GNOME with AppIndicator). On vanilla GNOME without AppIndicator, CloneDrive degrades cleanly with zero errors — open the app anytime from the Activities launcher or notifications.
- **Offline Diagnostics:** Run `clonedrive-cli doctor` (or `clonedrive-cli --json doctor`) at any time — even when `clonedrived` is stopped — to inspect XDG permissions, `config.toml`, SQLite WAL integrity, `storage_journal`, `inotify` limits, `/dev/fuse`, and Secret Service availability.
