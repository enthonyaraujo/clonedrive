# Resiliência, verificação de 16 cenários e relatório de imersão por injeção de falhas (`T9.2` / `REL-01`)

[Original em inglês](../../audits/SOAK_TEST_REPORT.md) · [Documentação em português](../README.md)

**Projeto:** CloneDrive (Native Linux Google Drive Client em Rust)
**Etapa:** 09 — Endurecimento de segurança, teste de imersão e otimização de desempenho
**Tarefa:** `ETAPA 09 - T9.2`
**Data:** 2026-12-15
**Ambiente da máquina:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, `valgrind-3.28.0`, `/dev/fuse` + `fusermount3`
**Situação:** **16/16 Cenários obrigatórios PASS + 10,000-caso `proptest` PASS + Alta Intensidade de Injecção por Falha PASS + Valgrind 0 Definite Leaks PASS** *(24 horas wall-clock burn-in arnês e sintético Google E2E pendente durante a noite / credenciated execução pré-lançamento — ver § 5)*

---

## 1. Resumo e falha detectada no teste de estabilidade

- **16 / 16 Cenários obrigatórios (`TS-01`..`TS-16`)** verificado ao vivo no `cargo test --workspace` (**137 passado, 0 falhou**).
- **10,000-Case `proptest` Sync Oracle** (`proptest_10000_cases_sync_oracle_four_mathematical_invariants`) verificado **0 perda de dados local não sincronizada, 100% de idempotência, convergência e contenção de raiz**.
- **Erro de Resiliência Real Captado e Fixo (`RES-01`):** Correndo o caos do Etapa 09 embeber-se de falhas transientes `429 rateLimitExceeded` expostas que `SyncReconciler::reconcile_root` invocou `DriveChangesPoller::poll_drive_shared` diretamente sem roteamento através `AccountTransferContext::pacer`. Corrigido no `crates/sync-engine/src/reconciler.rs` ao envolver a fase de votação da API de alterações no `ctx.pacer.wait_turn()` / `record_failure()` backoff exponencial + jitter retry (`T-D03`, `TS-11`).
- **60-Segunda Mancha de Injecção por Falha de Alta Intensidade 3-Account (Lançamento):** Executado **159 rodadas de caos total** (591 uploads, 477 downloads, 114 corridas TOCTOU de carga média, 477 `SIGKILL` `storage_journal` quebras em todas as 4 fases, 474 corrupções limpas/suja de bits, 714 despejos de LRU bifásicos, e 477 `PRAGMA integrity_check` + `PRAGMA foreign_key_check` asserções) com **0 perda de dados**, **0 sobreposições silenciosas**, **`PRAGMA integrity_check = ok`**, **RSS plano delimitado (`19.5 MiB` pico em 3 contas simultâneas + 3 servidores simulados)**.
- **Verificação Valgrind Memcheck (`valgrind-3.28.0`):** `181,264` alocs / `181,196` livres (`130.9 MB` alocados), **`definitely lost: 0 bytes in 0 blocks`**, **`indirectly lost: 0 bytes in 0 blocks`**, **`ERROR SUMMARY: 0 errors from 0 contexts`**.

---

## 2. Matriz de cobertura obrigatória de 16 cenários (`TS-01`..`TS-16`)

Verificado programaticamente pelo `tests/resilience/tests/soak_and_matrix.rs::ts_01_through_ts_16_mandatory_scenario_coverage_audit` e executado ao vivo via `cargo test --workspace`:

