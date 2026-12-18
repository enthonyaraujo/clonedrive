# Arquitetura Virtual do Sistema de Arquivos FUSE3 (`crates/filesystem`)

[Original em inglês](../../architecture/FUSE_FILESYSTEM.md) · [Documentação em português](../README.md)

**Situação:** Etapa 07 — Rolo progressivo (Fase 07a RO `T7.1`-`T7.2` -> Recuperação `T7.4` -> Fase 07b RW `T7.3`)
**Âmbito:** `VFS-01`, `VFS-02`, `VFS-03`, `VFS-04`, `VFS-07`, `VFS-08`, `VFS-09`, `LNX-06`, `T-D05`, `T-E03`, `PERF-07`, `B-07`, `TS-02`, `TS-03`, `TS-08`, `TS-14`, `TS-15`.

---

## 1. Fase 07a — Motor de montagem e metadados FUSE3 sem privilégios (`T7.1`)

- **Execução sem privilégios (Zero Root):** Usa Rust `fuser 0.20` puro (`default-features = false`, zero C `libfuse3-devel` header dependência) falando diretamente para `/dev/fuse` e `/usr/bin/fusermount3`.
- **Segurança e isolamento (`T-I04`, `T-T02`):**
  - Cada conta é montada em seu próprio ponto de montagem `0700` isolado (`~/Google Drive/<account>/`, alvos de link simbólico rejeitados).
  - Executa rigorosamente o `SessionACL::Owner` (**nunca** passa `allow_other` por padrão), `MountOption::NoDev`, `MountOption::NoSuid`, `MountOption::AutoUnmount` e `MountOption::RO` na Fase 07a.
- **Hierarquia de Diretório Virtual (`LNX-06`):**
  ```text
  ~/Google Drive/<account>/
  ├── My Drive/
  ├── Shared Drives/
  │   └── <Shared Drive Name>/
  └── Shared with me/        # Optional via config.fuse.show_shared_with_me
  ```
- **Inodos e Duplicados Persistentes (`fuse_inodes`, `TS-04`):**
  - Inodos sintéticos reservados: `1` (raiz), `2` (`My Drive`), `3` (`Shared Drives`), `4` (`Shared with me`).
  - Os nós dinâmicos de nuvem iniciam no `ino >= 100` persistiram duravelmente no SQLite `fuse_inodes(ino, file_id, parent_ino, entry_name, generation)`.
  - Duplicar nomes de arquivos de irmãos são deterministicamente desambiguados via `<stem> (id-<short>).<ext>`.
- **Arquitetura de Threading e Não- Blocking (`T-D05`):**
  - O `fuser` é executado em um pool dedicado ao OS (`n_threads = 4`, `clone_fd = true`), completamente dissociado do executor Tokio.
  - Os metadados de cache-miss atualizam e o `FuseAsyncBridge` cruzado de E/S na nuvem (`mpsc::channel(128)` limitado com tempo limite por solicitação `ETIMEDOUT`) para que os threads do kernel FUSE nunca passem fome em Tokio e as barracas de rede nunca congelem Nautilus, Dolphin ou Thunar.
