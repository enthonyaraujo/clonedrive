# Arquitetura bidirecional do motor de sincronização (`clonedrive-sync-engine`)

[Original em inglês](../../architecture/SYNC_ENGINE.md) · [Documentação em português](../README.md)

**Etapa:** 05 — Motor de Sincronização Bidirecional (`T5.1`–`T5.4`)
**Data:** 2026-12-10
**Crates:** `clonedrive-sync-engine`, `clonedrive-storage`, `clonedrive-drive-api`, `clonedrive-transfer-engine`
**Invariante de Segurança:** `#![forbid(unsafe_code)]`, `O_NOFOLLOW` prevenção de fuga de link, zero sobrescritos silenciosos, perda de dados local não sincronizada zero.

---

## 1. Pilares Arquitetônicos Principais

1. **Reconciliação de 3 vias com ancoragem ID (`Base × Local × Remote`, `SYNC-01`):**
   - Cada arquivo rastreado está ancorado em seu Google Drive `file_id` imutável em SQLite WAL por conta (`sync_state`).
   - As decisões destrutivas são **nunca** Feito apenas a partir do `mtime`; A igualdade de conteúdo está ancorada no streaming `SHA-256` checksums e servidor `headRevisionId`.
   - Os nomes/movimentos locais são combinados através do `(inode, dev)` (regressando à correspondência exata do `sha256`) e propagados usando apenas metadados do `PATCH /drive/v3/files/{id}` (`RemoteMoveOrRename`) com **re- carregamento de mídia zero**.
2. **Monitorização local, Exclusões e Contenção de Symlinks (`T5.1`, `SYNC-05`, `SYNC-06`, `T-T01`, `T-T02`):**
   - `LocalSyncWatcher` usa Linux `inotify` (`notify 9.0` + `notify-debouncer-full 0.8`) para coalesce Vim, LibreOffice e VS Code atômico salvar explosões.
   - `ENOSPC` / `MaxFilesWatch` superficies uma dica `sysctl -w fs.inotify.max_user_watches=524288` acionável e programa um rescan defensivo; O `IN_Q_OVERFLOW` (`Flag::Rescan`) programa uma verificação de reconciliação de segurança.
   - O `ExcludeFilter` aplica editor/swap/defaults incorporados (`4913`, `*.swp`, `.~lock.*#`, `*.clonedrive.part`, `.git/`), regras personalizadas por raiz e `<sync_root>/.clonedriveignore` (comentários de suporte, apenas para diretórios `/`, globs e negações `!`).
   - O `SyncPathGuard` obriga a higienização determinística remota de nomes de arquivo, contenção canônica de raiz, iterativa (não-recursiva) traversal diretório suportando 50+ níveis aninhados (`TS-03`), validação por segmento `symlink_metadata` e abertura de arquivos `libc::O_NOFOLLOW` forçados ao kernel — as conexões simbólicas que apontam para fora da raiz de sincronização (por exemplo, `/etc/shadow`, `~/.ssh`) nunca são seguidas.
3. **Per-Drive Muda API v3 e Polling Adaptive (`T5.2`, `SYNC-03`, `SYNC-04`, `FM-10`, `SYNC-12`):**
   - `DriveChangesPoller` mantém linhas `change_cursors` isoladas para `"my_drive"` e cada unidade compartilhada ativada (`supportsAllDrives=true`, `includeItemsFromAllDrives=true`, `includeRemoved=true`).
   - Cada página do `changes.list` compromete todos os upserts do `remote_nodes`, as deleções do `removed=true` e o `startPageToken` atualizado dentro **uma transacção WAL atómica durável (`apply_changes_page_atomic`)** — O `startPageToken` nunca avança antes da durabilidade da página ser garantida.
   - Distingue corretamente o `removed=true` (reclamação de acesso / exclusão permanente) do `file.trashed=true` (metais de lixeira preservados).
   - O `pageToken` expirado (`410 Gone` / `invalidPageToken`) ativa automaticamente a deriva de cura `full_reconcile_drive` de unidade única sem tocar em outras unidades.
   - O `AdaptivePollScheduler` adapta-se entre os intervalos ativos do `30–60 s` e inativos do `2–5 min` com gatilhos instantâneos (reconectar rede, despertar do sistema, foco de UI, sincronização manual) e auditorias completas periódicas (`SYNC-12`). Por `SYNC-04`, os webhooks push (`changes.watch`) são intencionalmente omitidos porque requerem um servidor HTTPS público intermediário proibido pela nossa arquitetura direta para o Google.

---

## 2. Defesa de conflitos não-atómica de dois estágios (`T-T03`, `TS-05`)

Como a API v3 do Google Drive não impõe pré-condições do `If-Match` no lado do servidor em uploads de mídia reutilizáveis, uma verificação `headRevisionId` do pré-voo sozinho deixa uma janela TOCTOU não atômico durante o upload. O `upload_with_two_stage_conflict_defense` obriga duas etapas de defesa obrigatórias:

1. **Etapa 1 — Verificação pré-voo:** Chama o `files.get(file_id)` antes de enviar. Se `live.head_revision_id != base_head_rev` e checksums diferem, o upload é abortado imediatamente; a edição local é copiada para `<stem> (conflict local-<ts>).<ext>`, a versão remota é encenada atomicamente através de 4 fases `AtomicStagingWriter`, e ambos `conflicts` + `sync_audit_log` (`preflight_conflict`) são persistidos.
2. **Etapa 2 — Verificação de linha `revisions.list` pós- carregamento:** Depois de terminar o upload resumido (`new_head_rev`), consultas `revisions.list(file_id)` e inspeciona cada revisão do servidor estritamente entre `base_head_rev` e `new_head_rev`:
   - Se alguma revisão interveniente tiver descido durante a janela de envio do TOCTOU:
     1. Tentativas `revisions.update(keepForever=true)` (melhor esforço quando permitido por Drive).
     2. Transfere os bytes exatos da revisão interventiva (`GET /files/{id}/revisions/{revId}?alt=media`) e os commits via o estadiamento atômico de 4 fases para `<stem> (conflict remote-<revId>).<ext>`.
     3. Persiste em um `ConflictRecord` com ambos SHA-256 digere + timestamps e adiciona uma entrada `sync_audit_log` (`toctou_race_preserved`).
   - Em erros de rede ambíguos após o envio de blocos (`TS-06`), conservativamente envia o arquivo local como uma cópia com conflito em vez de arriscar uma sobrescrita silenciosa.

---

## 3. Sincronização Seletiva, Desambiguação Duplicada, Disjuntor Só de Lixeira e Deleção em Massa

- **Sincronização Seletiva de Sub- Árvores (`SYNC-02`):** Desmarcando uma pasta no `SyncMode::Selective` emite `SyncAction::DeselectLocalOnly` para arquivos locais não modificados, excluindo APENAS a cópia local e **nunca** Chamando o `trash_file` remotamente. Se um arquivo desselecionado tiver edições locais não sincronizadas, essas edições serão enviadas primeiro em vez de descartadas.
- **Duplicar irmãos remotos (`SYNC-10`, `T-T06`, `TS-04`):** Os irmãos que compartilham o mesmo `(parent_id, name)` higienizado são materializados deterministicamente como `<stem> (id-<short>).<ext>` ancorados no `file_id`.
- **Remoto por Omissão Exclui para Lixeira (`AGENTS.md` §3.10):** Exclusões locais propagam-se através do `files.update(trashed=true)` (`SyncAction::TrashRemote`), nunca `files.delete` permanente.
- **Disjuntor de separação em massa (`SYNC-09`, `T-D01`, `TS-12`):** Se um passe de sincronização excluir arquivos `> 50` OR `> 20%` de arquivos rastreados em uma raiz (na direção `local_to_remote` ou `remote_to_local`), a propagação da exclusão para imediatamente, persiste uma linha de portão `pending_mass_deletions` + `sync_audit_log` (`mass_deletion_blocked`), e requer confirmação explícita do usuário (nunca pré-selecionada).
- **Trilho de Auditoria Local (`T-R01`):** Cada conflito (`preflight_conflict`, `toctou_race_preserved`, `conflict_detected`), gatilho disjuntor (`mass_deletion_blocked`), Lixeira remota (`remote_trashed`) e exclusão local (`local_deleted`, `selective_deselected_local`) é gravado duravelmente no `sync_audit_log`.

---

## 4. Matriz de verificação (`T5.1`–`T5.3`)

| Cenário / Propriedade | Suíte | Resultado Verificado |
|---|---|---|
| Oráculo de 3 vias `proptest` (**10,000 casos randomizados**, 4 invariantes matemáticas: perda de dados local não sincronizada zero, idempotência, convergência, contenção) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs` | PASS (casos `10,000/10,000`, 0 contraexemplos) |
| `TS-05` Raça TOCTOU de carga média (Linha `revisions.list` + `keepForever=true` + cópia de conflito atômico) e pré-voo / arquivo remoto-delete-de-editado | `t53_reconciler_toctou_proptest.rs` | PASS — ambas as versões preservadas byte-for-byte com auditoria SHA-256 |
| Árvore de diretórios profunda `TS-03` (escane iterativa de 50 níveis + `inotify` ao vivo de 30 níveis) | `t51_watcher_filter_guard.rs` | PASS — Overflow da pilha de recursão zero |
| `TS-04` Unicode/special chars, `proptest` path fuzzing (512 casos), desambiguação de irmãos duplicados, renomeação local de reupload zero | `t51_watcher_filter_guard.rs` & `t53_reconciler_toctou_proptest.rs` | PASS |
| `T-T02` Symlink escape (`O_NOFOLLOW`, arquivo + dir intermediário + raiz sinligada) | `t51_watcher_filter_guard.rs` | PASS |
| `SYNC-02` Selective subtree deselection without remote delete | `t53_reconciler_toctou_proptest.rs` | PASS |
| Disjuntor de descompressão em massa `TS-12` (55/60 arquivos parados até confirmado, Lixeira-somente na confirmação) | `t53_reconciler_toctou_proptest.rs` | PASS |
| `TS-14` e `TS-07` Sincronização multi-root simultânea + idempotência de reinício SQLite | `t53_reconciler_toctou_proptest.rs` | PASS |