| Cenário | Descrição | Função de teste automatizada e Crate | Resultado ao Vivo |
|---|---|---|---|
| **`TS-01`** | Pequenos e grandes arquivos (0 B .. 2 GiB streaming, RSS plana) | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts01_edge_sizes_upload_and_download_roundtrip` & `ts01_two_gib_streaming_upload_and_download_flat_rss` | **PASS** |
| **`TS-02`** | Arquivos 10,000 em uma pasta (paginada, GUI virtualizada, FUSE `readdir`) | `crates/filesystem/tests/t71_fuse_ro_mount.rs::ts02_fuse3_ro_browses_10000_items_with_zero_media_downloads_and_enforces_ro` + `clonedrive-gui --audit-files-10k 120` | **PASS** |
| **`TS-03`** | Hierarquias profundas de diretórios (25–50 níveis aninhados) | `crates/sync-engine/tests/t51_watcher_filter_guard.rs::ts03_deep_directory_tree_50_levels_iterative_scan` & `ts03_deep_directory_tree_30_levels_live_inotify_watch` + `t71::ts03` | **PASS** |
| **`TS-04`** | Duplicar nomes de irmãos, caracteres Unicode e especiais | `crates/sync-engine/tests/t51_watcher_filter_guard.rs::ts04_special_characters_unicode_and_duplicate_disambiguation` + `t53::ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload` | **PASS** |
| **`TS-05`** | Edições simultâneas e corrida TOCTOU de carga média (`revisions.list`) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs::ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved` & `ts05_preflight_conflict_and_remote_delete_of_locally_modified_preserve_both` | **PASS** |
| **`TS-06`** | Perda de rede no meio do carregamento/download (`308`, intervalo `206`, pausa offline) | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts06_mid_chunk_upload_tcp_drop_probes_308_and_resumes`, `ts06_expired_session_410_restarts_and_completes`, `ts06_mid_download_tcp_drop_resumes_via_http_range_206`, `ts06_network_manager_offline_pauses_and_resumes_cleanly` | **PASS** |
| **`TS-07`** | Falha `SIGKILL` em todas as 4 fases `storage_journal` | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently` + `t41::ts07` | **PASS** |
| **`TS-08`** | Reiniciar e recuperar o ponto de montagem FUSE velho (`ENOTCONN`) | `crates/filesystem/tests/t74_stale_mount_recovery.rs::ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts` | **PASS** |
| **`TS-09`** | Disco cheio (`ENOSPC`) pausa graciosa e guarda de disco baixo | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts09_enospc_write_failure_preserves_existing_blob_and_sqlite_state`, `t62::ts09`, `t41::ts09` | **PASS** |
| **`TS-10`** | Expirado/revogado OAuth tokens (`401` single-flight, `invalid_grant`) | `crates/auth/tests/ts10_oauth_lifecycle.rs::ts10_concurrent_401_triggers_exactly_one_serialized_refresh`, `ts10_invalid_grant_transitions_to_reauth_required_with_testing_mode_hint`, `ts10_logout_revokes_remotely_and_removes_stored_secret` | **PASS** |
| **`TS-11`** | Tempestades-limite de taxa (`429`/`403`/`503`) e quotas de 750 GB/dia | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts11_rate_limit_storm_429_403_503_recovers_without_loss` & `ts11_daily_750gb_upload_quota_pauses_queue_without_retry_storm` | **PASS** |
| **`TS-12`** | Exclusões em massa (>50 arquivos / >20% disjuntor) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs::ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation` + `cli_sync_json` | **PASS** |
| **`TS-13`** | Cache bit-flip corrupção (limpa auto-cura, quarentena suja) | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty` | **PASS** |
| **`TS-14`** | Operações de sincronização simultânea multi-threads e FUSE3 RW | `crates/filesystem/tests/t73_vfs08_rw_staging.rs::t73_conflict_preservation_and_ts14_multithreaded_concurrency` + `t53::ts14` | **PASS** |
| **`TS-15`** | & Retomar o sistema (sinal `PrepareForSleep` D-Bus) | `crates/daemon/tests/lifecycle_sleep_ts15.rs::ts15_prepare_for_sleep_suspends_checkpoints_and_polls_changes_on_resume` | **PASS** |
| **`TS-16`** | Isolamento de várias contas (DB, cache, fichas, montagens, D-Bus) | `crates/daemon/tests/multi_account_isolation.rs::ts16_two_concurrent_accounts_are_strictly_isolated_end_to_end` | **PASS** |

---

## 3. Resultados de imersão contínua de alta intensidade com injeção de falhas (Lançamento)

Comando executado ao vivo no Fedora 45:

```bash
CLONEDRIVE_SOAK_SECS=60 cargo test --release -p clonedrive-resilience \
  --test soak_and_matrix resilience_fault_injection_soak_24h -- --ignored --nocapture
```

Resultado medido:

