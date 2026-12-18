use crate::FilesystemError;
use clonedrive_core::DriveId;
use clonedrive_drive_api::{DriveClient, DriveFile};
use clonedrive_storage::{AccountStateDb, QuotaRecord, RemoteNodeRecord, SharedDriveRecord};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

/// Bounded command channel capacity between kernel FUSE OS worker threads and Tokio (`T7.1`).
pub const BRIDGE_CHANNEL_CAPACITY: usize = 128;

/// Default bounded timeout for a single FUSE-triggered cloud metadata or range request.
pub const DEFAULT_BRIDGE_TIMEOUT: Duration = Duration::from_secs(15);

#[allow(clippy::enum_variant_names)]
enum BridgeRequest {
    RefreshFolder {
        drive_id: String,
        folder_id: String,
        reply: std_mpsc::SyncSender<Result<usize, FilesystemError>>,
    },
    RefreshSharedDrives {
        reply: std_mpsc::SyncSender<Result<usize, FilesystemError>>,
    },
    RefreshSharedWithMe {
        reply: std_mpsc::SyncSender<Result<usize, FilesystemError>>,
    },
    RefreshQuota {
        reply: std_mpsc::SyncSender<Result<QuotaRecord, FilesystemError>>,
    },
    FetchRange {
        file_id: String,
        start: u64,
        end_inclusive: u64,
        reply: std_mpsc::SyncSender<Result<Vec<u8>, FilesystemError>>,
    },
    CreateFolder {
        parent_id: String,
        name: String,
        reply: std_mpsc::SyncSender<Result<DriveFile, FilesystemError>>,
    },
    TrashItem {
        file_id: String,
        reply: std_mpsc::SyncSender<Result<DriveFile, FilesystemError>>,
    },
    RenameOrMove {
        file_id: String,
        new_name: Option<String>,
        old_parent: Option<String>,
        new_parent: Option<String>,
        reply: std_mpsc::SyncSender<Result<DriveFile, FilesystemError>>,
    },
}

/// Decoupled bridge connecting blocking `fuser` OS worker threads to the Tokio async runtime
/// over a bounded channel (`ARCHITECTURE.md` §4.5, `T7.1`).
///
/// Guarantees:
/// - Blocking kernel FUSE threads NEVER run inside or block Tokio executor threads.
/// - Every call enforces an explicit `timeout` (`ETIMEDOUT`) so Nautilus/Dolphin/Thunar never hang.
#[derive(Debug, Clone)]
pub struct FuseAsyncBridge {
    tx: mpsc::Sender<BridgeRequest>,
    timeout: Duration,
}

