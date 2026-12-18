# Arquitetura do cliente do Google Drive API v3 (`crates/drive-api`)

[Original em inglês](../../architecture/DRIVE_API_CLIENT.md) · [Documentação em português](../README.md)

**Etapa:** 03 — Cloud File Manager e Drive API v3 Cliente
**Crate:** `clonedrive-drive-api`
**Mock Harness:** `tests/fake_drive` (`clonedrive-fake-drive`)

---

## 1. Princípios de desenho

1. **Apenas HTTPS/TLS diretos (`rustls`) (`T-S03`):**
   - Os objetivos de produção visam `https://www.googleapis.com/drive/v3` e `https://www.googleapis.com/upload/drive/v3` diretamente sem proxies intermediários.
   - O `DriveEndpoints` rejeita qualquer URL não-HTTPS, a menos que seja construído explicitamente através do `DriveEndpoints::for_local_mock` ligado estritamente ao `127.0.0.1` / `localhost` para testes offline.
   - O `reqwest::Client` obriga o `redirect::Policy::none()` a redirecionar o `3xx` inesperadamente (por exemplo, redirecionamentos de erro de login/HTML no `exportLinks`) nunca são seguidos silenciosamente ou escritos em disco.
2. **Máscaras de resposta parcial mínima `fields` (`AD-API-02`):**
   - Cada pedido `about.get`, `files.list`, `files.get`, `files.create`, `files.update`, `files.copy`, `drives.list`, `permissions.list`, e `revisions.list` passa uma máscara `fields=...` mínima explícita (`FILE_FIELDS`, `FILE_LIST_FIELDS`, `ABOUT_FIELDS`, etc.) para conservar quota e largura de banda.
3. **Exposição Credencial Zero (`T-I01`, `AUTH-03`):**
   - O `DriveClient` obtém fichas de suporte `SecretString` através do `AccessTokenProvider` (implementado por conta `AccountAuthManager`).
   - No HTTP `401 Unauthorized`, o `DriveClient` delega para o `AccountAuthManager::force_refresh_on_unauthorized()` para que os trabalhadores simultâneos coalesçam em uma única chamada de atualização serializada.
   - Os cabeçalhos do `Authorization` e os tokens do portador nunca são registrados, mesmo no nível do `TRACE`.
4. **Padrão de Lixeira Não Destrutivo (`AGENTS.md` §3.10):**
   - `trash_file()` (`PATCH /files/{id}` com `trashed=true`) é a API de exclusão padrão.
   - `files_delete_permanent()` (`DELETE /files/{id}`) requer um token `PermanentDeleteConfirmation::confirmed_trash_delete()` explícito e é reservado exclusivamente para a exclusão de lixeira confirmada.
5. **Nomes remotos e guarda de ciclo de atalhos não confiáveis (`T-T01`, `T-D02`):**
   - Os nomes de arquivos remotos são armazenados literalmente no `remote_nodes.name`, enquanto os consumidores locais usam `DriveFile::safe_local_name()` / `clonedrive_core::sanitize_remote_filename()` para bloquear `/`, `\`, `\0`, `.`, `..`, bytes de controle e nomes `> 255`-byte.
   - O `DriveClient::resolve_shortcut_chain()` rastreia um ancestral `HashSet<FileId>` e a contagem de saltos limitada para rejeitar atalhos cíclicos (`ShortcutCycle`) e alvos em falta na superfície (`DanglingShortcut`).

---

## 2. Persistência de metadados SQLite (`remote_nodes`)

O `crates/storage` (`AccountStateDb`, esquema v2) persiste por conta dos metadados do Drive no `~/.local/state/clonedrive/accounts/<uuid>/state.sqlite`:

- `remote_nodes`: `file_id`, `drive_id`, `parent_id`, literalmente `name`, `mime_type`, `size_bytes`, `md5_checksum`, `sha256_checksum`, `head_revision_id`, `version`, `modified_time`, `viewed_by_me_time`, `trashed`, `starred`, `shared_with_me`, `shortcut_target_id`, `shortcut_target_mime`, `web_view_link`, `thumbnail_link`, `capabilities_json`, `export_links_json`, `updated_at`.
- `shared_drives`: IDs de unidade compartilhada em cache e nomes de exibição.
- `account_quota`: último snapshot de quota de armazenamento `about.get` (`AUTH-07`).
- `thumbnail_cache`: Índice de metadados LRU para cache de miniaturas por conta limitada (`FM-15`).

---

## 3. Ambiente de testes com API simulada (`tests/fake_drive`)

O `tests/fake_drive` fornece um servidor HTTP/1.1 Google Drive API v3 em processo, com conexão ao `127.0.0.1:0` que suporta:

- Arquivo/pasta/curto-corte/direção compartilhada com real MD5 e SHA-256.
- `files.list` e `drives.list` Paginados com análise de consulta `q` (`parents`, `trashed`, `starred`, `sharedWithMe`, `name contains`, `mimeType`) e `orderBy`.
- `about.get`, `files.create`, uploads multiparte/media, `files.update`, `files.copy`, `files.delete`, `permissions.*`, `revisions.*`, `files.export`, `/export-link/...`, e `/thumbs/...`.
- Os botões de injeção de falhas determinísticos (`expected_bearer`, forçaram os modos de falha `401` / `429 Retry-After`, `exportSizeLimitExceeded`, `exportLinks` HTML/302/504, `cannotDownloadAbusiveFile` e `enforceExpansiveAccess`).
