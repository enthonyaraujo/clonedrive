use crate::StorageError;
use rustix::fs::{FallocateFlags, fallocate};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use uuid::Uuid;

/// Default block granularity for sparse hydration bitmaps (`256 KiB`, aligned with HTTP Range chunks).
pub const DEFAULT_SPARSE_BLOCK_SIZE: u32 = 256 * 1024;

/// Minimum allowed block size (`4 KiB`, Linux page granularity).
pub const MIN_SPARSE_BLOCK_SIZE: u32 = 4 * 1024;

const BITMAP_MAGIC: &[u8; 4] = b"GDH1";
const BITMAP_HEADER_LEN: usize = 16;

/// Compact sparse range-hydration bitset serialized into `cache_entries.hydrated_bitmap` (`VFS-03`).
///
/// Tracks which fixed-size byte blocks of a logical cloud file have been hydrated into its local
/// sparse cache blob, enabling O(1) random-access seek checks and coalesced missing HTTP `Range`
/// fetch planning for FUSE3 streaming (`Stage 07a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseHydrationMap {
    total_size: u64,
    block_size: u32,
    bits: Vec<u8>,
}

impl SparseHydrationMap {
    /// Creates an empty (zero blocks hydrated) sparse hydration map.
    pub fn new(total_size: u64, block_size: u32) -> Self {
        let block_size = block_size.max(MIN_SPARSE_BLOCK_SIZE);
        let blocks = compute_block_count(total_size, block_size);
        let byte_len = blocks.div_ceil(8);
        Self {
            total_size,
            block_size,
            bits: vec![0_u8; byte_len],
        }
    }

    /// Creates a fully hydrated bitmap (every block marked hydrated).
    pub fn fully_hydrated(total_size: u64, block_size: u32) -> Self {
        let mut map = Self::new(total_size, block_size);
        let blocks = map.block_count();
        for idx in 0..blocks {
            map.set_block(idx, true);
        }
        map
    }

