use md5::{Digest as _, Md5};
use sha2::Sha256;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Computed binary digests for a local file (`XFER-08`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedChecksums {
    pub sha256_hex: String,
    pub md5_hex: String,
    pub bytes_hashed: u64,
}

/// Integrity verification policy distinguishing binary Drive files from native Google Workspace
/// documents (`XFER-08`, `AGENTS.md` §3.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecksumExpectation {
    /// Standard binary Drive file where SHA-256 and/or MD5 checksums MUST match before commit.
    Binary {
        expected_sha256: Option<String>,
        expected_md5: Option<String>,
    },
    /// Native Google Workspace document export (Docs/Sheets/Slides) for which Drive API v3 does
    /// not expose server-side content checksums (`null`). Never fabricates a fake server hash.
    WorkspaceNoServerChecksum,
}

/// Streaming dual hasher computing SHA-256 and MD5 in a single constant-memory pass (`O(1)` RAM).
#[derive(Debug, Default)]
pub struct StreamingDualHasher {
    sha256: Sha256,
    md5: Md5,
    bytes: u64,
}

impl StreamingDualHasher {
    /// Creates an empty dual hasher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds `chunk` into both SHA-256 and MD5 state machines.
    pub fn update(&mut self, chunk: &[u8]) {
        self.sha256.update(chunk);
        self.md5.update(chunk);
        self.bytes = self.bytes.saturating_add(chunk.len() as u64);
    }

    /// Streams an existing file from disk in fixed 64 KiB chunks into the dual hasher.
    pub fn update_from_file(&mut self, path: &Path) -> std::io::Result<u64> {
        self.update_from_reader(File::open(path)?)
    }

    /// Hash a descriptor opened by the caller with its own containment checks.
    pub fn update_from_reader(&mut self, mut file: File) -> std::io::Result<u64> {
        let mut buf = vec![0_u8; 64 * 1024];
        let mut total = 0_u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            self.update(&buf[..n]);
            total = total.saturating_add(n as u64);
        }
        Ok(total)
    }

    /// Finalizes and returns lowercase hexadecimal SHA-256 and MD5 digests.
    pub fn finalize(self) -> ComputedChecksums {
        let sha_digest = self.sha256.finalize();
        let md5_digest = self.md5.finalize();
        ComputedChecksums {
            sha256_hex: to_hex(&sha_digest),
            md5_hex: to_hex(&md5_digest),
            bytes_hashed: self.bytes,
        }
    }
}

/// Computes streaming SHA-256 and MD5 for a file on disk using fixed 64 KiB buffers.
pub fn hash_file_streaming(path: &Path) -> std::io::Result<ComputedChecksums> {
    let mut hasher = StreamingDualHasher::new();
    hasher.update_from_file(path)?;
    Ok(hasher.finalize())
}

/// Checks computed checksums against `expectation`, returning `Err((algorithm, expected, actual))`
/// on mismatch.
pub fn validate_checksums(
    computed: &ComputedChecksums,
    expectation: &ChecksumExpectation,
) -> Result<(), (&'static str, String, String)> {
    match expectation {
        ChecksumExpectation::WorkspaceNoServerChecksum => Ok(()),
        ChecksumExpectation::Binary {
            expected_sha256,
            expected_md5,
        } => {
            if let Some(exp_sha) = expected_sha256.as_deref().filter(|s| !s.trim().is_empty())
                && !computed.sha256_hex.eq_ignore_ascii_case(exp_sha.trim())
            {
                return Err((
                    "SHA-256",
                    exp_sha.trim().to_owned(),
                    computed.sha256_hex.clone(),
                ));
            }
            if let Some(exp_md5) = expected_md5.as_deref().filter(|s| !s.trim().is_empty())
                && !computed.md5_hex.eq_ignore_ascii_case(exp_md5.trim())
            {
                return Err(("MD5", exp_md5.trim().to_owned(), computed.md5_hex.clone()));
            }
            Ok(())
        }
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_dual_hasher_matches_known_vectors() {
        let mut h = StreamingDualHasher::new();
        h.update(b"hello ");
        h.update(b"world");
        let res = h.finalize();
        assert_eq!(res.bytes_hashed, 11);
        assert_eq!(
            res.sha256_hex,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
        assert_eq!(res.md5_hex, "5eb63bbbe01eeed093cb22bb8f5acdc3");
    }
}