impl FuseAsyncBridge {
    /// Spawns the bounded async bridge dispatcher onto `runtime_handle`.
    pub fn spawn(
        runtime_handle: &Handle,
        drive: DriveClient,
        state_db: Arc<Mutex<AccountStateDb>>,
        timeout: Duration,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel::<BridgeRequest>(BRIDGE_CHANNEL_CAPACITY);

        runtime_handle.spawn(async move {
            while let Some(req) = rx.recv().await {
                let drive_c = drive.clone();
                let db_c = Arc::clone(&state_db);
                // Dispatch each bounded network call concurrently on Tokio so one slow folder
                // refresh never head-of-line blocks unrelated FUSE requests.
                tokio::spawn(async move {
                    match req {
                        BridgeRequest::RefreshFolder {
                            drive_id,
                            folder_id,
                            reply,
                        } => {
                            let res =
                                handle_refresh_folder(&drive_c, &db_c, &drive_id, &folder_id).await;
                            let _ = reply.send(res);
                        }
                        BridgeRequest::RefreshSharedDrives { reply } => {
                            let res = handle_refresh_shared_drives(&drive_c, &db_c).await;
                            let _ = reply.send(res);
                        }
                        BridgeRequest::RefreshSharedWithMe { reply } => {
                            let res = handle_refresh_shared_with_me(&drive_c, &db_c).await;
                            let _ = reply.send(res);
                        }
                        BridgeRequest::RefreshQuota { reply } => {
                            let res = handle_refresh_quota(&drive_c, &db_c).await;
                            let _ = reply.send(res);
                        }
                        BridgeRequest::FetchRange {
                            file_id,
                            start,
                            end_inclusive,
                            reply,
                        } => {
                            let res = drive_c
                                .fetch_bounded_range_bytes(&file_id, start, end_inclusive, false)
                                .await
                                .map_err(FilesystemError::from);
                            let _ = reply.send(res);
                        }
                        BridgeRequest::CreateFolder {
                            parent_id,
                            name,
                            reply,
                        } => {
                            let res = drive_c
                                .create_folder(&name, Some(parent_id))
                                .await
                                .map_err(FilesystemError::from);
                            let _ = reply.send(res);
                        }
                        BridgeRequest::TrashItem { file_id, reply } => {
                            let res = drive_c
                                .trash_file(&file_id)
                                .await
                                .map_err(FilesystemError::from);
                            let _ = reply.send(res);
                        }
                        BridgeRequest::RenameOrMove {
                            file_id,
                            new_name,
                            old_parent,
                            new_parent,
                            reply,
                        } => {
                            let res = handle_rename_or_move(
                                &drive_c,
                                &file_id,
                                new_name.as_deref(),
                                old_parent.as_deref(),
                                new_parent.as_deref(),
                            )
                            .await;
                            let _ = reply.send(res);
                        }
                    }
                });
            }
        });

        Self { tx, timeout }
    }

    /// Refreshes a folder's metadata children from Drive API into `remote_nodes` (blocking caller up
    /// to `self.timeout`).
    pub fn refresh_folder(
        &self,
        drive_id: &str,
        folder_id: &str,
    ) -> Result<usize, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::RefreshFolder {
                drive_id: drive_id.to_owned(),
                folder_id: folder_id.to_owned(),
                reply: reply_tx,
            })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Refreshes the account's Shared Drives list into `shared_drives`.
    pub fn refresh_shared_drives(&self) -> Result<usize, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::RefreshSharedDrives { reply: reply_tx })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Refreshes the account's `Shared with me` metadata into `remote_nodes`.
    pub fn refresh_shared_with_me(&self) -> Result<usize, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::RefreshSharedWithMe { reply: reply_tx })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Refreshes account storage quota via `about.get` into `account_quota`.
    pub fn refresh_quota(&self) -> Result<QuotaRecord, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::RefreshQuota { reply: reply_tx })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Fetches a bounded byte range (`start..=end_inclusive`) from Google Drive over HTTP `Range`,
    /// strictly enforcing `self.timeout` (`ETIMEDOUT`) so FUSE reads never hang (`T7.2`, `VFS-03`).
    pub fn fetch_range(
        &self,
        file_id: &str,
        start: u64,
        end_inclusive: u64,
    ) -> Result<Vec<u8>, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::FetchRange {
                file_id: file_id.to_owned(),
                start,
                end_inclusive,
                reply: reply_tx,
            })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Creates a cloud folder (`mkdir`) synchronously over the bounded bridge (`T7.3`).
    pub fn create_folder(&self, parent_id: &str, name: &str) -> Result<DriveFile, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::CreateFolder {
                parent_id: parent_id.to_owned(),
                name: name.to_owned(),
                reply: reply_tx,
            })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Moves a cloud item to Drive Trash (`trashed = true`, NEVER permanent `files.delete`, `AGENTS.md` §3.10).
    pub fn trash_item(&self, file_id: &str) -> Result<DriveFile, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::TrashItem {
                file_id: file_id.to_owned(),
                reply: reply_tx,
            })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }

    /// Performs a metadata-only rename and/or parent folder move on Drive without re-uploading (`T7.3`).
    pub fn rename_or_move(
        &self,
        file_id: &str,
        new_name: Option<&str>,
        old_parent: Option<&str>,
        new_parent: Option<&str>,
    ) -> Result<DriveFile, FilesystemError> {
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        self.tx
            .blocking_send(BridgeRequest::RenameOrMove {
                file_id: file_id.to_owned(),
                new_name: new_name.map(str::to_owned),
                old_parent: old_parent.map(str::to_owned),
                new_parent: new_parent.map(str::to_owned),
                reply: reply_tx,
            })
            .map_err(|_| FilesystemError::BridgeDisconnected)?;
        reply_rx
            .recv_timeout(self.timeout)
            .map_err(|_| FilesystemError::Timeout(self.timeout))?
    }
}

