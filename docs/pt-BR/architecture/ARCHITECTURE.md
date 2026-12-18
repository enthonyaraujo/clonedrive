# Arquitetura de Software — Cliente Google Drive nativo do Linux

[Original em inglês](../../architecture/ARCHITECTURE.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Plataforma:** Apenas Linux (alvo primário de validação Fedora; Wayland e X11)
**Situação:** Projeto para aprovação da fase 00

---

## 1. Princípios arquitetônicos

1. **Serviço independente da interface:** Todas as lógicas de sincronização, transferência, API, cache e FUSE vivem em um serviço em segundo plano da sessão (`clonedrived`). Fechar a GUI nunca interrompe as montagens de sincronização, transferências ou FUSE.
2. **Servidores Intermediários Zero:** Comunicação HTTPS/TLS direta exclusivamente com os terminais oficiais do Google OAuth 2.0 e Google Drive API v3.
3. **Integridade Sobre Velocidade:** Rastreamento de estado ancorado por ID, escrita local atômica (`tmp -> fsync -> rename`), transações WAL SQLite, validação de checksum e preservação de conflitos não destrutivos.
4. **Isolação de conta múltipla rigorosa:** Cada conta opera com credenciais isoladas, banco de dados SQLite, diretório de cache, atores de transferência/sincronização, pacer API e ponto de montagem.
5. **Eficiência nativa:** Rust puro (`egui`/`eframe`, Tokio, `fuser`, `zbus`, `rusqlite`) — zero Electron, zero Chromium, zero WebView e sem redesenhos contínuos quando a interface está ociosa.

---

## 2. Arquitetura de Sistema de Alto Nível

```mermaid
flowchart TB
    subgraph UserSpace["Linux User Session (Unprivileged, No Root)"]
        GUI["clonedrive-gui (egui / eframe)\nWayland & X11 | Reactive UI"]
        CLI["clonedrive-cli (clap)\nAutomation & Diagnostics"]
        FM["Linux File Managers\n(Nautilus, Dolphin, Thunar) & POSIX Apps"]

        subgraph Daemon["clonedrived (systemd --user)"]
            IPC["D-Bus Server (zbus)\norg.clonedrive.Daemon1"]
            TRAY["Optional SNI Tray (ksni)\n& Desktop Notifications"]
            ORCH["Multi-Account Orchestrator"]

            subgraph AccountRuntime["Isolated Per-Account Runtime (× N Accounts)"]
                AUTH["auth\nOAuth 2.0 + PKCE + oo7"]
                API["drive-api\nDrive v3 Client + Adaptive Pacer"]
                SYNC["sync-engine\n3-Way Reconciler + inotify + Changes"]
                XFER["transfer-engine\nPersistent Queue + Resumable Chunks"]
                FS["filesystem\nFUSE3 (fuser) Virtual Drive"]
                STOR["storage\nSQLite WAL + Bounded Content Cache"]
            end
        end

        SECRET["Secret Service (D-Bus)\nGNOME Keyring / KWallet / KeePassXC"]
        LOCALFS["Local Mirror Folders\n(XDG / User Directories)"]
        FUSEDEV["Kernel /dev/fuse\nvia fusermount3"]
    end

    GOOGLE["Google OAuth 2.0 & Drive API v3\n(HTTPS / TLS 1.3)"]

    GUI <-->|"Session D-Bus"| IPC
    CLI <-->|"Session D-Bus"| IPC
    IPC --> ORCH
    ORCH --> AccountRuntime
    AUTH <-->|"D-Bus"| SECRET
    SYNC <-->|"inotify & Atomic I/O"| LOCALFS
    FM <-->|"POSIX Syscalls"| FUSEDEV
    FUSEDEV <--> FS
    FS <--> STOR
    SYNC <--> STOR
    XFER <--> STOR
    SYNC --> XFER
    FS --> XFER
    API <-->|"HTTPS Direct"| GOOGLE
    AUTH <-->|"HTTPS Direct"| GOOGLE
    XFER --> API
    SYNC --> API
```

---

## 3. Revisão e Refinamento da Estrutura do Espaço de Trabalho Cargo

### 3.1. Avaliação da proposta inicial de 12 grades
O resumo inicial propôs 12 engradados: `core`, `auth`, `drive-api`, `sync-engine`, `transfer-engine`, `filesystem`, `cache`, `database`, `daemon`, `ipc`, `desktop`, `cli`.

**Decisão de revisão arquitectónica (AD-ARCH-01: Mesclar `database` + `cache` em `storage` -> 11 Crates):**
- Manter o `database` e o `cache` como duas caixas separadas cria um acoplamento invariante apertado: despejar uma bolha em cache no disco DEVE verificar atomicamente os estados SQLite `pinned` e `dirty`, e salvar uma bolha descarregada/estágio deve atualizar os metadados SQLite em lockstep. Separando-os forças características cruzadas estranhas ou dependências circulares sem reutilização significativa armazenamento externo.
- Unindo-os a um único coeso **`storage`** caixa (com módulos internos limpos `db/`, `cache/`, `staging/`, `migrations/`) reduz a fragmentação do espaço de trabalho para **11 caixas focadas** com um rigor **Gráfico Acíclico Dirigido (DAG)** de dependências.

### 3.2. Disposição do Espaço de Trabalho Refinado

```text
google-drive-linux/
├── Cargo.toml                  # Workspace manifest & shared dependency versions
├── Cargo.lock
├── deny.toml                   # cargo-deny license/security/ban policy
├── crates/
│   ├── core/                   # Domain types, AccountId, FileId, config, XDG paths, errors, i18n
│   ├── ipc/                    # zbus D-Bus interfaces, DTOs, signals (shared daemon/gui/cli)
│   ├── storage/                # SQLite WAL repositories, schema migrations, content cache, atomic staging
│   ├── auth/                   # OAuth 2.0 + PKCE loopback server, token refresh, oo7 Secret Service
│   ├── drive-api/              # Drive API v3 REST client, adaptive pacer, resumable HTTP transport
│   ├── transfer-engine/        # Persistent transfer queue, concurrency caps, bandwidth limiter, checksums
│   ├── sync-engine/            # 3-way reconciler, inotify watcher, Changes API cursor, conflict policy
│   ├── filesystem/             # FUSE3 (fuser) mount manager, inode table, sparse range reader, write staging
│   ├── daemon/                 # Bin: clonedrived (headless service, D-Bus server, systemd, notifications/tray)
│   ├── desktop/                # Bin: clonedrive-gui (egui/eframe native GUI, pure D-Bus client)
│   └── cli/                    # Bin: clonedrive-cli (clap CLI, D-Bus client + offline diagnostics)
├── assets/                     # Original SVG icons, .desktop files, MIME definitions, translations (en, pt-BR)
├── packaging/                  # systemd --user units, Fedora RPM .spec, DEB, AUR PKGBUILD
├── tests/                      # Cross-crate integration, fault-injection & contract test suites
├── benchmarks/                 # Criterion & system benchmark harnesses
├── docs/
│   ├── architecture/
│   ├── research/
│   ├── audits/
│   └── security/
├── scripts/                    # Dev/CI/packaging helper scripts
├── .github/workflows/          # CI pipelines (fmt, clippy, test, audit, deny, Fedora container build)
├── AGENTS.md
├── README.md
├── CHANGELOG.md
└── LICENSE
```

### 3.3. DAG de Dependência de Caixas (Regras Fronteiriças Aplicadas)

```mermaid
graph TD
    core["core"]
    ipc["ipc"] --> core
    storage["storage"] --> core
    auth["auth"] --> core
    driveapi["drive-api"] --> core
    driveapi --> auth
    transfer["transfer-engine"] --> core
    transfer --> driveapi
    transfer --> storage
    sync["sync-engine"] --> core
    sync --> driveapi
    sync --> storage
    sync --> transfer
    fs["filesystem"] --> core
    fs --> storage
    fs --> transfer
    fs --> driveapi
    daemon["daemon (bin)"] --> ipc
    daemon --> auth
    daemon --> driveapi
    daemon --> storage
    daemon --> transfer
    daemon --> sync
    daemon --> fs
    desktop["desktop (bin)"] --> core
    desktop --> ipc
    cli["cli (bin)"] --> core
    cli --> ipc
    cli --> storage
```

**Invariante da Chave:** O `desktop` depende **ONLY** em `core` e `ipc`. Ele tem zero dependência tempo-compilação em `drive-api`, `sync-engine`, `transfer-engine`, `filesystem` ou `rusqlite`. Isso garante uma separação limpa das preocupações e mantém o binário GUI magro e rápido para compilar e lançar.

---

## 4. Desenho detalhado do subsistema

### 4.1. Isolamento Multi- Conta e Disposição de Pastas XDG

Cada conta é identificada por um UUID interno estável (`AccountId`) mapeado para o Google `sub` / `permissionId` (nunca chaveado pelo endereço de e-mail mutável sozinho).

```text
~/.config/clonedrive/
└── config.toml                          # Global preferences, theme, language, concurrency, mount defaults

~/.local/state/clonedrive/             # Mode 0700 (user-only)
├── accounts.sqlite                      # Account registry & sync-root bindings (no secrets!)
└── accounts/
    └── <account-uuid>/
        ├── state.sqlite                 # Per-account SQLite WAL (remote graph, base state, local index, jobs)
        └── state.sqlite-wal / -shm

~/.cache/clonedrive/                   # Mode 0700 (evictable cache & staging)
└── accounts/
    └── <account-uuid>/
        ├── blobs/                       # Content-addressed / inode-keyed sparse hydrated blobs
        ├── staging/                     # Atomic .part download/write staging (same filesystem as cache)
        └── thumbnails/                  # Bounded LRU thumbnail cache

$XDG_RUNTIME_DIR/clonedrive/           # Mode 0700
└── daemon.lock                          # Single-instance flock guard
```

As credenciais (`access_token`, `refresh_token`, BYOC `client_secret`) são **nunca foi escrito no disco em texto simples**; vivem exclusivamente no sistema Secret Service (`oo7`) marcado com `app=clonedrive` e `account_id=<account-uuid>`.

### 4.2. Modelo de dados de armazenamento e SQLite (`crates/storage`)

SQLite (`rusqlite` com `bundled` SQLite) é executado no `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, `PRAGMA busy_timeout = 5000`, `PRAGMA synchronous = NORMAL` (escalado/checkpointed em transições de estado crítico).

Quadros principais por conta:
1. **`remote_nodes`**: `file_id (PK)`, `drive_id`, `parent_id`, `name`, `mime_type`, `size_bytes`, `md5_checksum`, `sha256_checksum`, `head_revision_id`, `version`, `modified_time`, `trashed`, `starred`, `shared_with_me`, `shortcut_target_id`, `capabilities_json`, `export_links_json`, `updated_at`.
2. **`sync_roots`**: `root_id (PK)`, `remote_folder_id`, `local_path`, `mode` (`mirror` | `selective`), `paused`, `exclude_rules_json`.
3. **`sync_state` (3-Way Base Snapshot)**: `node_key (PK)`, `root_id`, `file_id`, `relative_path`, `local_inode`, `local_dev`, `base_local_mtime`, `base_local_size`, `base_local_sha256`, `base_remote_head_rev`, `base_remote_checksum`, `base_remote_name`, `base_remote_parent_id`, `disambiguated_name`, `status` (`synced` | `local_dirty` | `remote_dirty` | `conflict` | `error`).
4. **`change_cursors`**: `drive_id (PK)` (`"my_drive"` ou Shared Drive ID), `start_page_token`, `last_poll_at`, `last_full_reconcile_at`.
5. **`transfer_jobs`**: `job_id (PK)`, `direction` (`upload` | `download` | `export`), `file_id`, `local_path`, `total_bytes`, `transferred_bytes`, `chunk_size`, `resumable_session_uri`, `expected_sha256`, `priority`, `state` (`queued` | `active` | `paused` | `failed` | `completed` | `cancelled`), `attempt_count`, `next_retry_at`, `last_error`.
6. **`cache_entries`**`file_id (PK)`, `blob_path`, `size_bytes`, `hydrated_bitmap` (para rastreamento de intervalo esparso), `pinned` (disponibilidade off-line), `dirty`, `dirty_base_rev`, `last_accessed_at`, `verified_sha256`.
7. **`conflicts`**: `conflict_id (PK)`, `file_id`, `local_path`, `conflict_copy_path`, `reason`, `detected_at`, `resolved_at`.
8. **`fuse_inodes`**: `ino (PK)`, `file_id (UNIQUE)`, `parent_ino`, `entry_name`, `generation`.
9. **`storage_journal`**: `op_id (PK)`, `op_type` (`download_commit` | `cache_hydrate` | `cache_write_dirty` | `cache_evict` | `mirror_materialize`), `file_id`, `staging_path`, `target_path`, `expected_sha256`, `state` (`preparing` | `staged` | `committed` | `cleaning`), `created_at`, `updated_at`.

### 4.2.1. SQLite <-> Coerência de Cache Física e Protocolo de Recuperação de Crash

Porque os metadados SQLite e os arquivos físicos no `blobs/`, `staging/` e pastas de espelhos vivem em dois domínios de persistência (base de dados WAL vs. O sistema de arquivos POSIX), falhas (`SIGKILL`, perda de energia, `ENOSPC`) podem ocorrer entre quaisquer duas chamadas de sistema. O `crates/storage` obriga a uma restrição, **diário de gravação e protocolo de reconciliação idempotent**:

1. **Invariante de Colocação e Sistema de Arquivos:**
   - `staging/` deve residir sobre o **mesmo sistema de arquivos montado** como `blobs/` (e downloads de espelho usam um irmão oculto `.clonedrive-part.<op_id>` dentro do diretório de destino) assim `rename(2)` é estritamente atômico (`EXDEV` impossível).
   - O SQLite opera no modo `WAL` (`foreign_keys = ON`, `busy_timeout = 5000`). Os metadados normais são lidos/atualizados com `synchronous = NORMAL`; **cada commit de estado do `storage_journal` e transferencia/sincronização de transição de estado base com `synchronous = FULL` (ou limite `PRAGMA wal_checkpoint(PASSIVE)` explícito)** As transições assim reconhecidas sobrevivem à perda de energia.
2. **Protocolo de escrita/ materialização idempotente (4 Fases):**
   - **Fase 1 (`PREPARING`)** Inserir linha no `storage_journal(op_id, ..., state='preparing')` e commit SQLite transação antes de criar o arquivo de encenação.
   - **Fase 2 (`STAGED`)** Transmita bytes para `staging_path`, compute o SHA-256 incremental (e MD5 ao verificar arquivos de unidade legados), verifique a soma de verificação contra metadados esperados, chame `file.sync_all()` (`fsync`) e atualize `storage_journal.state = 'staged'`.
   - **Fase 3 (`COMMITTED`)** Executar atômico `rename(staging_path, target_path)`, chamada `fsync(parent_dir)`, e em um único SQLite transaction update `cache_entries`/`sync_state` (`verified_sha256`, `size_bytes`, `dirty=0`) + marcar `storage_journal.state = 'committed'`.
   - **Fase 4 (`CLEANING`)** Excluir a linha `storage_journal` completa (idempotente; Re-executando Fase 3/4 após um acidente logo após `rename` vê `target_path` já correspondente `expected_sha256` e termina comprometendo de forma limpa).
3. **Protocolo de despejo de cache seguro de duas fases:**
   - Verifique as condições atómicas: `pinned == 0`, `dirty == 0` e `active_fuse_handle_refcount == 0`.
   - Salvar `storage_journal(op_type='cache_evict', state='preparing')` e marcar `cache_entries.evicting = 1` no SQLite.
   - `unlink(blob_path)` (ignorando o `ENOENT` para a idempotência) -> `fsync(blobs_dir)`.
   - Remover linha `cache_entries` e linha `storage_journal` em uma transação SQLite. Se um crash ocorrer no meio do evicção, a replay inicial completa a limpeza do `unlink` e DB deterministicamente.
4. **Reconciliador obrigatório de recuperação de falhas (`recover_storage_state()`):**
   Executado em cada inicialização do servidor **antes** iniciar a sincronização de trabalhadores, filas de transferência ou montagens do FUSE:
   - **Linhas `storage_journal` não terminadas:**
     - `preparing`: remover o `staging_path` parcial (a menos que ligado a um `transfer_job` resumido com deslocamento válido) e excluir a linha de diário.
     - `staged`: se o `target_path` existir e corresponder ao `expected_sha256`, avance para a atualização do `committed` DB; Caso contrário, se o `staging_path` existir e corresponder ao `expected_sha256`, repetir o `rename` + `fsync(dir)` + DB commit; Descartar com segurança o arquivo de encenação corrompido e transferência de requeue.
     - `cache_evict`: terminar o `unlink` idempotent + SQLite exclusão da linha.
   - **Arquivos de estadiamento de órfãos** (`staging/*` sem `transfer_job` ativo/resumível e sem linha de diário `staged`): excluir com segurança.
   - **DB `cache_entries` apontando para bolhas físicas ausentes:**
     - Se `dirty == 0`: bitmap de hidratação clara / excluir linha `cache_entries` (será re-hidratado sob demanda).
     - If `dirty == 1`: **NUNCA faça upload de bytes vazios ou solte silenciosamente!** Entrada de quarentena no `conflicts`/`alerts` como um incidente de integridade crítica que requer revisão do usuário.
   - **Bolhas físicas órfãs** (`blobs/*` ausente do `cache_entries`): calcular o SHA-256 e verificar cruzadamente contra o `sync_state`/`storage_journal`; Se os dados limpos não forem objecto de referência, remover com segurança; se desconhecido/potencialmente sujo não comprometido escrever, mover para `quarantine/` e notificar usuário.
   - **Verificação da soma dos blobs `dirty == 1`:** Re- hash entradas de cache sujas na inicialização; se corrompido (bit rot / truncated crash write), parar o upload desse item e alertar o usuário em vez de enviar dados corrompidos para Drive.

### 4.3. Motor de Sincronização Bidirecional (`crates/sync-engine`)

#### 3-Way Reconciliation State Machine
Em vez de comparar apenas `local` vs. `remote` timestamps (o que provoca perda de dados silenciosos no clock skew ou deleções), o motor compara três estados por item: **Base (`B`, última sincronização confirmada)**, **Local (`L`)**, **Remoto (`R`)**.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Observing: inotify event / poll timer / wake / manual
    Observing --> Reconciling: Debounced local batch + Changes API delta
    Reconciling --> SafetyGate: Planned ops ready
    SafetyGate --> AwaitingConfirmation: Mass delete threshold exceeded
    AwaitingConfirmation --> Executing: User confirms
    AwaitingConfirmation --> Idle: User aborts / restores
    SafetyGate --> Executing: Within safety bounds
    Executing --> Verifying: Transfers & metadata ops complete
    Verifying --> Idle: Checksums & SQLite base state committed
    Executing --> ConflictPreserved: Concurrent L != B and R != B
    ConflictPreserved --> Idle: Conflict copy preserved & user notified
```

#### Regras de Reconciliação Núcleo e Proteção `headRevisionId` Não atômica

> **Restrição de Congruência Crítica:** O Google Drive API v3 faz **não** suporta o `If-Match` reforçado por servidor / condicional writes. Verificar `headRevisionId` antes de chamar `files.update` é **não-atómico** (Janela de corrida TOCTOU entre a verificação pré-voo e a conclusão do upload). Todas as atualizações locais a remotas aplicam-se, por conseguinte, a **protocolo conservador de verificação em duas fases**:
> 1. **Verificação Pré- Voo:** Consultar `headRevisionId`, checksum e `trashed` remotos antes de enviar. Se já divergir do `B`, aborte o `files.update` imediatamente, preserve a edição local como cópia de conflito e puxe o controle remoto.
> 2. **Verificação da linha de revisão pós- carregamento:** Imediatamente após `files.update` retorna `new_head_rev`, inspecione `revisions.list` para verificar se a revisão anterior do `new_head_rev` é igual a `B.rev`. Se um remoto concorrente invisível escrever $R_{\text{concurrent}}$ pousou durante a janela de upload, baixe $R_{\text{concurrent}}$ via `revisions.get` em uma cópia de conflito preservada (`<stem> (remote concurrent conflict YYYY-MM-DD HH-MM-SS)<ext>`), marque $R_{\text{concurrent}}$ com `keepForever=true` onde permitido, grave um conflito não resolvido e notifique o usuário.
> 3. **Resultado Ambíguo do Envio:** Se a falha da rede perder a resposta final do `files.update` e a reconciliação de sessão/revisão reutilizável não puder provar a propriedade exata, **nunca sobrescrever no lugar** — enviar a cópia local sob um nome com conflito e alertar o usuário.

| Base (`B`) | Local (`L`) | Remoto (`R`) | Ação determinística |
|---|---|---|---|
| `B` | `L == B` | `R == B` | No-op |
| `B` | `L != B` (modificado) | `R == B` | `headRevisionId == B.rev` remoto -> upload `L` -> verificação retornada **AND** linha de revisão pós-upload (`predecessor == B.rev`) -> update `B` (se raça concorrente detectada na linhagem, preservar $R_{\text{concurrent}}$ como copy e alert user de conflito) |
| `B` | `L == B` | `R != B` (modificado) | Baixar `R` via estadiamento `storage_journal` -> verificar checksum -> `fsync` + atômico `rename` -> atualizar `B` |
| `B` | `L != B` (modificado) | `R != B` (modificado) | **CONFLICT:** Se `sha256(L) == sha256(R)`, convergir de forma limpa (sem duplicata). Caso contrário, preservar `L` como `<stem> (local conflict YYYY-MM-DD HH-MM-SS)<ext>`, materializar `R`, salvar em tabela `conflicts`, notificar o usuário. |
| `B` | Excluído localmente | `R == B` | Passar **Portão de segurança de descompressão em massa** -> mover remoto para **Dirigir Lixeira** (`trashed=true`) -> remover `B` |
| `B` | Excluído localmente | `R != B` (modificado) | **Preservar os Dados:** Restaurar o `R` localmente e registrar aviso de conflito (nunca destruir edições remotas mais recentes). |
| `B` | `L != B` (modificado) | Apagado/Apagado remotamente | **Preservar os Dados:** Manter o arquivo modificado local, re- carregar como novo arquivo ou conflito de marca — NUNCA descarte edições locais não sincronizadas! |
| `None` | Criado localmente | `None` | Criar item remoto (`files.create`) -> salvar `file_id` e `B` |
| `None` | `None` | Criado remotamente | Materialize localmente (com desammbiguação de nome duplicado se o nome do irmão colidir) -> registro `B` |
| `B` | Movido/ Renomeado (mesmo `inode`/`dev` ou hash) | `R == B` | `files.update(name, addParents, removeParents)` — Recarga zero! |

#### Portão de segurança de descompressão em massa
Se algum lote de reconciliação única planeja as deleções `> 50` (ou `> 20%` de arquivos rastreados em uma raiz de sincronização, configurável), a execução pausa imediatamente e emite um alerta D-Bus de alta prioridade + notificação de desktop que requer aprovação explícita do usuário antes de propagar as deleções.

### 4.4. Motor de Transferência (`crates/transfer-engine`)

- **Fila Persistente:** Cada upload/download/export é uma linha durável no `transfer_jobs`. Na inicialização do servidor após o estoiro/reboot, a transição de tarefas `active` para o `queued` e retomar automaticamente (carrega a consulta `PUT Content-Range: bytes */total` no `resumable_session_uri` salvo; os downloads retomam a partir do `.part` existente bytes offset via `Range: bytes=offset-`.
- **& Memória de Concurrência Limitada:**
  - Semáforo global (padrão: 4 transferências simultâneas) + semáforo por conta (padrão: 3).
  - Buffers de streaming de tamanho fixo (8 MiB upload block buffer, 256 KiB download stream buffer) -> memória permanece constante, independentemente de transferir um arquivo de 10 KB ou um arquivo de 50 GB.
- **Caminhos prioritários:** O FUSE interativo on-demand lê > ações GUI/CLI acionadas pelo usuário > sincronização de espelho de fundo > pinning offline de fundo.
- **Largura de banda Throttling:** Limites opcionais configuráveis de upload/download KiB/s aplicados através de limitadores de taxa de token-bucket assync (`governor` ou limitador personalizado leve).

### 4.5. Sistema de Arquivos Virtuais (`crates/filesystem` — FUSE3 Progressivo

Implementado usando `fuser` + sem privilégios `fusermount3`, montado por padrão em `~/Google Drive/<account-label>/` (configurado):

```text
~/Google Drive/<account-label>/
├── My Drive/
├── Shared Drives/
│   └── <Drive Name>/
└── Shared with me/        # Optional / configurable mount visibility
```

- **Modelo de rosca:** O `fuser` é executado em threads dedicados ao OS para bloquear os callbacks do kernel FUSE nunca esfomear o Tokio assync executetime; requisita uma conexão assíncrona ao `storage` e ao `transfer-engine` através de canais delimitados.
- **Fase A — Streaming somente leitura (Stage 07a):**
  - `lookup`, `getattr`, `readdir` servido diretamente a partir de SQLite (`fuse_inodes` + `remote_nodes`), com atualização preguiçosa sob demanda `files.list` no cache falta / TTL expiração.
  - `read(offset, size)` verifica `cache_entries` bitmap de hidratação esparsa; faixas de bytes ausentes desencadeiam buscas de blocos HTTP `Range` priorizadas (doando de 1 MiB até 32 MiB em leituras sequenciais) escritas em blobs de cache esparsos.
  - Os arquivos nativos do Google Workspace expõem `.gdoc`/`.gsheet`/`.gslides` (ou `.desktop`) somente leituras lançando `webViewLink` através do manipulador MIME/URL registrado.
- **Fase B — Staging Write-Back seguro (fase 07b, desbloqueado apenas após a verificação de recuperação da fase A):**
  - `open( O_WRONLY|O_RDWR)`, `criar`, `escrever`, `truncato` materialize the file into the local cache blob, mark `dirty = 1` in SQLite, and serve reads/writes locally at native disk speed.
  - No `release`/`fsync` (com janela configurável de debunce, por exemplo, 3–5 segundos para coalescer padrões de editor multi-salva como Vim/LibreOffice renome atômico em salva), `transfer-engine` envia a bolha suja usando verificações de conflito `headRevisionId`.
  - `unlink` move arquivo remoto para Drive Trash (sujeito a portão de segurança).
  - Blobs limpos não pinos são despejados LRU quando cache se aproxima do tamanho máximo configurado pelo usuário; **Blobs presos e sujos nunca são despejados.**
- **Stale Mount e Suspende Recuperação:**
  - Na inicialização, verifique se FUSE mountpoints mortos (`ENOTCONN`), invoque com segurança o `fusermount3 -uz` apenas em pontos de montagem verificados antes de remontar.
  - Subscreva o `org.freedesktop.login1.Manager::PrepareForSleep`: flush/pause graciosamente antes de suspender, ative a sincronização do delta do `changes.list` no currículo.

### 4.6. Comunicação inter-processo (`crates/ipc` — D-Bus)

- **Ônibus:** Session D-Bus (`org.clonedrive.Daemon1`), acessível apenas ao UID do usuário logado.
- **Caminhos dos Objectos:**
  - `/org/clonedrive/Daemon` (`org.clonedrive.Daemon1`): status do servidor, versão, pausa/resumo global, recarga de configuração, lista de contas, iniciar login do OAuth.
  - `/org/clonedrive/Accounts/<uuid>` (`org.clonedrive.Account1`): quota, estado de sincronização, conflitos, montagem/desmontagem do FUSE, operações de arquivos em nuvem (`ListChildren`, `Search`, `CreateFolder`, `Rename`, `Move`, `Copy`, `Trash`, `Restore`, `DeletePermanent`, `SetOfflinePin`, `ExportDocument`, `ManagePermissions`).
  - `/org/clonedrive/Transfers` (`org.clonedrive.Transfers1`): inspeção da fila, pausa/resumo/cancel trabalho, sinal de `TransferProgress` acelerador (máximo 10 Hz atualizações em lote).
- **Invariante de Segurança:** As interfaces D-Bus NUNCA devolvem tokens OAuth, fichas de atualização ou segredos do cliente.

### 4.7. Sistema de Desenho e GUI do Tela Nativo (`crates/desktop` — `egui` / `eframe`)

- **Reative Zero-Odle Rendering:** O `eframe` é executado exclusivamente sob demanda; uma tarefa de fundo Tokio D-Bus ouvinte recebe sinais do `clonedrived` e invoca `egui::Context::request_repaint()` **Apenas** quando o estado visível realmente muda. Alvos de uso de CPU/GPU inativos ~0%.
- **Identidade Visual Original:** Estética Linux limpa, moderna e utilitária inspirada na precisão de desktop nativa contemporânea (iconografia original, hierarquia tipográfica clara, espaçamento nítido, elevação sutil da superfície — nunca clonar a marca web/desktop proprietária da Google ou ativos visuais).
- **Estrutura de navegação (10 Visualizações):**
  1. **Visão geral** (barras de armazenamento, saúde da conta, atividade recente, banner de conflitos pendentes)
  2. **Os Meus Arquivos** (breadcrumbs, lista/rede virtualizada alternar, pesquisa, ordenação, barra de ferramentas multi-selecionada, gaveta de inspetores de metadados)
  3. **Partilhado** (Comutador `Shared with me` + `Shared Drives`)
  4. **Recentes**
  5. **Estrelado / Favoritos**
  6. **Lixeira** (restore e apagamento permanente confirmado)
  7. **Transferências** (abas ativas/em espera/completadas/falhadas, telemetria de velocidade, pausa/cancel)
  8. **Sincronizar** (raízes de sincronização de espelhos, árvore de pastas selectiva, exclusões, status de montagem do FUSE, resolvedor de conflitos)
  9. **Contas** (adicionar/remover conta, assistente de configuração do BYOC OAuth, repartição de quotas)
  10. **Configurações** (tema Light/Dark/Auto via XDG Settings Portal, idioma EN / PT-BR, limites de cache, tampas de largura de banda, alternância inicial/sistema, exportação de diagnósticos)
- **& UX de acessibilidade:** Navegação de teclado (setas, Enter, Backspace, Ctrl+F, F2 renomear, Del lixeira, Ctrl+Shift+N nova pasta), limpar emblemas de alto contraste para Sincronizado / Sincronização / Desligado / Conflito / Estado de erro, e EN completo + PT-BR localização através de pacotes de tradução estruturados.