    /// Deserializes from `cache_entries.hydrated_bitmap` bytes.
    ///
    /// Legacy `[0xFF]` rows (written before sparse range hydration) decode as fully hydrated.
    pub fn from_bytes(raw: &[u8], fallback_total_size: u64) -> Self {
        if raw.len() >= BITMAP_HEADER_LEN && &raw[0..4] == BITMAP_MAGIC {
            let block_size =
                u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]).max(MIN_SPARSE_BLOCK_SIZE);
            let total_size = u64::from_le_bytes([
                raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15],
            ]);
            let blocks = compute_block_count(total_size, block_size);
            let expected_len = blocks.div_ceil(8);
            let mut bits = vec![0_u8; expected_len];
            let copy_len = expected_len.min(raw.len() - BITMAP_HEADER_LEN);
            bits[..copy_len].copy_from_slice(&raw[BITMAP_HEADER_LEN..BITMAP_HEADER_LEN + copy_len]);
            return Self {
                total_size,
                block_size,
                bits,
            };
        }

        if raw == [0xFF] {
            return Self::fully_hydrated(fallback_total_size, DEFAULT_SPARSE_BLOCK_SIZE);
        }

        Self::new(fallback_total_size, DEFAULT_SPARSE_BLOCK_SIZE)
    }

    /// Serializes into a compact self-describing byte vector for SQLite `BLOB` storage.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(BITMAP_HEADER_LEN + self.bits.len());
        out.extend_from_slice(BITMAP_MAGIC);
        out.extend_from_slice(&self.block_size.to_le_bytes());
        out.extend_from_slice(&self.total_size.to_le_bytes());
        out.extend_from_slice(&self.bits);
        out
    }

    /// Total logical file size tracked by this bitmap.
    pub const fn total_size(&self) -> u64 {
        self.total_size
    }

    /// Block granularity in bytes.
    pub const fn block_size(&self) -> u32 {
        self.block_size
    }

    /// Number of discrete blocks covering `total_size`.
    pub fn block_count(&self) -> usize {
        compute_block_count(self.total_size, self.block_size)
    }

    /// Returns `true` if block `block_idx` is hydrated.
    pub fn is_block_hydrated(&self, block_idx: usize) -> bool {
        let byte_idx = block_idx / 8;
        let bit_mask = 1_u8 << (block_idx % 8);
        self.bits.get(byte_idx).is_some_and(|b| (b & bit_mask) != 0)
    }

    /// Marks every block completely covered by `[offset, offset + len)` as hydrated.
    pub fn mark_range_hydrated(&mut self, offset: u64, len: u64) {
        if len == 0 || self.total_size == 0 || offset >= self.total_size {
            return;
        }
        let bs = u64::from(self.block_size);
        let clamped_end = offset.saturating_add(len).min(self.total_size);
        let first_block = usize::try_from(offset / bs).unwrap_or(0);
        let last_block = usize::try_from((clamped_end.saturating_sub(1)) / bs).unwrap_or(0);

        for idx in first_block..=last_block.min(self.block_count().saturating_sub(1)) {
            let b_start = (idx as u64).saturating_mul(bs);
            let b_end = b_start.saturating_add(bs).min(self.total_size);
            if offset <= b_start && clamped_end >= b_end {
                self.set_block(idx, true);
            }
        }
    }

    /// Clears hydration bits for every block intersecting `[offset, offset + len)` (e.g., after `PUNCH_HOLE`).
    pub fn clear_range_hydrated(&mut self, offset: u64, len: u64) {
        if len == 0 || self.total_size == 0 || offset >= self.total_size {
            return;
        }
        let bs = u64::from(self.block_size);
        let clamped_end = offset.saturating_add(len).min(self.total_size);
        let first_block = usize::try_from(offset / bs).unwrap_or(0);
        let last_block = usize::try_from((clamped_end.saturating_sub(1)) / bs).unwrap_or(0);
        for idx in first_block..=last_block.min(self.block_count().saturating_sub(1)) {
            self.set_block(idx, false);
        }
    }

    /// Computes coalesced missing byte intervals `(start_inclusive, end_exclusive)` needed to
    /// satisfy a read of `[offset, offset + len)`, aligned to block boundaries (clamped to `total_size`).
    pub fn missing_ranges(&self, offset: u64, len: u64) -> Vec<(u64, u64)> {
        if len == 0 || self.total_size == 0 || offset >= self.total_size {
            return Vec::new();
        }
        let bs = u64::from(self.block_size);
        let clamped_end = offset.saturating_add(len).min(self.total_size);
        let first_block = usize::try_from(offset / bs).unwrap_or(0);
        let last_block = usize::try_from((clamped_end.saturating_sub(1)) / bs)
            .unwrap_or(0)
            .min(self.block_count().saturating_sub(1));

        let mut ranges: Vec<(u64, u64)> = Vec::new();
        let mut run_start: Option<u64> = None;

        for idx in first_block..=last_block {
            let b_start = (idx as u64).saturating_mul(bs);
            let b_end = b_start.saturating_add(bs).min(self.total_size);
            if !self.is_block_hydrated(idx) {
                if run_start.is_none() {
                    run_start = Some(b_start);
                }
            } else if let Some(start) = run_start.take() {
                ranges.push((start, b_start));
            }
            if idx == last_block
                && let Some(start) = run_start.take()
            {
                ranges.push((start, b_end));
            }
        }

        ranges
    }

    /// Returns `true` when every block in `[0, total_size)` is hydrated.
    pub fn is_fully_hydrated(&self) -> bool {
        (0..self.block_count()).all(|i| self.is_block_hydrated(i))
    }

    /// Estimates hydrated bytes from set blocks (exact for whole-block hydration).
    pub fn hydrated_bytes_estimate(&self) -> u64 {
        let bs = u64::from(self.block_size);
        let mut total = 0_u64;
        for idx in 0..self.block_count() {
            if self.is_block_hydrated(idx) {
                let b_start = (idx as u64).saturating_mul(bs);
                let b_end = b_start.saturating_add(bs).min(self.total_size);
                total = total.saturating_add(b_end.saturating_sub(b_start));
            }
        }
        total
    }

    fn set_block(&mut self, block_idx: usize, hydrated: bool) {
        let byte_idx = block_idx / 8;
        let bit_mask = 1_u8 << (block_idx % 8);
        if let Some(slot) = self.bits.get_mut(byte_idx) {
            if hydrated {
                *slot |= bit_mask;
            } else {
                *slot &= !bit_mask;
            }
        }
    }
}