| Métrico | Valor medido | Alvo / Invariante |
|---|---|---|
| Contas Isoladas Concorrentes | `3` | Isolamento de várias contas (`TS-16`) |
| Duração da parede | `60.23 s` (`60,228 ms`) | Queimadura acelerada de alta intensidade |
| Rondas Completas do Caos | `159` | Ciclo contínuo multi-fault |
| Espelho Sincronizar Envios / Downloads | `591` / `477` | 100% SHA-256 verificado |
| Falhas Transientes de Limite de Taxa `429` Sobrevividas | Ciclos `53` (cada terceira volta × 3 contas) | Auto- copiado através do `AdaptivePacer` (`RES-01`) |
| Corridas TOCTOU de Carga Média Preservadas | `114` | **0 sobreposições silenciosas; ambas as versões preservadas** |
| `storage_journal` `SIGKILL` colisões recuperadas | `477` (todas as 4 fases de falha) | **100% recuperação idempotente** |
| Bloco limpo Bit-Flips Auto-Curado | `237` | Auto-evitado para reidratação |
| Bloco Sujo Bit-Flips Quarantined | `237` | O envio foi interrompido; zero nuvem corrompida escreve |
| Evições LRU de duas fases | `714` | Cap aplicado sem tocar manchas sujas |
| SQLite `PRAGMA integrity_check` e FK Verificações | `477 / 477` (`ok`, 0 linhas FK) | **0 Corrupções de DB** |
| Perda de dados locais não sincronizada | **`0`** | **Invariante obrigatório de perda zero `REL-01`** |
| Processo RSS (Iniciar -> Fim / Pico) | `5.1 MiB` -> `19.5 MiB` / `19.5 MiB` | Memória plana delimitada através de 159 rodadas |

---

## 4. Verificação Valgrind Memcheck (`valgrind-3.28.0`)

Comando executado ao vivo no binário de lançamento (`8` rodadas completas de injeção de falhas em contas concorrentes `2`):

```bash
CLONEDRIVE_SOAK_SECS=1 CLONEDRIVE_SOAK_MAX_ROUNDS=8 \
  valgrind --leak-check=summary --errors-for-leak-kinds=definite \
  target/release/deps/soak_and_matrix-* resilience_fault_injection_soak_ci --exact --nocapture
```

Resumo verbatim Valgrind:

```text
SOAK_RESULT rounds=8 elapsed_ms=7006 uploads=16 downloads=16 toctou_preserved=2
  journal_recovered=16 clean_healed=8 dirty_quarantined=8 lru_evicted=20 integrity_checks=16
HEAP SUMMARY:
    in use at exit: 24,660 bytes in 68 blocks
  total heap usage: 181,264 allocs, 181,196 frees, 130,889,244 bytes allocated
LEAK SUMMARY:
   definitely lost: 0 bytes in 0 blocks
   indirectly lost: 0 bytes in 0 blocks
     possibly lost: 48 bytes in 1 blocks
   still reachable: 24,612 bytes in 74 blocks
ERROR SUMMARY: 0 errors from 0 contexts (suppressed: 0 from 0)
```

---

## 5. Pendências para o lançamento (`REL-01`)

Por `AGENTS.md` §1 (previsões de teste fabricadas a zero), duas execuções de tempo/credencial-gated não podem ser concluídas dentro de uma única sessão interativa sem credenciamento e são empacotadas para execução do mantenedor antes de marcar `v1.0.0` (`T10.3`):

1. **Cheio de 24 horas na parede Overnight Burn-In:** Pronto via [`scripts/run-soak-24h.sh`](../../../scripts/run-soak-24h.sh) (`CLONEDRIVE_SOAK_SECS=86400`), usando exatamente o mesmo arnês `resilience_fault_injection_soak_24h` verificado validado acima.
2. **Conta de teste E2E do Google sintético ao vivo (`L6`):** Requer uma conta de teste do Google sintético não-pessoal dedicada com credenciais OAuth do modo BYOC/Testing (`docs/security/OAUTH_BYOC_GUIDE.md`) para confirmar atualização ao vivo do OAuth, uploads/downloads/mudanças/exportações da API do Drive v3 e unidades compartilhadas antes do `v1.0.0`.
