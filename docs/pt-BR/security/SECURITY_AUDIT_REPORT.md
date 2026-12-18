# Relatório de Auditoria de Segurança Formal (`T9.1` / `REL-03`)

[Original em inglês](../../security/SECURITY_AUDIT_REPORT.md) · [Documentação em português](../README.md)

**Projeto:** CloneDrive (Native Linux Google Drive Client em Rust)
**Etapa:** 09 — Endurecimento de segurança, teste de imersão e otimização de desempenho
**Tarefa:** `ETAPA 09 - T9.1`
**Data de auditoria:** 2026-12-15
**Ambiente da máquina:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, `cargo-audit`, `cargo-deny`, `readelf`
**Veredicto da porta (`REL-03`):** **PASS — 0 Critical, 0 High, 0 Unremediated Medium findings; 24/24 Ameaças STRIDE verificadas**

---

## 1. Resumo Executivo

Uma auditoria de segurança formal foi executada em todas as 11 caixas de aplicativos (`crates/core`..`crates/cli`), `tests/fake_drive`, `deny.toml`, `Cargo.lock`, e os binários de lançamento ELF x86_64 compilados (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) contra `docs/security/THREAT_MODEL.md` (§3–§4).

- **24 / 24 Ameaças STRIDE (`T-S01`..`T-E03`)** são verificados através de testes de regressão automatizados em suítes de integração `tests/security/tests/stride_audit.rs` e nível de engradado.
- **4 resultados de endurecimento do concreto (`F-01`..`F-04`)** foram descobertos durante esta auditoria e remediados em código antes de assinar o `T9.1`.
- **Cadeia de Fonte (`cargo-audit` e `cargo-deny`):** **0 vulnerabilidades de segurança** 611 dependências de grade bloqueadas; `advisories ok, bans ok, licenses ok, sources ok`; Supressões de consulta zero (`ignore = []` no `deny.toml`); `openssl-sys` explicitamente banido. Três avisos de informação `unmaintained` upstream (`zbus_names 4.3.5`, `zvariant 5.15.1`, `zvariant_derive 5.15.1` puxado transitivamente através de `oo7`/`ksni` D-Bus v5 stack enquanto o espaço de trabalho `zbus` é `6.6`) são rastreados transparentemente com zero CVEs.
- **Endurecimento Binário ELF:** Todos os três binários de lançamento (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) são compilados como **PIE**, **RELRO completo (`GNU_RELRO` + `BIND_NOW`)**, **NX (`GNU_STACK RW`)**, com **zero `RPATH`/`RUNPATH`**, **zero conexões dinâmicas OpenSSL**, **zero segredos OAuth incorporados**, **100% `#![forbid(unsafe_code)]`** através de caixas de trabalho.

---

## 2. Achados e Remediações de Auditoria