- **IPC, CLI e GUI Control:**
  - `org.clonedrive.Fuse1` (`/org/clonedrive/Fuse`, `IPC_SCHEMA_VERSION = 7`): `MountDrive`, `UnmountDrive`, `ListMounts` e sinal `FuseMountsChanged` reativo.
  - CLI: `clonedrive-cli montagem de fusíveis|desmontar|status -- json.
  - GUI: Configurações -> **Unidade Virtual (FUSE3)** cartão com comandos de montagem/desmontagem e crachás de estado.

---

## 2. Fase 07a — Leitura de intervalos HTTP sob demanda e atalhos do Workspace (`T7.2`)

- **Leitor de alcance esparso (`crates/filesystem/src/reader.rs`, `VFS-03` fechado):**
  - Cada arquivo binário aberto aloca uma bolha de apoio esparsa (`allocate_sparse_blob`, 0 blocos físicos iniciais) no diretório isolado por conta `0700` blobs e rastreia blocos de 256 KiB hidratados via `SparseHydrationMap` persistiu no `cache_entries.hydrated_bitmap`.
  - Intervalos de bytes ausentes são obtidos sob demanda através do `DriveClient::fetch_bounded_range_bytes` (`Range: bytes=start-end`) sobre o `FuseAsyncBridge` com timeouts limitados (`ETIMEDOUT` mapeados de forma limpa por VFS para que os gerentes de arquivos nunca pendurem).
  - **Janela de pré- recepção adaptável:** Começa no `1 MiB` (`INITIAL_PREFETCH_BYTES`), duplica em leituras sequenciais consecutivas (`1 -> 2 -> 4 -> 8 -> 16 -> 32 MiB`, `MAX_PREFETCH_BYTES`), e reinicia imediatamente para `1 MiB` em qualquer busca aleatória.
  - **LRU Guarda de mão aberta (`T6.2` + `T7.2`):** O `open()` adquire um `ActiveHandleGuard` no `ActiveHandleRegistry` compartilhado (lançado no `release()`), impedindo que o despejo de LRU bifásico nunca desvincule um blob FUSE aberto ativamente enquanto executa o `CacheEvictionPolicy` (`PERF-09 <= 105%`) antes de escrever nova hidratação.
  - **Verificação empírica do `B-07` (Fedora 45 Btrfs, FUSE3 vivo):** Transmitindo um arquivo virtual 500 MiB com busca aleatória para compensar `0`, `250 MiB`, `499 MiB` e leitura sequencial no `100 MiB` concluída em **60 ms**, emitido exato adaptativo HTTP `Range` blocos `[1 MiB, 1 MiB, 1 MiB, 1 MiB, 2 MiB, 4 MiB]`, manteve alocação de disco físico `< 32 MiB`, e bloqueou o despejo agressivo LRU enquanto aberto.
- **Apenas leitura segura Google Workspace Stubs (`crates/filesystem/src/stubs.rs`, `VFS-07`, `T-E03`):**
  - Tipos nativos de espaço de trabalho do Google MIME renderizam como somente leitura determinística apenas os esboços JSON (`.gdoc`, `.gsheet`, `.gslides`, `.gdraw`, `.gform`, `0o400`) com `getattr.size == read().len()` exato e **zero** Pedidos `alt=media`.
  - Cada URL `webViewLink` e stub analisado é rigorosamente validado com `clonedrive_core::validate_drive_web_url` (apenas `https://docs.google.com/...` ou `https://drive.google.com/...`); `javascript:`, `file://`, `http://`, shell-metacaracter, ou não confiável-host links são rejeitados (`T-E03`), e navegador lança usar `open::that_detached` sem invocar um shell.

---

## 3. Recuperação após falha de montagem (`ENOTCONN`), encerramento inesperado e suspensão (`T7.4`)

- **Recuperação de Stale-Mount gerenciado (`crates/filesystem/src/recovery.rs`, `VFS-09`, `TS-08`, `T-D05`):**
  - Estritamente aplica `is_managed_mountpoint(mountpoint, managed_root)` antes de qualquer comando de recuperação, rejeitando `/`, `/home`, `managed_root` em si, `..` travessias, ou qualquer caminho arbitrário fora do diretório de montagem gerenciado do CloneDrive para que `fusermount3 -uz` pode **nunca** diretórios do usuário ou do sistema.
  - Detecta as montagens desactivadas/ desactivadas tanto através do `ENOTCONN` (`Transport endpoint is not connected`) no `symlink_metadata` como do `/proc/self/mountinfo` (`fstype == "fuse.clonedrive"`, desactivando os espaços `\040`).
  - Executa automaticamente na inicialização do daemon (`FuseService::recover_stale_mounts_on_boot`) e imediatamente antes do `mount_drive`, re-garantindo a propriedade rígida do ponto de montagem do `0700` antes de remontar.
  - O desligamento do servidor gracioso (`SIGINT`/`SIGTERM`) desmonta de forma limpa todas as sessões ativas através do `BackgroundSession::umount_and_join`.