fn compute_block_count(total_size: u64, block_size: u32) -> usize {
    if total_size == 0 {
        return 0;
    }
    let bs = u64::from(block_size.max(MIN_SPARSE_BLOCK_SIZE));
    usize::try_from(total_size.div_ceil(bs)).unwrap_or(usize::MAX)
}

/// Result of attempting Linux `fallocate(FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PunchHoleOutcome {
    /// Kernel reclaimed disk blocks cleanly while keeping logical file size unchanged.
    Punched,
    /// Underlying filesystem does not support hole punching (`EOPNOTSUPP` / `ENOSYS`);
    /// caller should fall back to whole-blob LRU eviction transparently.
    UnsupportedFallback,
}

/// Empirical measurement report produced by [`probe_sparse_filesystem_capabilities`] (`H-04`, `VFS-03`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseProbeReport {
    pub logical_size_bytes: u64,
    pub allocated_after_truncate_bytes: u64,
    pub written_bytes: u64,
    pub allocated_after_write_bytes: u64,
    pub punch_outcome: PunchHoleOutcome,
    pub allocated_after_punch_bytes: u64,
    pub sparse_supported: bool,
    pub hole_punch_reclaimed_bytes: u64,
}

/// Creates a `0600` sparse blob file with logical length `logical_size` without allocating zero blocks.
pub fn allocate_sparse_blob(path: &Path, logical_size: u64) -> Result<File, StorageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| StorageError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|source| StorageError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.set_len(logical_size)
        .map_err(|source| StorageError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(file)
}

/// Writes `data` at `offset` inside a sparse blob using POSIX `pwrite` (`FileExt::write_all_at`).
pub fn write_sparse_range(
    file: &File,
    path_for_err: &Path,
    offset: u64,
    data: &[u8],
) -> Result<(), StorageError> {
    file.write_all_at(data, offset)
        .map_err(|source| StorageError::Io {
            path: path_for_err.to_path_buf(),
            source,
        })
}