| Procurar ID | Severidade | Ameaça Ref. | Discovery | Remediação Aplicada | Situação |
|---|---|---|---|---|---|
| **`F-01`** | Médio | `T-I01` | `redact_secrets()` esfregado `ya29.`, `1//`, `Bearer`, e chaveado `client_secret=...`, mas não redigiu não-keyed autônomo `GOCSPX-...` Google OAuth cliente secreto literais se emitido sem um prefixo de chave. | Adicionado caso-insensível autônomo `gocspx-` prefixo esfregando no `crates/core/src/logging.rs` e adicionado à prova de regressão no `stride_t_i01_trace_redaction_covers_all_token_and_secret_patterns`. | **Correcção e Verificada** |
| **`F-02`** | Médio | `T-E03` | `validate_drive_web_url()` espaços rejeitados e caracteres de controle, mas não permitidos metacaracteres shell/quota (`;`, `$()`, `` ` ``, `\|`, `<`, `>`, `"`, `'`, `\`) in paths/queries of `.gdoc` stubs (e.g. `https://docs.google.com/d/1;id`). | `validate_drive_web_url()` apertado no `crates/core/src/sanitize.rs` para rejeitar todos os metacaracteres shell/quota, mantendo os parâmetros de consulta válidos do Google OAuth e Drive/Docs (`?`, `&`, `=`, `+`, `%`, `/`, `-`, `_`, `.`, `:`, `~`, `#`). | **Correcção e Verificada** |
| **`F-03`** | Baixo | `T-D06` / `T-E03` | `clonedrive-cli open-stub` chamado `fs::read(path)` não ligado ao abrir arquivos não confiáveis `.gdoc`/`.gsheet`. | Thread limitado lido no `crates/cli/src/desktop_cmd.rs` através do `File::take(64 KiB + 1)` rejeitando cargas úteis superdimensionadas de forma limpa antes da análise JSON. | **Correcção e Verificada** |
| **`F-04`** | Médio | `T-S03` | O `parse_strict_https()` no `crates/auth/src/config.rs` verificou o `https://` e a máquina não vazia, mas não rejeitou URLs que carregam o utilizadorincorporado (`https://user:pass@host/...`). | Atualizado `parse_strict_https()` para rejeitar `username()` não-vazio ou `password().is_some()`, correspondente `DriveEndpoints::validate_outbound_url()`. | **Correcção e Verificada** |
| **`F-05`** | Informação | `T-E01` | `cargo audit` relatou 3 avisos `unmaintained` a montante (`RUSTSEC-2026-0370`/`0371`/`0372`: `zvariant`/`zvariant_derive 5.15.1`, `zbus_names 4.3.5` puxados transitivamente por `ksni 0.3.9` / `oo7 0.7.3`). Zero vulnerabilidades conhecidas. | Gravado honestamente sem adicionar o `deny.toml` ignora; monitore as atualizações do `ksni`/`oo7` para o `zbus 6` / `zgvariant 2`. | **Aceitado (Info — 0 CVEs)** |
| **`F-06`** | Informação | Endurecimento do ELF | O padrão `cargo build --release` não emite canários C `__stack_chk_fail` em dependências de C agrupadas (`libsqlite3-sys`, `aws-lc-sys`) sem a distribuição `%build_cflags`. Todo o código Rust do espaço de trabalho obriga `#![forbid(unsafe_code)]`. | Documentado para o estágio 10 RPM/DEB empacotamento para passar Fedora `%build_cflags` (`-fstack-protector-strong -D_FORTIFY_SOURCE=3`) para `cc` builds. | **Rastreado (Stage 10 Empacotamento)** |

---

## 3. Matriz de verificação completa da ameaça de STRIDE (24 / 24)

| ID da ameaça | Categoria | Severidade | Verificação automática / Prova de código | Veredito |
|---|---|---|---|---|
| **`T-S01`** | Spoofing | Alta | `tests/security::stride_t_s01_oauth_pkce_state_and_single_use_loopback`, `crates/auth/src/pkce.rs`, `crates/auth/src/loopback.rs` — PKCE S256 >= 32B CSPRNG, 256 bits `subtle::ConstantTimeEq` `state`, `127.0.0.1:<ephemeral>` ouvinte de uso único, tempo limite 180s. | **PASS** |
| **`T-S02`** | Spoofing | Alta | `tests/security::stride_t_s02_dbus_surface_and_desktop_boundary`, `cargo tree -p clonedrive-desktop --depth 1` — `desktop` depende estritamente de `core` + `ipc`; DTOs de token de saída zero sobre a sessão D-Bus; Agente original do `clonedrive/<ver>`. | **PASS** |
| **`T-S03`** | Spoofing | Alta | `tests/security::stride_t_s03_strict_https_transport_enforcement`, `crates/auth/src/client.rs`, `crates/drive-api/src/client.rs` — `rustls`, `redirect::Policy::none()`, zero `danger_accept_invalid_certs`, `https://` + zero userinfo forçado (`F-04`). | **PASS** |
| **`T-T01`** | Tamperação | Crítico | `tests/security::stride_t_t01_and_t_t02_path_traversal_and_symlink_escape`, `crates/sync-engine/tests/t51_watcher_filter_guard.rs` (`proptest_path_sanitizer_never_escapes_sync_root`) — rejeita `..`, `/`, `\`, `\0`, caracteres de controle, `>255`B, obriga a contenção canônica. | **PASS** |
| **`T-T02`** | Tamperação | Crítico | `tests/security::stride_t_t01_and_t_t02_path_traversal_and_symlink_escape`, `t51::tt02_symlink_escape_rejected_for_files_and_dirs_with_o_nofollow` — `SymlinkPolicy::Ignore` + por segmento `symlink_metadata` + `O_NOFOLLOW`. | **PASS** |
| **`T-T03`** | Tamperação | Alta | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved`, `t73::t73_conflict_preservation_and_ts14_multithreaded_concurrency` — Pré-voo em 2 estágios + pós-carga linhagem `revisions.list` + `keepForever` + cópia de conflito. | **PASS** |
| **`T-T04`** | Tamperação | Alta | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `t61::ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently`, `t41::ts07_crash_before_and_after_rename_recovers_cleanly_and_idempotently` — `storage_journal` + `fsync` + `rename` + SQLite WAL (`synchronous != OFF`). | **PASS** |
| **`T-T05`** | Tamperação | Médio | `t61::ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty` — Verificação `verified_sha256`, limpeza auto-cura bit-rot, quarentena bit-rot sujo e parada de upload. | **PASS** |
| **`T-T06`** | Tamperação | Alta | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload` — `file_id`-estado ancorado + `<stem> (id-<short>).<ext>` determinístico. | **PASS** |
| **`T-R01`** | Repúdio | Médio | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/storage/src/sync_state.rs` — `sync_audit_log` apenas para metadados locais para conflitos, portões de remoção de massa, ações de Lixeira. | **PASS** |
| **`T-I01`** | Disco Info. | Crítico | `tests/security::stride_t_i01_trace_redaction_covers_all_token_and_secret_patterns`, `ts10::trace_logs_leak_zero_secrets_across_full_exchange_userinfo_refresh_revoke`, `t31::t31_zero_secret_leakage_in_trace_logs` — `SecretString` + `RedactingMakeWriter` + `JournaldSecretGuard` + independente `GOCSPX-` (`F-01`). | **PASS** |
| **`T-I02`** | Disco Info. | Crítico | `tests/security::stride_t_i02_fail_closed_without_secret_service`, `ts10::fail_closed_when_secret_service_unavailable_writes_zero_plaintext_files`, `ts10::live_secret_service_oo7_roundtrip_when_session_keyring_available` — estritamente `oo7` Secret Service, zero recurso de texto simples. | **PASS** |
| **`T-I03`** | Disco Info. | Alta | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/daemon/tests/multi_account_isolation.rs` (`ts16`) — isolado DB, cache, FUSE mountpoint, provedor de token e D-Bus `account_id`. | **PASS** |
| **`T-I04`** | Disco Info. | Médio | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/filesystem/src/mount.rs` — `0700` dirs, `0600` SQLite/config, `SessionACL::Owner` (zero `allow_other`). | **PASS** |
| **`T-I05`** | Disco Info. | Médio | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t32::t32_malware_flagged_download_requires_explicit_per_file_abuse_consent` — nunca configura automaticamente o `acknowledgeAbuse=true`. | **PASS** |
| **`T-D01`** | DoS | Crítico | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation`, `t54` — >50 / >20% disjuntor + padrão somente de lixeira (`trashed=true`). | **PASS** |
| **`T-D02`** | DoS | Alta | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t31::t31_protects_against_shortcut_cycles_dangling_targets_and_untrusted_filenames` — o `file_id` antepassado de acompanhamento quebra os ciclos de atalho/pasta. | **PASS** |
| **`T-D03`** | DoS | Alta | `t42::ts11_rate_limit_storm_429_403_503_recovers_without_loss`, `t42::ts11_daily_750gb_upload_quota_pauses_queue_without_retry_storm` — por conta `AdaptivePacer` backoff exponencial + jitter + pausa de 750 GB/dia. | **PASS** |
| **`T-D04`** | DoS | Alta | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t41::ts09`, `t61::ts09`, `t62::perf09` & `t62::ts09` — cache LRU limitada (`<= 105%`), `statvfs` `min_free_space_bytes`, LRU miniatura limitada, pausa graciosa `ENOSPC`. | **PASS** |
| **`T-D05`** | DoS | Médio | `t73::t73_conflict_preservation_and_ts14_multithreaded_concurrency`, `t74::ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts`, `t72::t72_workspace_stubs_zero_download_url_security_and_bounded_timeout` — trabalhadores do OS FUSE dissociados, tempo limite HTTP, recuperação gerenciada-root `ENOTCONN` `fusermount3 -uz`. | **PASS** |
| **`T-D06`** | DoS | Médio | `t32::t32_workspace_exports_fallback_html_rejection_bomb_cap_and_url_allowlist`, `crates/cli/src/desktop_cmd.rs` (`F-03`) — streaming `.part` exportação com tampa bomba `max_bytes` + HTML redirecionar rejeição + 64 KiB `.gdoc` stub lido tampa. | **PASS** |
| **`T-E01`** | Elev. Priv. | Alta | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening`, `cargo audit`, `cargo deny --locked check` — `Cargo.lock`, `0` CVEs, `ignore = []`, `openssl-sys` banido. | **PASS** |
| **`T-E02`** | Elev. Priv. | Médio | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening` — espaço de trabalho `[workspace.lints.rust] unsafe_code = "forbid"` + `#![forbid(unsafe_code)]` + 0 blocos `unsafe` no `crates/*/src/`. | **PASS** |
| **`T-E03`** | Elev. Priv. | Alta | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening`, `t81`, `t72` — HTTPS rigoroso Google allowlist rejeita metacaracteres shell/quote (`F-02`) + `open::that_detached` (zero `sh -c`). | **PASS** |

---

## 4. Inspeção de Endurecimento Binário ELF compilada

Inspeccionado no `target/release/{clonedrived,clonedrive-gui,clonedrive-cli}` construído no Fedora 45 (`rustc 1.99.1`) usando `file`, `readelf -h/-lW/-d`, `nm -D` e `strings`:

| Binário | Tamanho (desfiado) | PIE (`DYN` + `FLAGS_1: PIE`) | RELRO (`GNU_RELRO` + `BIND_NOW`) | NX (`GNU_STACK RW`) | `RPATH`/`RUNPATH` | Libras Compartilhadas Vinculadas (`NEEDED`) | Segredos OAuth incorporados |
|---|---|---|---|---|---|---|---|
| `clonedrived` | 32 MiB | **YES (PIE)** | **RELRO completo** | **YES (NX)** | **Nenhum** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **Nenhum** |
| `clonedrive-gui` | 20 MiB | **YES (PIE)** | **RELRO completo** | **YES (NX)** | **Nenhum** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **Nenhum** (apenas a dica estática de UI `"GOCSPX-..."`) |
| `clonedrive-cli` | 11 MiB | **YES (PIE)** | **RELRO completo** | **YES (NX)** | **Nenhum** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **Nenhum** |

---

## 5. Supply Chain Audit Resumo de Saída

- **`cargo audit`** (611 crates com versões fixadas, avisos DB 1,650 da RustSec): **0 vulnerabilidades**, 3 avisos transitivos não conservados permitidos (`zbus_names 4.3.5`, `zvariant 5.15.1`, `zvariant_derive 5.15.1`).
- **`cargo deny --locked check`**: **`advisories ok, bans ok, licenses ok, sources ok`**.
- **`cargo tree --locked -p clonedrive-desktop --depth 1`**: conexões `clonedrive-desktop` confirmadas **Apenas** `clonedrive-core` e `clonedrive-ipc` entre crates do workspace.
- **`cargo test -p clonedrive-security-audit`**: **10/10 Testes de auditoria STRIDE PASS**.
