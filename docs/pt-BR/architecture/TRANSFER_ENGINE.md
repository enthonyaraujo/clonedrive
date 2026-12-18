# Arquitetura do motor de transferência (`clonedrive-transfer-engine`)

[Original em inglês](../../architecture/TRANSFER_ENGINE.md) · [Documentação em português](../README.md)

**Etapa:** 04 — Motor de Transferência Persistente (`T4.1`–`T4.3`)
**Data:** 2026-12-10
**Crates:** `clonedrive-transfer-engine`, `clonedrive-drive-api`, `clonedrive-storage`
**Invariante de Segurança:** `#![forbid(unsafe_code)]`, buffer de RAM de arquivo inteiro zero, zero segredos registrados ou expostos sobre IPC.

---

## 1. Visão geral e objetivos de projeto

As garantias persistentes do motor de transferência **integridade sobre a velocidade bruta** para todos os uploads, downloads e exportações binários do Google Drive no Linux:

1. **Fila durável segura para quebras (`XFER-04`, `TS-07`, `PERF-10`):** Cada tarefa em fila, ativa, pausada ou falhada é persistida no SQLite WAL por conta (`transfer_jobs`, migração de esquema v3) sob `PRAGMA synchronous = FULL` em transições de estado.
2. **Etapa do disco atômico de 4 fases (`T-T04`, `T-D04`, `TS-07`, `TS-09`):** Os downloads nunca sobrescrever arquivos de destino diretamente. Os fluxos de dados em um mesmo arquivo `.part` do sistema de arquivos (`0600`), calculam a transmissão de duplas Digestões SHA-256 + MD5, verifica as somas de verificação, `fsync`s o arquivo, atomicamente `rename`s no lugar, `fsync`s o diretório pai, e commits a linha de diário SQLite.
3. **Transmissão multi- GiB de memória constante (`TS-01`):** Ambos os uploads e downloads operam estritamente em blocos de tamanho fixo (padrão 8 MiB upload blocos alinhados com o limite de 256 KiB do Google Drive; streaming de blocos de corpos HTTP para downloads). Crescimento da RSS medido em um **2 GiB** enviar + **2 GiB** O download é `<= 36 MiB` / `0 MiB`.
4. **Recuperação resumível através de gotas de rede (`XFER-02`, `XFER-03`, `XFER-09`, `TS-06`):**
   - Os envios persistem `resumable_session_uri` + bytes offset após cada bloco, sonda `Content-Range: bytes */<total>` (`308 Resume Incomplete`) após que TCP cai, e reiniciar de forma limpa em `404`/`410 Gone` sessões expiradas.
   - As transferências são retomadas a partir do offset de byte `.part` existente via HTTP `Range: bytes=<offset>-` (`206 Partial Content`).
   - O monitoramento do Linux Reactive `org.freedesktop.NetworkManager` D-Bus pausa tarefas abertas quando off-line e retorna de forma limpa quando a conectividade retorna.
5. **Adaptive API pacing e quota de defesa (`XFER-07`, `T-D03`, `TS-11`):** Por conta `AdaptivePacer` combina o espaçamento de requisição inicial, retrocesso exponencial truncado com jitter completo, `Retry-After` honoring, account-wide back-pressure windows, and immediate queue pause (without retry storms) on Google Drive's `~750 GB/day` limite de quota de envio.

---

## 2. Persistência durável e recuperação de crash (`T4.1`)

### 2.1. Quadro `transfer_jobs` por Conta (Migração v3)

Armazenado dentro do banco de dados isolado do SQLite WAL de cada conta (`$XDG_STATE_HOME/clonedrive/accounts/<account_id>/state.sqlite3`, modo de diretório `0700`):

- & Conteúdo de identidade: `job_id`, `direction` (`upload` | `download` | `export`), `file_id`, `local_path`, `remote_parent_id`, `remote_name`, `mime_type`, `is_workspace_doc`, `acknowledge_abuse`.
- Progresso e recuperação: `total_bytes`, `transferred_bytes`, `chunk_size`, `resumable_session_uri`.
- Verificação: `expected_sha256`, `expected_md5`.
- & Repetição do calendário: `priority` (`FuseOnDemand=40 > Interactive=30 > MirrorSync=20 > OfflinePin=10`), `state` (`queued` | `active` | `paused` | `failed` | `completed` | `cancelled`), `attempt_count`, `next_retry_at`, `last_error`, `created_at`, `updated_at`.

### 2.2. Recuperação de inicialização (`recover_transfer_queue_on_boot`)

