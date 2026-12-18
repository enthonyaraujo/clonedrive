//! Local HTTP benchmark driver. Only mock loopback endpoints and disposable state.
use clonedrive_core::AccountId;
use clonedrive_drive_api::{
    AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig, StaticTokenProvider,
};
use clonedrive_storage::{AccountStateDb, TransferPriority};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, NetworkState, TransferEngine, TransferEngineConfig,
    new_download_job,
};
use std::sync::{Arc, Mutex};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let [_, url, output, limit, length, sha, md5] = args.as_slice() else {
        return Err("expected URL OUTPUT SLOTS BYTES SHA256 MD5".into());
    };
    let tmp = tempfile::tempdir()?;
    let slots = limit.parse::<usize>()?.clamp(1, 8);
    let (network, _controller) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(
        TransferEngineConfig {
            per_account_concurrency: slots,
            global_concurrency: slots,
            ..Default::default()
        },
        network,
    );
    let ctx = AccountTransferContext {
        account_id: AccountId::new(),
        drive: DriveClient::new(
            DriveEndpoints::for_local_mock(url)?,
            Arc::new(StaticTokenProvider::new("local-test")),
        )?,
        state_db: Arc::new(Mutex::new(AccountStateDb::open(
            &tmp.path().join("state.sqlite"),
        )?)),
        pacer: Arc::new(AdaptivePacer::new(PacerConfig::default())),
        account_semaphore: engine.new_account_semaphore(),
        quarantine_dir: tmp.path().join("quarantine"),
    };
    let job = new_download_job(
        "data",
        output,
        length.parse()?,
        Some(sha.clone()),
        Some(md5.clone()),
        None,
        None,
        false,
        false,
        TransferPriority::Interactive,
    );
    engine.download_now(&ctx, job).await?;
    Ok(())
}