async fn handle_rename_or_move(
    drive: &DriveClient,
    file_id: &str,
    new_name: Option<&str>,
    old_parent: Option<&str>,
    new_parent: Option<&str>,
) -> Result<DriveFile, FilesystemError> {
    let mut latest = if let (Some(old_p), Some(new_p)) = (old_parent, new_parent)
        && old_p != new_p
    {
        Some(
            drive
                .move_file(file_id, vec![old_p.to_owned()], new_p)
                .await?,
        )
    } else {
        None
    };

    if let Some(name) = new_name {
        latest = Some(drive.rename_file(file_id, name).await?);
    }

    if let Some(f) = latest {
        Ok(f)
    } else {
        drive
            .files_get(file_id)
            .await
            .map_err(FilesystemError::from)
    }
}

async fn handle_refresh_folder(
    drive: &DriveClient,
    state_db: &Arc<Mutex<AccountStateDb>>,
    drive_id: &str,
    folder_id: &str,
) -> Result<usize, FilesystemError> {
    let shared_drive = (drive_id != DriveId::MY_DRIVE).then_some(drive_id);
    let files = drive.list_folder(folder_id, shared_drive).await?;
    let records: Vec<RemoteNodeRecord> = files
        .iter()
        .filter_map(|f| f.to_storage_record().ok())
        .collect();
    let count = records.len();
    let mut db = state_db
        .lock()
        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
    db.upsert_remote_nodes_batch(&records)?;
    Ok(count)
}

async fn handle_refresh_shared_drives(
    drive: &DriveClient,
    state_db: &Arc<Mutex<AccountStateDb>>,
) -> Result<usize, FilesystemError> {
    let drives = drive.drives_list_all().await?;
    let now = unix_now_secs();
    let records: Vec<SharedDriveRecord> = drives
        .into_iter()
        .filter_map(|d| {
            DriveId::new(&d.id).ok().map(|drive_id| SharedDriveRecord {
                drive_id,
                name: d.name,
                updated_at: now,
            })
        })
        .collect();
    let count = records.len();
    let mut db = state_db
        .lock()
        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
    db.replace_shared_drives(&records)?;
    Ok(count)
}

async fn handle_refresh_shared_with_me(
    drive: &DriveClient,
    state_db: &Arc<Mutex<AccountStateDb>>,
) -> Result<usize, FilesystemError> {
    let files = drive.list_shared_with_me().await?;
    let records: Vec<RemoteNodeRecord> = files
        .iter()
        .filter_map(|f| f.to_storage_record().ok())
        .collect();
    let count = records.len();
    let mut db = state_db
        .lock()
        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
    db.upsert_remote_nodes_batch(&records)?;
    Ok(count)
}

async fn handle_refresh_quota(
    drive: &DriveClient,
    state_db: &Arc<Mutex<AccountStateDb>>,
) -> Result<QuotaRecord, FilesystemError> {
    let about = drive.about_get().await?;
    let q = QuotaRecord {
        limit_bytes: about.storage_quota.limit,
        usage_bytes: about.storage_quota.usage,
        usage_in_drive_bytes: about.storage_quota.usage_in_drive,
        usage_in_trash_bytes: about.storage_quota.usage_in_drive_trash,
        updated_at: unix_now_secs(),
    };
    let db = state_db
        .lock()
        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
    db.save_quota(q)?;
    Ok(q)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