Na inicialização do servidor (`AccountRuntime::open`):
1. `recover_storage_state()` repete/rola para trás incompletas 4 fases `storage_journal` linhas idempotently:
   - `Preparing` -> remover o `.part` incompleto e excluir a linha do diário.
   - `Staged` -> se o `.part` existir e corresponder ao `expected_sha256` (quando presente), repetir o `rename` + `fsync(parent_dir)` atômico e marcar compromissado; Caso contrário, descarte o `.part` corrupto.
   - `Committed` -> limpar o `.part` velho se estiver presente e remover a linha do diário.
2. `recover_interrupted_transfer_jobs()` reinicia quaisquer linhas `active` deixadas para trás por `SIGKILL` / perda de energia de volta para `queued` enquanto preserva `resumable_session_uri` e `transferred_bytes`.
3. Referência verificada (`PERF-10`): recuperar 100 trabalhos ativos interrompidos + diário de armazenamento é executado em bem sob `<= 3.0 s`.

### 2.3. Verificação de somas e quarentena (`XFER-08`)

- `StreamingDualHasher` calcula `SHA-256` e `MD5` em um único passe de streaming (memória `O(1)`).
- Arquivos binários usam `ChecksumExpectation::Binary { expected_sha256, expected_md5 }`. Qualquer incompatibilidade move o arquivo `.part` para o diretório de quarentena `0700` isolado da conta, mantém o arquivo alvo original intocado, apaga a linha do diário, e marca a transferência `failed` com `TransferError::ChecksumMismatch`.
- Documentos nativos do Google Workspace não têm um checksum binário do lado do servidor; Os chamadores devem optar por `ChecksumExpectation::WorkspaceNoServerChecksum` explicitamente (nunca silenciosamente ignorados para blobs binários).

### 2.4. Segurança completa do disco (`ENOSPC`) (`TS-09`, `T-D04`)

Qualquer erro de escrita `ENOSPC` / `StorageFull` ou `fsync` aborta imediatamente o arquivo `.part` parcial, invoca `pause_all_open_transfers("ENOSPC: local disk full")` sob uma transação durável, preserva arquivos de destino existentes e deixa SQLite `PRAGMA integrity_check = ok`.

---

## 3. Transporte, Concurrência e Largura de Banda Resumíveis (`T4.2`)

### 3.1. Caminhos de Concorrencia e Prioridade (`XFER-01`)

O motor mede os bytes entregues por conta em janelas de três segundos. Sob carga sustentada sonda um nível de concorrência vizinho, restaura o orçamento anterior quando a produção sofre, e expira a estimativa após 15 segundos sem amostras. Os limites de largura de banda existentes, os semáforos globais e de conta, os sinais de pressão Linux e o retrocesso do Drive têm precedência. Nenhum amostrador de fundo é executado em estado inactivo.

A fila e os downloads diretos verificam a propriedade sob o mesmo bloqueio de banco de dados da conta. Um download em fila, ativo ou pausado reserva seu destino. O espelho salta um download reservado e reconcilia-se novamente mais tarde. O bloqueio do arquivo de encenação continua a ser a proteção final contra escrita simultânea.

Para os binários Drive sem SHA-256, o espelho liga um MD5 verificado à revisão e tamanho remotos e mantém o SHA-256 local independentemente calculado. Os registros mais antigos podem ser actualizados com o descritor local guardado uma vez. Uma incompatibilidade ou revisão desconhecida impede a reutilização. Os arquivos com SHA-256 disponíveis continuam através da comparação normal.

As taxas de transferência usam uma janela de dois segundos. Durante o progresso constante, o daemon envia apenas as linhas ativas com contagem de filas indexadas. As transições de estado atualizam a lista completa. A GUI preserva o histórico através de sinais parciais e solicita um novo instantâneo se as identidades ativas ou filas discordarem.

- **Limite global de congruência:** `TransferEngine::global_semaphore` (padrão `8`, configurável via `TransferConfig::global_concurrency`).
- **Título por conta:** `AccountTransferContext::account_semaphore` (padrão `8`, configurável via `TransferConfig::per_account_concurrency`).
- **Dreno de prioridade estrita:** O `claim_next_queued_job` mantém as seguintes faixas de prioridade em ordem decrescente. Dentro de uma faixa, trabalhos com 30 segundos têm precedência, e depois baixam até 1 MiB, com a ordem FIFO dentro de cada grupo.
  `FuseOnDemand (40) > Interactive (30) > MirrorSync (20) > OfflinePin (10)`.

### 3.2. Transmissão de Envio Resumível (`XFER-02`)

