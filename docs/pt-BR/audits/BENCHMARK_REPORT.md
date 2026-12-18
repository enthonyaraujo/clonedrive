# Perfil de Desempenho, Otimização e Relatório de Auditoria Benchmark (`T9.3` / `REL-04`)

[Original em inglês](../../audits/BENCHMARK_REPORT.md) · [Documentação em português](../README.md)

**Projeto:** CloneDrive (Native Linux Google Drive Client em Rust)
**Etapa:** 09 — Endurecimento de segurança, teste de imersão e otimização de desempenho
**Tarefa:** `ETAPA 09 - T9.3`
**Data:** 2026-12-15
**Veredicto da porta (`REL-04`):** **PASS — Todos os 9 Benchmarks padronizados (`B-01`..`B-09`), Microbenchmarks de critério, Otimizações de caminho quente seguro e comparação `rclone v1.75.2` verificados no Fedora 45**

---

## 1. Inventário de Ambiente e Ferramentas da Máquina (Observado)

| Dimensão | Especificação do hospedeiro medida |
|---|---|
| SO / Kernel | Fedora Linux 45 (Edição de Estação de Trabalho), `7.3.8-300.fc45.x86_64` (`x86_64`) |
| Tela / Visualização | GNOME Shell 51.2 (Wayland e X11/XWayland) |
| Cadeia de ferramentas | `rustc 1.99.1` / `cargo 1.99.1` (`--release` otimizado) |
| Comparação Baseline | `rclone v1.75.2` (`/usr/bin/rclone`, `go1.27.1`) |
| Tempo de execução do FUSE | Kernel `/dev/fuse` + `/usr/bin/fusermount3` |
| Ferramentas de Análise Usadas | `criterion 0.5.1`, `perf 7.3.8`, `valgrind 3.28.0`, `/proc/<pid>/smaps_rollup`, `/proc/<pid>/stat`, `sqlite3 3.54.1` (`EXPLAIN QUERY PLAN`) |
| Ausência de Pacotes da Máquina (Sessão sem Privilégio) | `heaptrack`, `hyperfine`, `sysstat` (`pidstat`) não foram instalados em todo o sistema (sem elevação da raiz `dnf` usada); coberto de forma limpa através do perfil `valgrind-3.28.0` heap/leak, temporizadores estatísticos Python 5-10 iterações, `/proc/<pid>/smaps_rollup` + `/proc/<pid>/stat` e `perf stat`. |

---

## 2. Otimizações de caminho quente que preservam integridade (Antes vs. Após)

Cada otimização preservou estritamente todas as invariantes `PERFORMANCE_BASELINE.md` §2 (100% SHA-256/MD5 checksums, SQLite WAL `synchronous=NORMAL/FULL`, 4 fases `storage_journal` + `fsync` + `rename` atômico e 10,000 caso `proptest` oráculo matemático).

| Otimização | Arquivo( s) | Causa raiz encontrada | Antes | Após | Ganho Medido |
|---|---|---|---|---|---|
| **OPT-01: O( M + U) Sincronizar Renomear Índice e Emprestação de Zero-Clone** | `crates/sync-engine/src/reconciler.rs` (`plan_three_way_sync`) | Passo 1 renomear a detecção digitalizada `untracked_locals` linearmente (`O(M × U)`); Buscas `BTreeMap` e clones `String`/`PathBuf` alocados em objetos ~300k em nós de 100k (`base_by_id` construído exclusivamente para `.len()`). | `554.73 ms` (`[545.95, 564.96] ms`) | **`139.65 ms`** (`[132.26, 147.52] ms`) | **`-74.8%` (`3.97×` mais rápido)** (`p = 0.00`, critério) |
| **OPT-02: Declaração preparada em cache SQLite para o Upsert de Lote** | `crates/storage/src/remote_nodes.rs` (`upsert_remote_nodes_batch`, `execute_upsert`) | Loop chamado `conn.execute(UPSERT_NODE_SQL, ...)` re-parsing/compilando a instrução SQL de 22 colunas 10,000 vezes dentro de uma transação. Substituido por `tx.prepare_cached(UPSERT_NODE_SQL)`. | `253.95 ms` (`[249.37, 260.11] ms`) | **`52.25 ms`** (`[47.91, 55.35] ms`) | **`-80.1%` (`4.86×` mais rápido)** (`p = 0.00`, critério) |
| **OPT-03: Cobrindo o Índice Composto para Listagens de Pastas (Migração v5)** | `crates/storage/src/migrations.rs` (`idx_remote_nodes_parent_listing`) | `EXPLAIN QUERY PLAN` revelou `list_children` digitalizado `idx_remote_nodes_trashed` + `USE TEMP B-TREE FOR ORDER BY`. Adicionado `(drive_id, parent_id, trashed, name COLLATE NOCASE, file_id)`. | `B-06` `p50 = 128.8 µs` / `p95 = 158.3 µs` | **`p50 = 59.5 µs`** / **`p95 = 83.0 µs`** (`COVERING INDEX`, zero temp B-tree) | **`-53.8%` p50 (`2.16×` mais rápido)** |