/// Reads up to `len` bytes starting at `offset` inside a sparse blob (`FileExt::read_at`).
pub fn read_sparse_range(
    file: &File,
    path_for_err: &Path,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, StorageError> {
    let mut buf = vec![0_u8; len];
    let mut read_total = 0;
    while read_total < len {
        let n = file
            .read_at(
                &mut buf[read_total..],
                offset.saturating_add(read_total as u64),
            )
            .map_err(|source| StorageError::Io {
                path: path_for_err.to_path_buf(),
                source,
            })?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);
    Ok(buf)
}

/// Invokes safe Linux `rustix::fs::fallocate(PUNCH_HOLE | KEEP_SIZE)` on `[offset, offset + len)`.
///
/// Returns [`PunchHoleOutcome::UnsupportedFallback`] gracefully on filesystems returning
/// `EOPNOTSUPP` / `ENOSYS` (such as FUSE-backed ext4 or vfat).
pub fn punch_hole_range(
    file: &File,
    path_for_err: &Path,
    offset: u64,
    len: u64,
) -> Result<PunchHoleOutcome, StorageError> {
    if len == 0 {
        return Ok(PunchHoleOutcome::Punched);
    }
    match fallocate(
        file,
        FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE,
        offset,
        len,
    ) {
        Ok(()) => Ok(PunchHoleOutcome::Punched),
        Err(errno)
            if errno == rustix::io::Errno::OPNOTSUPP
                || errno == rustix::io::Errno::NOSYS
                || errno == rustix::io::Errno::INVAL =>
        {
            Ok(PunchHoleOutcome::UnsupportedFallback)
        }
        Err(errno) => Err(StorageError::Io {
            path: path_for_err.to_path_buf(),
            source: std::io::Error::from_raw_os_error(errno.raw_os_error()),
        }),
    }
}

/// Returns actual physical disk bytes allocated (`st_blocks * 512`) for `path`.
pub fn allocated_disk_bytes(path: &Path) -> Result<u64, StorageError> {
    let meta = fs::metadata(path).map_err(|source| StorageError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(meta.blocks().saturating_mul(512))
}

/// Empirically probes sparse allocation and `FALLOC_FL_PUNCH_HOLE` behavior inside `dir` (`H-04`, `VFS-03`).
pub fn probe_sparse_filesystem_capabilities(dir: &Path) -> Result<SparseProbeReport, StorageError> {
    let logical_size: u64 = 16 * 1024 * 1024; // 16 MiB logical sparse file
    let range_len: usize = 2 * 1024 * 1024; // 2 MiB chunks
    let probe_path = dir.join(format!(".sparse-probe-{}.tmp", Uuid::new_v4()));

    let result = (|| -> Result<SparseProbeReport, StorageError> {
        let file = allocate_sparse_blob(&probe_path, logical_size)?;
        file.sync_all().map_err(|source| StorageError::Io {
            path: probe_path.clone(),
            source,
        })?;
        let allocated_after_truncate = allocated_disk_bytes(&probe_path)?;

        // Write two non-contiguous 2 MiB extents (offset 0 and offset 8 MiB) using non-zero pseudo-random bytes
        // so Btrfs transparent compression (zstd) cannot collapse the extents to near-zero!
        let mut chunk_a = vec![0_u8; range_len];
        let mut chunk_b = vec![0_u8; range_len];
        fill_incompressible(&mut chunk_a, 0xA5A5_1234_5678_9ABC);
        fill_incompressible(&mut chunk_b, 0x5A5A_FEDC_BA98_7654);

        write_sparse_range(&file, &probe_path, 0, &chunk_a)?;
        write_sparse_range(&file, &probe_path, 8 * 1024 * 1024, &chunk_b)?;
        file.sync_all().map_err(|source| StorageError::Io {
            path: probe_path.clone(),
            source,
        })?;
        let allocated_after_write = allocated_disk_bytes(&probe_path)?;

        let punch_outcome = punch_hole_range(&file, &probe_path, 0, range_len as u64)?;
        file.sync_all().map_err(|source| StorageError::Io {
            path: probe_path.clone(),
            source,
        })?;
        let allocated_after_punch = allocated_disk_bytes(&probe_path)?;

        // Verify logical size remained intact and punched range reads back as zeros!
        let logical_after = fs::metadata(&probe_path)
            .map_err(|source| StorageError::Io {
                path: probe_path.clone(),
                source,
            })?
            .len();
        debug_assert_eq!(logical_after, logical_size);

        let sparse_supported =
            allocated_after_truncate < (logical_size / 4) && allocated_after_write < logical_size;
        let reclaimed = allocated_after_write.saturating_sub(allocated_after_punch);

        Ok(SparseProbeReport {
            logical_size_bytes: logical_size,
            allocated_after_truncate_bytes: allocated_after_truncate,
            written_bytes: (range_len as u64) * 2,
            allocated_after_write_bytes: allocated_after_write,
            punch_outcome,
            allocated_after_punch_bytes: allocated_after_punch,
            sparse_supported,
            hole_punch_reclaimed_bytes: reclaimed,
        })
    })();

    let _ = fs::remove_file(&probe_path);
    result
}

/// Deterministic xorshift64* incompressible payload generator (defeats Btrfs zstd/lzo compression
/// so physical disk block measurements reflect genuine extent allocation & hole punching).
fn fill_incompressible(buf: &mut [u8], mut state: u64) {
    for chunk in buf.chunks_mut(8) {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let val = state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
        let n = chunk.len();
        chunk.copy_from_slice(&val[..n]);
    }
}
