use crate::{ExcludeFilter, SyncError, SyncPathGuard};
use notify::event::{EventKind, Flag, ModifyKind, RenameMode};
use notify::{ErrorKind, RecursiveMode};
use notify_debouncer_full::{
    DebounceEventResult, DebouncedEvent, Debouncer, RecommendedCache, new_debouncer,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Actionable Linux sysctl remediation hint surfaced when `inotify` watches are exhausted (`SYNC-05`).
pub const INOTIFY_WATCH_LIMIT_HINT: &str = "Increase Linux inotify watches: sudo sysctl -w fs.inotify.max_user_watches=524288 (persist in /etc/sysctl.d/99-clonedrive.conf)";

/// Default debounce window coalescing Vim, `LibreOffice`, and VS Code atomic save bursts (`SYNC-05`).
pub const DEFAULT_DEBOUNCE_WINDOW: Duration = Duration::from_millis(350);

/// High-level coalesced local filesystem change kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalChangeKind {
    CreatedOrModified,
    Removed,
    Renamed,
}

/// A single validated, non-excluded, symlink-free change strictly inside a sync root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFsChange {
    pub relative_path: PathBuf,
    pub kind: LocalChangeKind,
    pub is_dir: bool,
}

/// Reason why the watcher requires a safety reconciliation scan (`SYNC-05`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RescanReason {
    /// Linux `inotify` watch limit exhausted (`ENOSPC` / `MaxFilesWatch`).
    WatchLimitExceeded { hint: String },
    /// Kernel `inotify` event queue overflow (`IN_Q_OVERFLOW` / `Flag::Rescan`).
    QueueOverflow,
    /// Unclassified watcher error requiring defensive rescan.
    WatcherError { detail: String },
}

/// Signal emitted by [`LocalSyncWatcher`] to the sync engine orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchSignal {
    /// Coalesced batch of validated local filesystem mutations.
    Changes(Vec<LocalFsChange>),
    /// Safety rescan triggered by `ENOSPC`, `IN_Q_OVERFLOW`, or watcher error.
    RescanRequired(RescanReason),
}

/// Linux `inotify` + `notify-debouncer-full` local filesystem watcher (`SYNC-05`, `T5.1`).
///
/// Coalesces rapid editor atomic-save bursts (Vim, `LibreOffice`, VS Code), filters ignored/temp
/// files via [`ExcludeFilter`], rejects symlink escapes via [`SyncPathGuard`], and surfaces
/// actionable [`RescanReason`] alerts on `ENOSPC` watch exhaustion or `IN_Q_OVERFLOW`.
pub struct LocalSyncWatcher {
    _debouncer: Debouncer<notify::RecommendedWatcher, RecommendedCache>,
    guard: SyncPathGuard,
}

impl std::fmt::Debug for LocalSyncWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalSyncWatcher")
            .field("sync_root", &self.guard.canonical_root())
            .finish_non_exhaustive()
    }
}