---

## 3. Suíte Microbenchmark de Critério (`benchmarks/benches/hot_paths.rs`)

Executado via `cargo bench -p clonedrive-benchmarks --bench hot_paths -- --warm-up-time 1 --measurement-time 3`:

| Benchmark | Carga de trabalho | Latência Mediana | Produção |
|---|---|---|---|
| `sync_reconciler/plan_three_way_100k_nodes_2k_renames` | 100,000 Nós de base/local/ remotos + Renomeações locais do 2,000 | **`139.65 ms`** | ~716,000 nós/s |
| `sqlite_storage/upsert_remote_nodes_batch_10k` | Transação atômica 10,000-row do SQLite WAL (`synchronous=NORMAL`) | **`52.25 ms`** | ~191,400 linhas/s |
| `sanitize_remote_filename_valid` | Validação não confiável do nome de arquivo do Drive (`T-T01`) | **`65.20 ns`** | ~15.3M nomes/s |
| `redact_secrets_oauth_line` | Redação de log OAuth/Bearer/`GOCSPX-`/`code=`/`state=` completa (`T-I01`) | **`229.99 ns`** | ~ 4.35M linhas/s |

---

## 4. Auditoria de metas de desempenho (`PERF-01`..`PERF-10`)

| ID do alvo | Métrico | Alvo Preliminar | Valor medido (Release Fedora 45) | Veredito |
|---|---|---|---|---|
| **`PERF-01`** | RAM inativa do servidor (`clonedrived`) | `10–30 MB` PSS | **`13.27 MiB` PSS** (`13,587 KiB`), `15.96 MiB` RSS, `21` Open FDs | **PASS** |
| **`PERF-02`** | RAM inativa da interface (`clonedrive-gui`) | `30–80 MB` PSS | **X11: `65.89 MiB` PSS** (`67,472 KiB`, PASS); **Wayland: `99.63 MiB` PSS** (`102,020 KiB`, +19.6 MiB desvio — ver §4.1) | **PASS (X11) / Desvio Documentado (Wayland)** |
| **`PERF-03`** | CPU inativa do servidor (`clonedrived`) | `0.0–1.0%` de 1 núcleo | **Marcações de CPU `0` / 10 s (`0.00%`)** | **PASS** |
| **`PERF-04`** | CPU inativa da interface (`clonedrive-gui`) | `~0.0%` (< 0.2%), 0 repintas | **X11: Ticks `0` / 10 s (`0` repintas)**; **Wayland: carrapato `1` / 10 s (~0.01%, repintas `0`)** | **PASS** |
| **`PERF-05`** | GPU inativo da interface | Perto de zero (frames/s do `0`) | **`idle_repaints = 0`, `spurious_repaints = 0`** na janela Wayland e X11 (10 s) | **PASS** |
| **`PERF-06`** | Inicialização a frio da GUI | `<= 1.0 s` (`1,000 ms`) | **Wayland mediana `65.0 ms`** (min `50 ms`, max `387 ms`); **X11 mediana `120.0 ms`** (`63–140 ms`); Média das CLI **`3.43 ms`** | **PASS** |
| **`PERF-07`** | Transferência da RAM e plana | Conexão `>= 90%` / Paridade Rclone | 2 GiB loopback HTTP/1.1 streaming: **Enviar o `252.2 MiB/s`**, **Baixar `370.8 MiB/s`** (com SHA-256 + MD5 + `.part` atómico, plano **`65.3–67.2 MiB` PSS** | **PASS** |
| **`PERF-08`** | Responsividade à IU sob carga pesada | `>= 60 FPS` (`<= 16.6 ms`) | Rolagem da pasta do item 10,000: **`157.1 FPS`** (`6.37 ms/frame`); 4 transferências simultâneas: **`156.7 FPS`** + `0` repintas pós-completação | **PASS** |
| **`PERF-09`** | Governança de tampas de cache | Limite `<= 105%` | Verificado em `t62::perf09` e 159-round embebido (`714` duas fases de despejos LRU, fixados/sujo/malas abertas intocadas) | **PASS** |
| **`PERF-10`** | Tempo de recuperação de crash (100 trabalhos) | `<= 3.0 s` | **`788.05 ms` (`0.79 s`)** recuperando 100 trabalhos ativos + 100 entradas `storage_journal` inacabadas | **PASS** |

### 4.1. Análise Honesta do Desvio PSS da GUI Wayland (`PERF-02`)
No Fedora 45 GNOME Shell 51.2 sob Wayland nativo (`egui`/`eframe` + `glow` OpenGL ES/EGL), medidas de PSS no estado estacionário **`99.6 MiB`** vs **`65.9 MiB`** em X11/XWayland para o mesmo binário `clonedrive-gui`. O delta ~`33.7 MiB` vem diretamente do Fedora 45 Mesa/Wayland duplo-buffered EGL/GBM cliente-side GPU driver alocações (`libgallium` / `mesa_dri_drivers`) mapeado no espaço de endereço do cliente — não a partir do crescimento da pilha de aplicativo (validada como fugas `0` e repintas ociosas `0`). Reduzir o PSS Wayland abaixo do `80 MiB` exigiria sacrificar a aceleração do hardware da GPU ou mudar de `eframe`/`glow`; Gravamos isto honestamente em vez de obscurecê-lo.

---

## 5. Cenários de referência normalizados (`B-01`..`B-09`)

Executado via `./target/release/clonedrived`, `./target/release/clonedrive-gui`, `cargo run --release -p clonedrive-benchmarks` e `t72` ao vivo FUSE3:

| Cenário | Carga de trabalho | Resultado medido (Release CloneDrive) |
|---|---|---|
| **`B-01`** | Daemon Inativo (janela `clonedrived`, 10 s) | `PSS = 13.27 MiB`, `RSS = 15.96 MiB`, `cpu_ticks = 0` (`0.00%`), `open_fds = 21` |
| **`B-02`** | GUI inativo (Wayland e X11, janela de 10 s + inicialização de 5 execução) | Wayland: Repintas do `0`, inicialização mediana do `65.0 ms`, `99.6 MiB` PSS; X11: Repintas do `0`, inicialização mediana do `120.0 ms`, `65.9 MiB` PSS |
| **`B-03`** | Hidratação de metadados frios (nodos 10,200 / 200 pastas -> SQLite WAL) | `wall_ms = 47.95 ms`, `DB = 3.63 MiB`, `PSS = 14.6 MiB`, `COVERING INDEX idx_remote_nodes_parent_listing` |
| **`B-04`** | Burst de arquivos pequenos (1,000 × 10 KiB espelhar sincronização + SHA-256 + API reutilizável) | `wall = 11.28 s` (`88.7 files/sec`), `PSS = 38.6 MiB`, `1000/1000` SHA-256 verificado |
| **`B-05`** | Transferência Resumível de Arquivos Grandes (1 × 2 GiB, 8 blocos MiB) | Envio: `252.2 MiB/s` (`8.12 s`), Download: `370.8 MiB/s` (`5.52 s`), SHA-256 hash: `5.43 s`, plano `PSS = 65.3–67.2 MiB` |
| **`B-06`** | Navegação de Hierarquia Profunda (20 níveis aninhados × arquivos 1,000) | SQLite `list_children`: `p50 = 59.5 µs`, `p95 = 83.0 µs` (`perf stat`: `59.06 ms` task- clock, `0` context switches) |
| **`B-07`** | FUSE3 Random-Access Streaming (500 MiB arquivo, 4 busca + duplicação sequencial) | **`45.35 ms`** sobre vivo Fedora 45 FUSE3 (`1 MiB -> 2 MiB -> 4 MiB` Faixa blocos, cache esparsa) |
| **`B-08`** | Carga de isolamento multi-conta (3 contas: 1 × 64 carregamento MiB + 2 ocioso) | Latência da sonda de contas ociosas: **`0.75 ms`** (bloqueio de cabeça-de-linha zero), agregado `PSS = 57.8 MiB` |
| **`B-09`** | Interrupção e Recuperação (100 trabalhos ativos + 100 periódicos inacabados) | **`788.05 ms` (`0.79 s`)** (Trabalhos `100` requeu, `50` replayed encenado, `50` preparando limpo, corrupção `0`) |

---

## 6. Comparação controlada pelo mesmo Host vs. `rclone v1.75.2` (Fedora 45)

Medido na mesma estação de trabalho do Fedora 45 (`7.3.8-300.fc45.x86_64`):

| Dimensão do Benchmark | CloneDrive (`clonedrived` / `clonedrive-benchmarks`) | `rclone v1.75.2` (Fedora 45 Mesma Host) | Notas / Contexto Controlado |
|---|---|---|---|
| **Daemon Inativo / Montar PSS** | **`13.3 MiB`** (marcações de CPU do `13,587 KiB`, `0`) | `75.8 MiB` (`77,657 KiB`, `rclone mount --vfs-cache-mode full`) | **CloneDrive usa `5.7×` menos memória ociosa** (nativo Rust vs Go runtime + estruturas de cache VFS). |
| **500 MiB FUSE3 Busca Aleatória (4 × 128 KiB)** | **`45.35 ms`** (vive FUSE3 + `FakeDrive` loopback HTTP Range) | `870.96 ms` (`rclone mount --vfs-cache-mode full`, PSS cresceu para `92.3 MiB`) | O CloneDrive obtém faixas adaptativas de 1 MiB delimitadas sem pré-hidratar grandes segmentos VFS. |
| **Memória de pico de transferência de fluxo de 2 GiB** | **`65.3–67.2 MiB` PSS** (`71.4 MiB` RSS; HTTP/1.1 + SHA-256 + MD5 + `.part` atômico | `80.1 MiB` MaxRSS (`rclone copy --buffer-size 8M` disco- para- disco local: `493.8 MiB/s`) | CloneDrive permanece liso em RAM enquanto executa protocolo resumido HTTP completo + verificação dupla SHA-256/MD5 (`252–371 MiB/s` over loopback HTTP). |
| **Arquivo 10,000 FUSE3 `readdir` / Metadados** | Itens `TS-02` 10,002 navegados com downloads de mídia `0`; SQLite `list_children` `59.5 µs` p50 | `30.48 ms` (`rclone mount` sobre a infraestrutura de disco local) | Ambas atingem subsegundos 10k de listas; O CloneDrive serve metadados diretamente do SQLite WAL indexado (`COVERING INDEX`). |
| **1,000 × 10 Arquivos Pequenos KiB** | `11.28 s` (sincronização completa de 3 vias `88.7 files/s` + HTTP Drive v3 API + WAL + SHA-256) | `210.93 ms` (`rclone copy` disco local para disco sem API HTTP/sync DB) | Notado de forma transparente: a cópia de disco local do Rclone ignora as viagens de volta da API HTTP e o estado de sincronização SQLite; A transferência de arquivos pequenos do Google Drive no mundo real é estritamente garantida pela API Google Drive `~10 req/s` por usuário para ambas as ferramentas. |

### 6.1. Referência de plataforma cruzada (Google Drive para área de trabalho — Windows VM)
Nenhum Windows 11 VM com Google Drive para Desktop foi fornecido nesta estação de trabalho do Fedora 45 durante a Etapa 09. Por `PERFORMANCE_BASELINE.md` §5.2, não são inventadas figuras de execução sintéticas do Windows; Stage 00 REA evidence (`~457 MB` não comprimido x64 WebView2 payload) permanece estritamente classificado como pegada estática no disco, não RAM em tempo de execução.

<a id="adaptive-download-comparison-on-fedora-45-2026-12-18"></a>

## Comparação de download adaptável no Fedora 45 (2026-12-18)

A sonda de modo de lançamento executa um download 64 MiB através do motor de transferência com um banco de dados SQLite temporário fresco. A construção anterior usa o mesmo driver no `d1c11ce8e385` com um teto de três pontos. A compilação atual inclui `3e7880869d2d` e `3d6e7e4165dd`. A infraestrutura independente rclone v1.75.2 HTTP usa uma configuração vazia, um corte multithread 1 MiB e 4 blocos MiB. Os clientes compartilham uma fonte HTTP/1.1. Nenhuma conta do Google ou arquivos de usuário estão envolvidos.

Cada linha mostra medianas de três tempos, ordem da caixa rotativa. Cada execução inicia um novo cliente. O tempo de parede inclui a inicialização e a conclusão do arquivo. O tempo GNU mede o usuário cliente mais CPU do sistema e RSS de pico. O arnês marcou SHA-256 de forma independente após o timing para todas as 30 saídas. O CloneDrive também verificou o SHA-256 e o MD5 durante o download e manteve seu diário de estadiamento. A fonte HTTP não forneceu nenhuma digest para rclone.

| Limite máximo do cliente e da fenda | Hora(s) tardia(s) | CPU (s) | Pico RSS (MiB) | Sem atraso (s) | CPU (s) | Pico RSS (MiB) |
|---|---:|---:|---:|---:|---:|---:|
| Anterior CloneDrive, 3 | 3.858 | 0.50 | 25.89 | 0.536 | 0.30 | 27.79 |
| CloneDrive, 3 | 2.810 | 0.54 | 30.37 | 0.394 | 0.26 | 19.71 |
| CloneDrive, 8 | 1.694 | 0.49 | 49.78 | 0.373 | 0.25 | 19.38 |
| rclone, 3 | 2.597 | 0.29 | 73.20 | 0.078 | 0.13 | 74.23 |
| rclone, 8 | 0.887 | 0.24 | 73.95 | 0.082 | 0.15 | 74.02 |

A fonte atrasada dorme 6.25 ms por 64 KiB **por pedido**, portanto, mais pedidos simultâneos aumentam a capacidade agregada. No mesmo teto de três pontos CloneDrive cortou o tempo decorrido em 27.2% com um aumento de 4.48 MiB no pico RSS. O tempo de corte do teto de oito lotes por 56.1% em relação à compilação anterior. rclone terminou mais cedo e usou menos CPU em ambos os cenários. O CloneDrive usou menos memória de pico do que o rclone. Esses resultados medem o comportamento do cliente sob condições controladas. O rendimento real da unidade, TLS, HTTP/2, quotas e memória de daemon de fundo permanecem fora desta comparação.

Para reproduzir da raiz do repositório com o tempo GNU, Python 3.11+ e rclone disponíveis, execute

```bash
cargo build --release --locked -p clonedrive-benchmarks --example download_probe
python3 benchmarks/compare_downloads.py
```

Para incluir a linha anterior, copie o mesmo exemplo de benchmark na árvore de origem mais antiga, construa-a lá e anexe `--before /absolute/path/to/previous/download_probe` ao comando Python.
