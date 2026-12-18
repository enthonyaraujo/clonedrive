# Projeto do cache e recuperação após falhas (`crates/storage`)

[Original em inglês](../../architecture/CACHE_DESIGN.md) · [Documentação em português](../README.md)

**Situação:** Fase 06 (`T6.1` implementado); `T6.2` LRU/sparse e `T6.3` offline pinning follow in Stage 06)
**Âmbito:** Formal SQLite WAL <-> consistência de cache física (`T-T04`, `T-T05`, `T-D04`, `SYNC-11`, `VFS-03`, `VFS-05`, `VFS-06`, `PERF-09`, `PERF-10`).

---

## 1. Organização por conta (`0700`)

Cada conta do Google vinculada possui diretórios estritamente isolados, somente para proprietários (`0700`) resolvidos via `AppPaths::account_paths(account_id)`:

```text
~/.local/state/clonedrive/accounts/<account-uuid>/
└── state.sqlite (+ -wal / -shm)      # SQLite WAL, foreign_keys=ON, busy_timeout=5000

~/.cache/clonedrive/accounts/<account-uuid>/
├── blobs/                            # Hydrated/dirty content blobs (<safe_file_id>.blob)
├── staging/                          # Same-filesystem atomic `.part` staging (0600)
├── thumbnails/                       # Bounded thumbnail LRU cache (64 MiB / 500 entries)
└── quarantine/                       # Preserved corrupt dirty blobs & unknown orphan blobs
```

Como `staging/` e `blobs/` residem no mesmo sistema de arquivos montado, POSIX `rename(2)` é estritamente atômico (`EXDEV` não pode ocorrer).

---

## 2. Protocolo de consistência `storage_journal` de quatro fases (`T6.1`)

Todos os registros de cache (`write_cache_blob_atomic`) seguem quatro fases duráveis, com cada commit `storage_journal` e `cache_entries` executado sob o `PRAGMA synchronous = FULL`:

1. **Fase 1 — `PREPARING`:** Inserir a linha `(op_id, op_type, file_id, staging_path, target_path, expected_sha256, state='preparing')` no `storage_journal` antes de criar qualquer arquivo `.part`.
2. **Fase 2 — `STAGED`:** Transmita bytes para `staging/<op_id>.part` (modo `0600`) computando incremental SHA-256, verifique contra `expected_sha256` (se fornecido), invoque `file.sync_all()` (`fsync`), e atualize duravelmente `storage_journal(state='staged', expected_sha256=<actual>)`.
3. **Fase 3 — `COMMITTED`:** Execute `rename(staging_path, target_path)`, invoque `fsync(blobs_dir)`, e em uma única transação `synchronous = FULL` SQLite WAL upsert `cache_entries` e configure `storage_journal.state = 'committed'`.
4. **Fase 4 — `CLEANING`:** Apagar a linha `storage_journal`.

### Garantias de crash em todas as fronteiras do Syscall (`TS-07`)

| Ponto de paragem (`SIGKILL`) | Estado do disco e SQLite ao iniciar | Ação determinística no `recover_storage_state_full()` |
|---|---|---|
| Após a Fase 1 (`preparing`), antes da gravação do `.part` | `storage_journal='preparing'`, no `.part` | Apagar a linha do diário; alvo intocado |
| Gravação do `.part`, antes da persistência do `staged` | `storage_journal='preparing'`, parcial `.part` | Excluir `.part` sem referências + linha de diário; alvo intocado |
| Após a Fase 2 (`staged`), antes do `rename` | `storage_journal='staged'`, verificado `.part` | Verificar `.part` SHA-256 -> replay `rename` + `fsync(dir)` + commit `cache_entries` + excluir linha de diário |
| Após `rename` + `fsync(dir)`, antes de fase 3 WAL commit | `storage_journal='staged'`, `.part` desaparecido, alvo presente | Verificar o alvo SHA-256 -> commit `cache_entries` + excluir a linha do diário |
| Após a Fase 3 (`committed`), antes da Fase 4 | `storage_journal='committed'`, `cache_entries` atualizado | Apagar a linha do diário |
| `cache_evict` bifásico médio (`evicting=1`) | `storage_journal='cache_evict'` e/ou `evicting=1` | `unlink(target)` idempotente (`ENOENT` ignorado) + `fsync(dir)` + excluir linhas de `cache_entries` e diário |

---

## 3. Reconciliação obrigatória na inicialização (`recover_storage_state_full`)

O `AccountRuntime::open` executa o `recover_storage_state_full()` em **cada inicialização do servidor** estritamente antes de iniciar a sincronização de trabalhadores, filas de transferência ou montagens do FUSE:

1. Reproduz ou devolve todas as linhas do `storage_journal` inacabadas (incluindo o `cache_evict`) interrompidas.
2. Termina qualquer linha `cache_entries` ainda marcada com `evicting = 1`.
3. Limpa arquivos `.part` não referenciados dentro do `staging/` enquanto preserva arquivos `.part` de propriedade do aberto (`queued`/`active`/`paused`) resumido `transfer_jobs`.
4. Audiciona todo o `cache_entries` contra `blobs/`:
   - **Falta uma bolha limpa (`dirty = 0`):** apaga a linha `cache_entries` para uma re-hidratação transparente sob demanda.
   - **Blob limpo corrompido (`dirty = 0`, SHA-256 descompasso):** **curas automáticas** removendo o blob corrupto (`unlink` + `fsync(dir)`), excluindo a linha DB, e registrando `clean_blob_auto_healed` para que a próxima leitura se re-hidrata do Google Drive.
   - **Falta a mancha suja (`dirty = 1`):** **CRITICAL INCIDENT (`T-T05`, `TS-13`)** — NUNCA fabrica um upload vazio! Registra um incidente `missing_dirty_cache_blob` não resolvido no `conflicts` + `sync_audit_log` e remove a elegibilidade para upload sujo quebrado.
   - **Blob sujo corrompido (`dirty = 1`, SHA-256 descompasso):** move bytes brutos para o `quarantine/`, registra um incidente não resolvido do `corrupt_dirty_cache_blob` no `conflicts` + `sync_audit_log`, e para o upload silencioso.
5. Auditorias de bolhas órfãs físicas no `blobs/` ausentes do `cache_entries`:
   - Correspondente a um SHA-256 limpo conhecido no `remote_nodes` ou `sync_state` -> removido com segurança.
   - bytes desconhecidos/potencialmente sujos não comprometidos -> movidos para `quarantine/` com um incidente `orphan_dirty_cache_blob`.
6. **Idempotência Estrita:** A repetição do `recover_storage_state_full()` após a conclusão (ou após quebras durante a recuperação) converge de forma limpa para o `RecoveryReport::default()`.

---

## 4. Descarte LRU de duas fases, guarda espacial livre e estudo empirical Sparse (`T6.2`)

### 4.1. Despejo LRU seguro de duas fases (`eviction.rs`)
O `enforce_cache_bounds()` impõe tanto o teto de cache configurável sem fixação (`max_cache_bytes`, padrão 5 GiB) quanto a reserva mínima de espaço livre em disco (`min_free_space_bytes`, padrão 1 GiB, pesquisada com segurança via Linux `rustix::fs::statvfs`):

1. **Pré-condições (invariantes difíceis):** Os candidatos são estritamente restritos ao `pinned = 0 AND dirty = 0` encomendado pelo `last_accessed_at ASC, file_id ASC`. Antes de despejar qualquer candidato, o `ActiveHandleRegistry::is_open(file_id)` é verificado — blobs com identificadores FUSE/ abertos (`refcount > 0`) são **nunca** despejado.
2. **Fase 1 (intenção durável):** Em uma única transação `synchronous = FULL`, insira `storage_journal(op_type='cache_evict', state='preparing')` e defina `cache_entries.evicting = 1`.
3. **Fase 2 (Desligamento Físico):** Chamar `fs::remove_file(blob_path)` (ignorando `ENOENT` para indemnidade) seguido por `fsync(blobs_dir)`.
4. **Fase 3 (Persistir Durável):** Em uma única transação `synchronous = FULL`, exclua a linha `cache_entries` e a linha `storage_journal`.
5. **Histerese de água baixa e `PERF-09`:** O despejo recupera até `85%` do `max_cache_bytes` (padrão `low_water_percent = 85`), mantendo o crescimento de cache sem fixação estritamente dentro do `<= 105%` sob carga de leitura contínua (`perf09_continuous_read_load_keeps_cache_within_105_percent_and_protects_pinned_dirty_open`).
6. **Guarda de Segurança pré-`ENOSPC` (`TS-09`, `T-D04`):** Se o espaço disponível em disco ficar abaixo do `min_free_space_bytes` mesmo depois de despejar cada bolha limpa elegível, o `enforce_cache_bounds()` retorna `StorageError::InsufficientDiskSpace` para escrever/hidratações pausar de forma limpa antes de bater no OS `ENOSPC`, sem nunca tocar em bolhas fixas ou sujas.