impl LocalSyncWatcher {
    /// Starts watching `sync_root` recursively with `debounce_window`, delivering coalesced
    /// [`WatchSignal`]s over the returned channel.
    pub fn start(
        sync_root: &Path,
        filter: ExcludeFilter,
        debounce_window: Duration,
    ) -> Result<(Self, mpsc::UnboundedReceiver<WatchSignal>), SyncError> {
        let guard = SyncPathGuard::new(sync_root)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let cb_guard = guard.clone();
        let cb_filter = Arc::new(filter);

        let mut debouncer =
            new_debouncer(debounce_window, None, move |result: DebounceEventResult| {
                let signals = classify_debounce_result(result, &cb_guard, &cb_filter);
                for sig in signals {
                    if tx.send(sig).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| map_notify_error(&e))?;

        debouncer
            .watch(guard.canonical_root(), RecursiveMode::Recursive)
            .map_err(|e| map_notify_error(&e))?;

        Ok((
            Self {
                _debouncer: debouncer,
                guard,
            },
            rx,
        ))
    }

    /// Returns the validated [`SyncPathGuard`] bound to this watcher.
    pub fn guard(&self) -> &SyncPathGuard {
        &self.guard
    }
}

/// Maps a raw `notify::Error` into a typed [`SyncError`], recognizing `ENOSPC` / `MaxFilesWatch`.
pub fn map_notify_error(err: &notify::Error) -> SyncError {
    if is_watch_limit_error(err) {
        SyncError::WatchLimitExceeded {
            detail: err.to_string(),
            hint: INOTIFY_WATCH_LIMIT_HINT.to_owned(),
        }
    } else {
        SyncError::Watcher(err.to_string())
    }
}

/// Classifies a `notify::Error` into an actionable [`RescanReason`] (`ENOSPC` vs `IN_Q_OVERFLOW`).
pub fn classify_notify_error(err: &notify::Error) -> RescanReason {
    if is_watch_limit_error(err) {
        RescanReason::WatchLimitExceeded {
            hint: INOTIFY_WATCH_LIMIT_HINT.to_owned(),
        }
    } else if is_queue_overflow_error(err) {
        RescanReason::QueueOverflow
    } else {
        RescanReason::WatcherError {
            detail: err.to_string(),
        }
    }
}

/// Classifies a batch from `notify-debouncer-full` into coalesced [`WatchSignal`]s.
///
/// Exposed publicly so overflow (`Flag::Rescan`), `ENOSPC`, symlink-rejection, and editor-burst
/// coalescing can be tested deterministically as well as against live Linux `inotify`.
pub fn classify_debounce_result(
    result: DebounceEventResult,
    guard: &SyncPathGuard,
    filter: &ExcludeFilter,
) -> Vec<WatchSignal> {
    match result {
        Err(errors) => {
            let mut out = Vec::new();
            let mut emitted_limit = false;
            let mut emitted_overflow = false;
            for err in errors {
                let reason = classify_notify_error(&err);
                match &reason {
                    RescanReason::WatchLimitExceeded { .. } => {
                        if !emitted_limit {
                            emitted_limit = true;
                            tracing::warn!(hint = INOTIFY_WATCH_LIMIT_HINT, error = %err, "inotify watch limit exhausted; scheduling safety rescan");
                            out.push(WatchSignal::RescanRequired(reason));
                        }
                    }
                    RescanReason::QueueOverflow => {
                        if !emitted_overflow {
                            emitted_overflow = true;
                            tracing::warn!(error = %err, "inotify queue overflow; scheduling safety rescan");
                            out.push(WatchSignal::RescanRequired(reason));
                        }
                    }
                    RescanReason::WatcherError { .. } => {
                        tracing::warn!(error = %err, "watcher reported error; scheduling safety rescan");
                        out.push(WatchSignal::RescanRequired(reason));
                    }
                }
            }
            out
        }
        Ok(events) => classify_debounced_events(&events, guard, filter),
    }
}

/// Pure event coalescer and security filter for debounced `notify` events.
pub fn classify_debounced_events(
    events: &[DebouncedEvent],
    guard: &SyncPathGuard,
    filter: &ExcludeFilter,
) -> Vec<WatchSignal> {
    let mut signals = Vec::new();
    let mut needs_overflow_rescan = false;
    let mut coalesced: BTreeMap<PathBuf, LocalFsChange> = BTreeMap::new();

    for ev in events {
        if ev.event.flag() == Some(Flag::Rescan) {
            needs_overflow_rescan = true;
            continue;
        }
        if matches!(ev.event.kind, EventKind::Access(_)) {
            continue;
        }

        let mapped_kind = match ev.event.kind {
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                LocalChangeKind::Removed
            }
            EventKind::Modify(ModifyKind::Name(
                RenameMode::Both | RenameMode::To | RenameMode::Any,
            )) => LocalChangeKind::Renamed,
            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any | EventKind::Other => {
                LocalChangeKind::CreatedOrModified
            }
            EventKind::Access(_) => continue,
        };

        for abs_path in &ev.event.paths {
            let Ok(rel) = guard.relative_from_absolute(abs_path) else {
                // Rejects symlinks (`T-T02`), escaped paths (`T-T01`), and root itself.
                continue;
            };

            let (exists_as_file_or_dir, is_dir) = match std::fs::symlink_metadata(abs_path) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        // Never emit sync events for symlinks (`T-T02`).
                        continue;
                    }
                    (true, meta.is_dir())
                }
                Err(_) => (false, false),
            };

            if filter.is_excluded(&rel, is_dir) {
                continue;
            }

            // Reconcile final observed state when an editor performs create->write->rename->delete
            // on the same path within one debounce window.
            let effective_kind = if exists_as_file_or_dir {
                if mapped_kind == LocalChangeKind::Removed {
                    LocalChangeKind::CreatedOrModified
                } else {
                    mapped_kind
                }
            } else {
                LocalChangeKind::Removed
            };

            coalesced.insert(
                rel.clone(),
                LocalFsChange {
                    relative_path: rel,
                    kind: effective_kind,
                    is_dir,
                },
            );
        }
    }

    if needs_overflow_rescan {
        tracing::warn!("inotify Flag::Rescan (IN_Q_OVERFLOW) observed; scheduling safety rescan");
        signals.push(WatchSignal::RescanRequired(RescanReason::QueueOverflow));
    }

    if !coalesced.is_empty() {
        signals.push(WatchSignal::Changes(coalesced.into_values().collect()));
    }

    signals
}

fn is_watch_limit_error(err: &notify::Error) -> bool {
    match &err.kind {
        ErrorKind::MaxFilesWatch => true,
        ErrorKind::Io(io_err) => io_err.raw_os_error() == Some(libc::ENOSPC),
        _ => err
            .to_string()
            .to_ascii_lowercase()
            .contains("no space left"),
    }
}

fn is_queue_overflow_error(err: &notify::Error) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("overflow") || msg.contains("in_q_overflow") || msg.contains("rescan")
}