1. `POST /upload/drive/v3/files?uploadType=resumable` (ou `PATCH /upload/drive/v3/files/{id}?uploadType=resumable` para atualizações) com `X-Upload-Content-Type` e `X-Upload-Content-Length`.
2. O tamanho do chunk está alinhado com múltiplos bytes `262,144` (`256 KiB`; padrão `8 MiB`). Apenas o pedaço final pode ser menor.
3. Cada bloco é lido diretamente do disco no `offset` (`read_file_slice`), estrangulado através do `BandwidthLimiter`, ritmou através do `AdaptivePacer`, e enviado com `Content-Range: bytes <start>-<end>/<total>`.
4. No `308 Resume Incomplete`, o `Range: bytes=0-<last>` avança o `offset` e persiste o progresso para o SQLite.
5. Em TCP drop / erro de transporte (`TS-06`), o motor recua via `AdaptivePacer` e sonda `PUT <session_uri>` com `Content-Range: bytes */<total>` e corpo vazio para retomar a partir do deslocamento exato do servidor comprometido.
6. No `404 Not Found` ou `410 Gone`, a sessão expirada URI é limpa e uma nova sessão de upload resumível começa de forma limpa a partir do bytes `0`.

### 3.3. Transmitindo o Download do HTTP `Range` (`XFER-03`)

1. Abre ou retoma o `AtomicStagingWriter::open_or_resume`, re-hashing qualquer prefixo `.part` retido para que o `offset` e hashers duplos permaneçam exatos.
2. Emissões `GET /drive/v3/files/{id}?alt=media&supportsAllDrives=true` com `Range: bytes=<offset>-` quando `offset > 0` (`206 Partial Content`).
3. Transmite blocos de resposta através do `BandwidthLimiter` para o `.part`. Na queda TCP (`TS-06`) de corrente média, o `.part` descarta o progresso do SQLite, recua através do `AdaptivePacer` e retoma do novo `offset`.
4. Finaliza através de commit atômico de 4 fases (`fsync` -> checksum -> `staged` -> `rename` -> `fsync(dir)` -> SQLite commit).

Para arquivos binários com um SHA-256 e pelo menos 16 MiB, uma fila ordenada começa com até três intervalos HTTP e pode expandir para oito dentro das licenças disponíveis. Cada requisição usa o pacer da conta e o cliente HTTP compartilhado. O tamanho da faixa é 8 MiB até 24 MiB e 4 MiB acima disso. Os blocos seguintes podem chegar enquanto o bloco atual é escrito e hashed em um trabalhador de bloqueio. Apenas um prefixo contíguo atinge o arquivo de encenação. O cancelamento interrompe leituras especulativas. Intervalos inválidos ou mal formados não podem avançar o prefixo.

O controlador amostra CPU Linux, E/S e pressão de memória sob demanda no máximo uma vez por segundo. Ele recua quando o escritor fica para trás, a taxa de servidor limita pedidos ou a conexão é melhor servida por um fluxo. O cliente HTTP negocia HTTP/2 onde é suportado, com controle de fluxo adaptativo e uma piscina ociosa delimitada. Explicit HTTP/1 fallback permanece disponível.

O agendamento do espelho observa as barreiras de ação. O cache de mudanças incrementais é lido com uma consulta ordenada por instantâneo de unidade. Uma falha de cache no lado local hashes o descritor de arquivo guardado usando até dois trabalhadores simultâneos por digitalização. Um inode, dispositivo, tamanho ou timestamp incompatibilidade invalida a varredura antes de planejar.

### 3.4. Limitador de Largura de Banda (`XFER-06`) de Token-Bucket ao Vivo

`BandwidthLimiter` armazena tetos de upload e download ao vivo (`AtomicU64` KiB/s; `0` = ilimitado) e ritmos block escreve / lê cooperativamente usando `tokio::time::sleep` embrulhado em `tokio::select!` com `CancellationToken` do trabalho para que os limites têm efeito imediatamente e cancelamentos acordar sem esperar por recarga token.

### 3.5. Disjuntor de envio adaptador e 750 GB/dia (`XFER-07`, `T-D03`, `TS-11`)

O `AdaptivePacer` (por conta isolada) obriga:
- Espaçamento mínimo de linha de base entre as chamadas API (`min_spacing`).
- Retrocesso exponencial truncado (`base * 2^attempt` cappado no `max_backoff`) com jitter aleatório completo para `429`, `403` (`rateLimitExceeded` / `userRateLimitExceeded`), `500`/`502`/`503`/`504`, e erros de transporte transitórios.
- Explicito `Retry-After` header honoring quando fornecido pelo Google Drive.
- Prazo de contrapressão (`backpressure_until`) compartilhado em todas as transferências simultâneas na conta afetada.
- **~750 GB/dia de detecção de quotas de envio:** Razões `403` `userRateLimitExceeded` / `dailyLimitExceeded` / `storageQuotaExceeded` carregando marcadores de limite de upload diário do Google imediatamente retornar `RetryDecision::DailyUploadLimitReached`, pausando toda a fila de upload de conta de forma limpa (`pause_all_open_transfers`) com tempestades de repetição zero.

