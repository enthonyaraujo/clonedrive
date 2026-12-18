#![forbid(unsafe_code)]

//! Criterion microbenchmarks for Stage 09 hot paths (`T9.3`, `PERFORMANCE_BASELINE.md` §6):
//! - `plan_three_way_sync` on 100,000 nodes (with 2,000 local renames + 1,000 edits)
//! - `upsert_remote_nodes_batch` on 10,000 SQLite WAL rows (`B-03`)
//! - `sanitize_remote_filename` & `redact_secrets` throughput

use clonedrive_core::{DriveId, FileId, redact_secrets, sanitize_remote_filename};
use clonedrive_storage::{AccountStateDb, RemoteNodeRecord, SyncMode};
use clonedrive_sync_engine::{
    BaseSnapshotNode, LocalSnapshotNode, MassDeletionPolicy, RemoteSnapshotNode,
    plan_three_way_sync,
};
use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use std::path::PathBuf;
use tempfile::TempDir;

fn build_reconciler_dataset(
    total_nodes: usize,
    renames: usize,
) -> (
    Vec<BaseSnapshotNode>,
    Vec<LocalSnapshotNode>,
    Vec<RemoteSnapshotNode>,
) {
    let mut base = Vec::with_capacity(total_nodes);
    let mut local = Vec::with_capacity(total_nodes);
    let mut remote = Vec::with_capacity(total_nodes);

    for i in 0..total_nodes {
        let fid = format!("f_{i:06}");
        let rel = PathBuf::from(format!("dir_{}/file_{i:06}.dat", i % 200));
        let sha = format!("sha256_{i:06}_abcdef0123456789");
        let rev = format!("rev_{i}");

        base.push(BaseSnapshotNode {
            file_id: fid.clone(),
            relative_path: rel.clone(),
            local_inode: Some(10_000 + i as u64),
            local_dev: Some(1),
            sha256: sha.clone(),
            head_revision_id: Some(rev.clone()),
            remote_parent_id: Some("root".to_owned()),
            remote_name: format!("file_{i:06}.dat"),
        });

        let local_rel = if i < renames {
            PathBuf::from(format!("dir_{}/renamed_{i:06}.dat", i % 200))
        } else {
            rel.clone()
        };
        local.push(LocalSnapshotNode {
            relative_path: local_rel,
            sha256: sha.clone(),
            size_bytes: 4096,
            inode: 10_000 + i as u64,
            dev: 1,
        });

        remote.push(RemoteSnapshotNode {
            file_id: fid,
            relative_path: rel,
            sha256: sha,
            head_revision_id: Some(rev),
            parent_id: Some("root".to_owned()),
            remote_name: format!("file_{i:06}.dat"),
            trashed: false,
        });
    }

    (base, local, remote)
}

fn build_remote_nodes(count: usize) -> Vec<RemoteNodeRecord> {
    let mut nodes = Vec::with_capacity(count);
    for i in 0..count {
        nodes.push(RemoteNodeRecord {
            file_id: FileId::new(format!("node_{i:06}")).expect("file id"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new(format!("dir_{:03}", i % 200)).expect("parent")),
            name: format!("document_{i:06}.pdf"),
            mime_type: "application/pdf".to_owned(),
            size_bytes: 16_384,
            md5_checksum: Some("d41d8cd98f00b204e9800998ecf8427e".to_owned()),
            sha256_checksum: Some("e3b0c44298fc1c149afbf4c8996fb924".to_owned()),
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: Some("2026-12-15T12:00:00Z".to_owned()),
            viewed_by_me_time: None,
            trashed: false,
            starred: i % 50 == 0,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 1_797_300_000,
        });
    }
    nodes
}

fn bench_reconciler_100k(c: &mut Criterion) {
    let (base, local, remote) = build_reconciler_dataset(100_000, 2_000);
    let mut group = c.benchmark_group("sync_reconciler");
    group.sample_size(10);
    group.bench_function("plan_three_way_100k_nodes_2k_renames", |b| {
        b.iter(|| {
            let plan = plan_three_way_sync(
                black_box(&base),
                black_box(&local),
                black_box(&remote),
                SyncMode::Mirror,
                &[],
                MassDeletionPolicy::default(),
                false,
            );
            black_box(plan.actions.len())
        });
    });
    group.finish();
}

fn bench_sqlite_batch_upsert_10k(c: &mut Criterion) {
    let nodes = build_remote_nodes(10_000);
    let mut group = c.benchmark_group("sqlite_storage");
    group.sample_size(10);
    group.bench_function("upsert_remote_nodes_batch_10k", |b| {
        b.iter_batched(
            || {
                let tmp = TempDir::new().expect("tempdir");
                let db = AccountStateDb::open(&tmp.path().join("bench.sqlite")).expect("db");
                (tmp, db)
            },
            |(_tmp, mut db)| {
                db.upsert_remote_nodes_batch(black_box(&nodes))
                    .expect("batch upsert");
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

fn bench_sanitizer_and_redactor(c: &mut Criterion) {
    c.bench_function("sanitize_remote_filename_valid", |b| {
        b.iter(|| sanitize_remote_filename(black_box("Relatório Financeiro Q4 2026 (Final).pdf")));
    });
    c.bench_function("redact_secrets_oauth_line", |b| {
        let sample = "Authorization: Bearer ya29.secret_tok client_secret=GOCSPX-abc123 callback=?code=4/xyz&state=s123";
        b.iter(|| redact_secrets(black_box(sample)));
    });
}

criterion_group!(
    benches,
    bench_reconciler_100k,
    bench_sqlite_batch_upsert_10k,
    bench_sanitizer_and_redactor
);
criterion_main!(benches);
