#!/usr/bin/env bash
set -euo pipefail

# CloneDrive Stage 09 / REL-01 24-Hour Continuous Fault-Injection Soak Runner
# Usage:
#   ./scripts/run-soak-24h.sh            # defaults to 86400s (24 hours)
#   CLONEDRIVE_SOAK_SECS=3600 ./scripts/run-soak-24h.sh

SOAK_SECS="${CLONEDRIVE_SOAK_SECS:-86400}"
OUT_DIR="benchmarks/results"
mkdir -p "$OUT_DIR"
LOG_FILE="$OUT_DIR/soak-$(date -u +%Y%m%dT%H%M%SZ).log"

echo "Starting CloneDrive continuous fault-injection soak for ${SOAK_SECS}s..."
echo "Logging to: ${LOG_FILE}"

CLONEDRIVE_SOAK_SECS="$SOAK_SECS" \
  cargo test --release --locked -p clonedrive-resilience --test soak_and_matrix \
    resilience_fault_injection_soak_24h -- --ignored --nocapture \
    2>&1 | tee "$LOG_FILE"