### 3.6. Integração com o `NetworkManager` Reativo (`XFER-09`)

`NetworkMonitor::spawn_system()` assina o sistema D-Bus `org.freedesktop.NetworkManager` (propriedade `State` e sinal `StateChanged`, mapeando `NM_STATE_CONNECTED_SITE (60)` / `NM_STATE_CONNECTED_GLOBAL (70)` para `Online` e estados inferiores para `Offline` (gracely defaulting to `Online` se `NetworkManager` estiver ausente). Quando off-line, as transferências ativa/queued pausam de forma limpa com a razão `"Network offline (NetworkManager)"` e retomam sem duplicar os dados uma vez que a conectividade retorna.

---

## 4. Experiência Controlada do `H-02`: HTTP/2 vs HTTP/1.1 (`T4.2`)

Por hipótese **`H-02`** (`docs/architecture/TECH_STACK.md`), HTTP/2 fluxo fluxo-controle janelas em algumas pilhas TLS / HTTP pode ocasionalmente cap de rendimento em grandes uploads resumidos em comparação com HTTP / 1.1. Para garantir que podemos diagnosticar e sintonizar isso empiricamente, `DriveClient::with_http1_option(endpoints, token_provider, force_http1)` expõe uma alternância de transporte explícita apoiada pelo `TransferConfig::force_http1_uploads` (padrão `false` — Auto ALPN HTTP/2 com recurso HTTP/1.1).

### Benchmark de segurança gravado (`t42_resumable_pacer::h02_http2_vs_http1_controlled_experiment`)

- **Máquina:** Fedora Linux 45 (x86_64), Rust 1.95+, `reqwest 0.13` (`rustls`, `http2`), `opt-level = 3` no `sha2`/`md-5`
- **Carga de trabalho:** 32 MiB upload resumido em 4 × 8 MiB blocos alinhados contra `fake_drive` sobre loopback TCP

| Modo de transporte (`force_http1`) | Tempo total (32 MiB) | Produção Mensurada | Observações |
|---|---:|---:|---|
| `http2_auto` (`false`, padrão) | `170.53 ms` | `187.6 MiB/s` | Negociação por omissão do ALPN; compartilha conexões de forma limpa para metadados multiplexados + transferências |
| `http1_only` (`true`, opt-in) | `131.03 ms` | `244.2 MiB/s` | `+30.2%` maior rendimento em massa loopback em 8 pedaços MiB de fluxo único; zero HTTP/2 sobrecarga de enquadramento |

### Decisão (`H-02`)
1. Manter **ALPN automático (`force_http1_uploads = false`)** como padrão para metadados gerais + tráfego misto, combinando o comportamento padrão de endpoint multiplexado do Google Drive.
2. Manter **`TransferConfig::force_http1_uploads = true`** como um botão de configuração suportado para os benchmarks do estágio 09 real-WAN (`PERF-07` vs Rclone em endpoints vivos do Google Drive), onde os efeitos reais de controle de fluxo RTT × BDP podem ser medidos diretamente contra o `www.googleapis.com`.

---

## 5. Matriz de verificação (fase 04)

| Cenário/Requisito | Módulo de ensaio | Resultado Verificado |
|---|---|---|
| `TS-01` (0 B, 1 B, 4 KiB, 256 KiB-1, 5 MiB, **2 GiB** ESR plana) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — SHA-256 e MD5; exato 2 GiB upload RSS delta `22–36 MiB`, 2 GiB download RSS delta `0 MiB` |
| `TS-06` (queda de TCP no meio do chunk `308`, reiniciar o `410 Gone`, soltar o intervalo `206`, gerenciar a rede offline) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — recuperação exata do byte e checksum em todos os 4 modos de falha |
| `TS-07` (pré- renomear e pós- renomear a repetição de falhas, tarefas `PERF-10` 100) | `crates/transfer-engine/tests/t41_persistence_integrity.rs` | PASS — Recuperação idempotente em `<= 3s` |
| `TS-09` (pausa na fila de `ENOSPC` e integridade do SQLite) | `crates/transfer-engine/tests/t41_persistence_integrity.rs` | PASS — fila pausada, alvo intocado, `PRAGMA integrity_check = ok` |
| `TS-11` (`429` + `403` + tempestade `503` + pausa de envio `750 GB/day`) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — tempestade completa com perda de 0; limite diário pausa fila em pedidos `<= 2` (sem tempestade) |
| `XFER-01/05/06/08` (vias prioritárias, estrangulamento de largura de banda, cancelamento, quarentena) | `t41_persistence_integrity.rs` & `t42_resumable_pacer.rs` | PASS |
