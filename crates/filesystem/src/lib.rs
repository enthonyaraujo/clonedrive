#![forbid(unsafe_code)]

//! Unprivileged FUSE3 virtual drive filesystem (`Stage 07`: Phase 07a RO + Range Streaming +
//! Recovery -> Phase 07b Safe RW Staging).

pub mod bridge;
pub mod error;
pub mod fs;
pub mod mount;
pub mod reader;
pub mod recovery;
pub mod stubs;
pub mod writer;

pub use bridge::{BRIDGE_CHANNEL_CAPACITY, DEFAULT_BRIDGE_TIMEOUT, FuseAsyncBridge};
pub use error::FilesystemError;
pub use fs::{
    CloneDriveFuseFs, GOOGLE_FOLDER_MIME, MY_DRIVE_DIR_NAME, SHARED_DRIVES_DIR_NAME,
    SHARED_WITH_ME_DIR_NAME, disambiguate_sibling_names,
};
pub use mount::{FuseMountConfig, FuseMountMode, MountedFuseSession, mount_virtual_drive};
pub use reader::{INITIAL_PREFETCH_BYTES, MAX_PREFETCH_BYTES, SparseRangeReader};
pub use recovery::{
    StaleMountRecoveryOutcome, is_clonedrive_mounted_in_mountinfo, is_managed_mountpoint,
    is_stale_enotconn, parse_clonedrive_mountinfo_paths, recover_all_managed_stale_mounts,
    recover_stale_mountpoint,
};
pub use stubs::{
    GOOGLE_DOC_MIME, GOOGLE_DRAWING_MIME, GOOGLE_FORM_MIME, GOOGLE_SHEET_MIME, GOOGLE_SLIDES_MIME,
    WorkspaceStubPayload, apply_workspace_stub_extension, build_workspace_stub_bytes,
    canonical_workspace_web_url, is_workspace_stub_mime, open_workspace_stub_in_browser,
    parse_and_validate_workspace_stub, workspace_stub_extension,
};
pub use writer::{
    DEFAULT_WRITEBACK_DEBOUNCE, FuseMassDeletionGuard, FuseWriteBackCoordinator,
    LOCAL_PROVISIONAL_PREFIX, is_provisional_file_id, new_provisional_file_id, upload_dirty_inode,
};

/// Filesystem crate version.
pub const FILESYSTEM_VERSION: &str = env!("CARGO_PKG_VERSION");