### 4.2. Rastreamento de alcance esparso (`sparse.rs`)
`SparseHydrationMap` armazena um bitset compacto auto-descritivo (`GDH1` mágica + LE `block_size` + LE `total_size` + 1 bit por bloco, padrão 256 KiB granularidade) no `cache_entries.hydrated_bitmap`. Suporta:
- `missing_ranges(offset, len)` retornando faixas de bytes alinhados por blocos para streaming FUSE HTTP `Range` sob demanda (`Stage 07a`).
- `mark_range_hydrated` / `clear_range_hydrated` sincronizado com escrita posicional esparsa (`pwrite` / `FileExt::write_all_at`) e `fallocate(FALLOC_FL_ PUNCH_ HOLE | FALLOC_FL_KEEP_SIZE)`.
- Recuar transparente (`PunchHoleOutcome::UnsupportedFallback`) quando um sistema de arquivos devolve o `EOPNOTSUPP` / `ENOSYS`, recuando para o despejo LRU completo.

### 4.3. Investigação Empírica `H-04` / `VFS-03`: Arquivos esparsos e `FALLOC_FL_PUNCH_HOLE` (Btrfs vs ext4 vs tmpfs)
Executado em **Fedora 45** (`2026-12-10`) usando uma blob esparsa lógica 16 MiB, duas não contíguas 2 MiB incompressíveis (em deslocamentos `0` e `8 MiB`, prevenção de distorção de compressão zstd transparente), `fsync`, e `FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE` on `[0, 2 MiB)`:

| Sistema de arquivos (Fedora 45) | Tamanho Lógico | Alocado após o `truncate` | Alocado após 2×2 MiB Write | Resultado do `PUNCH_HOLE` | Alocado após o soco | Reclamado | Socado lê Zeros / Outro Intacto de Extensão |
|---|---:|---:|---:|---|---:|---:|---|
| **Btrfs** (`/tmp` on `/dev/dm-0` LUKS) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK, 1 extensão via `filefrag`) | **2,097,152 B** | **2,097,152 B (100%)** | Sim / Sim |
| **ext4** (64 MiB loopback via `mkfs.ext4` + `fuse2fs`) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK) | **2,097,152 B** | **2,097,152 B (100%)** | Sim / Sim |
| **tmpfs** (`/dev/shm`) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK) | **2,097,152 B** | **2,097,152 B (100%)** | Sim / Sim |

**Decisão (`VFS-03` resolvida -> `Viable via Local Implementation`):**
- O padrão de ambos do Fedora **Btrfs** e **ext4** alocar 0 blocos físicos em esparso `set_len`, alocar extensões exatas em escrita posicional de acesso aleatório, e recuperar 100% dos blocos perfurados 2 MiB imediatamente via `FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_ SIZE` preservando o comprimento lógico do arquivo e as extensões adjacentes.
- `SparseHydrationMap` + `allocate_sparse_blob` + `punch_hole_range` (com retorno automático do `EOPNOTSUPP` para o LRU de bloco inteiro) é validado e pronto para a produção para streaming Stage 07a FUSE3.

---

## 5. Seletivo Pinning Offline (`T6.3`, `VFS-05`)

Selective offline availability is exposed over session D-Bus (`org.clonedrive.Offline1` em `/org/clonedrive/Offline`, `IPC_SCHEMA_VERSION = 6`), GUI nativa (inspetor de arquivo "Disponível offline" emblema + alterne e Configurações Cache e Offline card), e CLI (`clonedrive-cli pin offline|unpin|lista|'cache-stats'|atualizar|- Sim, senhor.

1. **Pinning Recursivo- Seguro do Ciclo:** Pinting uma pasta caminha descendentes iterativamente com um conjunto de pastas visitadas (`T-D02`), somas bytes uncached, e faz força `check_disk_headroom_for_pin()` contra `min_free_space_bytes` (`statvfs`) ANTES de marcar entradas fixadas ou pedindo trabalhos de hidratação.
2. **Prioridade de hidratação de fundo:** Os arquivos fixos sem travamento ou estagnados enfileiram `transfer_jobs` durável no `TransferPriority::OfflinePin (10)` (abaixo do FUSE sob demanda, interativo e sincronização de espelho). Após a conclusão, `TransfersService` commits o SHA-256 verificado e `SparseHydrationMap` completo em `cache_entries`.
3. **Atualização de Leitura e Reconexão Off-line Estrita:** O `read_offline_verified_path()` realiza zero I/O de rede e valida o SHA-256 localmente via `verify_clean_blob_or_auto_heal()`. Quando a conectividade retorna, o `refresh_pinned_items()` detecta checksums/revisions remotos alterados e retorna automaticamente as atualizações do `OfflinePin`.
4. **Não- Desprezível:** Unpinning (`pinned = false`) marca estritamente `cache_entries.pinned = 0` para que as bolhas locais se tornem elegíveis para o futuro despejo de LRU bifásico — it **nunca** destrói ou apaga arquivos no Google Drive.