- **Manuseamento de Suspender / Continuar (`crates/daemon/src/lifecycle.rs`, `VFS-09`, `TS-15`):**
  - `SystemLifecycleCoordinator` assina o sistema D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(bool)` (degradando graciosamente em ambientes mínimos/contentores).
  - No `PrepareForSleep(true)`: marca o `TransferEngine::set_system_suspended(true)` e executa checkpoints passivos do SQLite WAL (`PRAGMA wal_checkpoint(PASSIVE)`) em todas as contas ativas.
  - No `PrepareForSleep(false)`: limpa o estado suspenso, desperta filas de transferência e executa uma pesquisa incremental imediata do `changes.list` em todas as unidades compartilhadas e `My Drive` de cada conta para que as edições em nuvem feitas enquanto dormem apareçam imediatamente.

---

## 4. Fase 07b — `VFS-08` Validação e gravação assíncrona segura (`T7.3`)

Desbloqueado após a Fase 07a (`T7.1`, `T7.2`) e Recuperação (`T7.4`) passou todos os portões vivos Fedora 45 FUSE3 (`VFS-04`, `VFS-08`, `T-T03`, `T-D05`, `TS-14`).

### 4.1. Investigação Semântica Empírica `VFS-08` POSIX (Fechada)

1. **`unlink`- enquanto está aberto:** Quando o `unlink(parent, name)` visa um inode com identificadores abertos ativos (`SparseRangeReader::has_open_handles`), o CloneDrive imediatamente descola sua entrada de diretório `fuse_inodes`, fixa o descritor de arquivo de backup do sistema operacional em cada identificador aberto, e registra um `PendingUnlink { trash_on_release: true }`. Leitores/escritores ativos continuam executando `read`/`write`/`fstat` sem problemas até que o `release()` final mova o item de nuvem para Drive Trash (`trashed = true`, nunca `files.delete`).
2. **Editor Safe-Salve (Temp `rename` sobre o arquivo existente aberto — LibreOffice / Vim / VS Code):**
   - **Kernel VFS Dcache Finding (Observado ao vivo no kernel Linux do Fedora 45 FUSE):** No `rename(src_dentry, dst_dentry)`, o Linux VFS liga o nome de dentry ao destino **`src_ino`** e despeja o `dst_ino` do dcache. A exclusão do `src_ino` faria com que o `open(dst_name)` subsequente no `metadata_ttl` atingisse um `ENOENT` obsoleto.
   - **Solução implementada (`perform_safe_save_replace`):** CloneDrive pinos existentes alças abertas no `dst_ino` como um snapshot somente leitura (`PendingUnlink { trash_on_release: false }`), estágios atomicamente `src` bytes via mesmo-diretório `.part` + `fsync` + `rename` no caminho blob do `dst`, exclui `dst_ino` do `fuse_inodes`, e **religa o `src_ino` ao `(file_id = dst_fid, parent_ino, dst_name)`**. Resultado: os leitores existentes continuam a ler v1 de forma limpa sem leituras rasgadas, novas aberturas lidas v2 imediatamente com zero `ENOENT`, e assincronização de gravação atualiza o **Google Drive `file_id` original**, preservando 100% da linhagem de revisão em nuvem.
3. **Concurrência Multi- Threaded (`TS-14`):** Per-`file_id` I/O bloqueia serialize mutações para o mesmo blob de apoio, permitindo que os arquivos não relacionados para transmitir e palco em paralelo através do 4-thread `fuser` OS pool sem impasses ou Tokio fome.

### 4.2. Segurança de gravação e conflito / defesas de exclusão

- **Gravações Locais de Velocidade Nativa (`crates/filesystem/src/writer.rs`):** `create`, `open(RW)`, `write` e `setattr(truncate)` mutam blobs locais isolados `0600` no `blobs_dir` marcados `dirty = 1` (apenas protegidos do despejo de LRU bifásico até que o upload verificado seja concluído). Zero chamadas de rede em nuvem bloco `write()`.
- **Envio Coalescido Denunciado:** `release()` / `fsync()` agendar um upload assync debounded (`DEFAULT_WRITEBACK_DEBOUNCE = 3s`, flushed síncrona no `destroy()`/unmount) através de 256 sessões resumiveis alinhadas KiB (`upload_dirty_inode`), religando o `local_*` provisório inodes para sua nuvem permanente `file_id` enquanto preserva o `ino`.
- **Defesa de Conflito TOCTOU de dois estágios (`AGENTS.md` §3.7, `T-T03`, `TS-05`):** Antes de atualizar uma nuvem existente `file_id`, `upload_dirty_inode` verifica `headRevisionId` ao vivo contra `dirty_base_rev` (carregando uma cópia `(conflict fuse-...)` irmão + gravando `ConflictRecord` e `sync_audit_log` em divergência), e após o upload inspeciona `revisions.list` via `find_intervening_revisions` (chamando `keepForever=true` e preservando versões intervenientes em corridas de carga média).
- **O Disjuntor de Destruição de Lixeira apenas exclui e de Massa (`AGENTS.md` §3.10–3.11, `T-D01`):** `unlink` e `rmdir` estritamente chamar `DriveClient::trash_file` (`trashed = true`), NUNCA `files.delete`, e aplicar `FuseMassDeletionGuard` (arquivos `> 50` ou itens `> 20%` rastreados) salvar um `MassDeletionGateRecord` durável e recusar novas deleções com `EACCES` até confirmado.
- **Google Workspace Stub Protection:** `.gdoc`/`.gsheet`/`.gslides`/`.gdraw`/`.gform` stubs permanecem estritamente somente para leitura (`0o400`, `EROFS` em write/truncate/open-RW) mesmo em montagens RW.
