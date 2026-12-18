#![forbid(unsafe_code)]

//! Persistent, resumable upload and download transfer engine (`T4.1`–`T4.2`).

pub mod bandwidth;
pub mod checksum;
pub mod engine;
pub mod error;
pub mod network;
mod pipeline;
pub mod queue;
mod rate;
pub mod staging;

pub use bandwidth::BandwidthLimiter;
pub use checksum::{
    ChecksumExpectation, ComputedChecksums, StreamingDualHasher, hash_file_streaming,
    validate_checksums,
};
pub use engine::{
    AccountTransferContext, TransferEngine, TransferEngineConfig, TransferProgressEvent,
};
pub use error::{TransferError, is_enospc};
pub use network::{ManualNetworkController, NetworkMonitor, NetworkState};
pub use queue::{
    BootRecoveryReport, DEFAULT_UPLOAD_CHUNK_BYTES, UPLOAD_CHUNK_ALIGNMENT_BYTES, align_chunk_size,
    new_download_job, new_upload_job, recover_transfer_queue_on_boot,
};
pub use staging::{AtomicStagingWriter, StagingFaultPoint, default_part_path};
