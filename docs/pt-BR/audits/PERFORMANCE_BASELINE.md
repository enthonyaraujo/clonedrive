# Base de Performance, Alvos e Protocolo de Benchmarking

[Original em inglês](../../audits/PERFORMANCE_BASELINE.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Situação:** Protocolo de Pré-Implementação (Nenhum Benchmark de Aplicativo Executado Ainda)

> **Aviso de integridade:** Porque a Fase 00 precede a implementação do produto, **nenhuma métrica de execução de aplicativos foi medida ainda**. Todos os números da Seção 3 são **alvos de engenharia preliminares (hipóteses)** A ser validados, refinados ou contestados experimentalmente a partir da Fase 01 e auditados formalmente na Fase 09. Não foram inventados resultados de referência.

---

## 1. Hardware de referência e ambiente operacional (mensurado localmente)

Todas as medições de base do Fedora e os testes de regressão registrarão características exatas do hospedeiro. Estação de trabalho de referência observada no 2026-12-08:

| Dimensão | Especificação do hospedeiro medida |
|---|---|
| Distribuição | Fedora Linux 45 (Edição de Estação de Trabalho) |
| Kernel | `7.3.7-300.fc45.x86_64` (`x86_64`) |
| Tela e Visualização | GNOME Shell 51.1 em Wayland (`XDG_SESSION_TYPE=wayland`) |
| CPU | 13a Gen Intel Core i5-13420H (12 CPUs lógicas) |
| Memória | 15 GiB RAM + 23 GiB Swap |
| Armazenamento | Btrfs no NVMe criptografado por LUKS (`/home`) |
| Cadeia de Ferramentas Rust | `rustc 1.99.1` / `cargo 1.99.1` |
| Ferramenta de Comparação de Baseline | `rclone v1.75.2` (`/usr/bin/rclone`) |
| Tempo de execução do FUSE | Kernel `/dev/fuse` + `/usr/bin/fusermount3` |

### 1.1. Auditoria de Profiling Tooling Readiness (Observado)

| Ferramenta | Objetivo | Estado da máquina (2026-12-08) | Ação Necessária |
|---|---|---|---|
| `perf` | Flamegraphs de CPU, syscall e contextual-switch perfil | **Instalado** (`/usr/bin/perf`) | Prontos |
| `valgrind` | Vazamento de memória / Perfil de heap massif | **Instalado** (`/usr/bin/valgrind`) | Prontos |
| `sqlite3` | Plano de consulta (`EXPLAIN QUERY PLAN`), inspecção WAL | **Instalado** (`/usr/bin/sqlite3`) | Prontos |
| `systemd-analyze` | Contabilidade de e recursos de inicialização de serviço | **Instalado** (`/usr/bin/systemd-analyze`) | Prontos |
| `heaptrack` | Alocação de baixo custo e atribuição de pico RSS | **Faltando** | Instalar via `dnf install heaptrack` antes da Etapa 09 |
| `hyperfine` | Avaliação estatística CLI/GUI a frio | **Faltando** | Instalar através do `dnf install hyperfine` ou `cargo install hyperfine` |
| `pidstat` (`sysstat`) | Por-processo CPU, RSS, disco E/S série de tempo | **Faltando** | Instalar via `dnf install sysstat` |
| `Criterion` (`criterion.rs`) | Marcas de microbancos (reconciliador, blusker, SQLite, higienizador) | **Dependência de dev do Cargo** | Adicionar ao espaço de trabalho na Etapa 01 |

---

## 2. Invariantes Integridade-sobre-Performance (Não-Negociável)

Otimizações de desempenho NUNCA devem violar as seguintes invariantes de segurança de dados:

1. **Nunca pule a verificação da soma de verificação** em arquivos binários carregados ou baixados para salvar CPU.
2. **Nunca desactivar a durabilidade do SQLite** (O `PRAGMA synchronous = OFF` é proibido; Modo WAL com `synchronous = NORMAL` ou `FULL` em commits de intenção crítica é obrigatório).
3. **Nunca marque uma gravação ou transferência local** antes de `fsync` + `rename` atômico no lugar.
4. **Nunca confie apenas no arquivo `mtime`** para ignorar a detecção de conflitos quando o tamanho, o inode ou o `headRevisionId` divergem.
5. **Nunca crie tarefas de trabalho sem limite ou buffer de arquivos grandes inteiros em RAM** — Todas as transferências devem ser transmitidas em blocos fixos e delimitados (por exemplo, 8 buffers de upload MiB, 256 buffers KiB–4 MiB de streaming I/O).

---

## 3. Objetivos de Desempenho Preliminares (Hipóteses a Validar)

| ID | Métrico | Alvo Preliminar | Método de medição exato | Fase de Validação |
|---|---|---|---|---|
| `PERF-01` | **RAM do servidor (idle, 1 conta, 10k arquivos indexados)** | `10–30 MB` PSS / RSS | `/proc/<pid>/smaps_rollup` (`Pss:` e `Rss:`) após 5 minutos de pós-sincronização ociosa | Etapa 05, 09 |
| `PERF-02` | **RAM GUI (abrir, inativo, navegando na pasta de 1k)** | `30–80 MB` PSS / RSS | `/proc/<pid>/smaps_rollup` (incluindo buffers Wayland/Vulkan ou GL) | Etapa 03, 09 |
| `PERF-03` | **CPU do servidor (idle)** | `0.0–1.0%` de 1 núcleo | `pidstat -p <pid> 1 300` (média de rolamentos de 5 minutos) | Etapa 05, 09 |
| `PERF-04` | **CPU da interface gráfica (idle, janela visível)** | `~0.0%` (<0.2%) | `pidstat` + `egui` contador de quadro-repinta provando zero repintas espúrias | Fase 01, 03, 09 |
| `PERF-05` | **GPU GUI (idle)** | Perto de zero (0 frames/seg submetidos) | Compositor de Wayland / telemetria de repintação `egui` confirmando sono reativo | Fase 01, 03, 09 |
| `PERF-06` | **Tempo de inicialização a frio da GUI** | `<= 1.0 s` para o primeiro quadro interativo | `hyperfine` + `tracing` timestamp de `main()` para a primeira tinta `eframe::App::update` | Fase 01, 03, 09 |
| `PERF-07` | **Transferência de Produção Overhead** | `>= 90%` de velocidade de conexão `curl`/`rclone` bruta (dentro dos limites da API) | Controlado 1 GiB single-file upload/download timing e utilização de CPU | Fase 04, 09 |
| `PERF-08` | **Responsividade à interface sob sincronização pesada** | `>= 60 FPS` (<=16.6 ms frame time) | Histograma de tempo-quadro `egui` (p50/p95/p99) durante 4 transferências simultâneas | Etapa 03, 04, 09 |
| `PERF-09` | **Governança da Pegada de Cache** | Capa dura dentro do `<= 105%` do limite configurado pelo usuário | Teste de imersão de despejo, verificando bolhas não afixadas nunca exceder o teto configurado | Etapa 06, 09 |
| `PERF-10` | **Tempo de Recuperação do Crash (100 trabalhos em fila)** | `<= 3.0 s` do servidor reiniciar para a retomada da fila | Temporização automática `SIGKILL` + `recover_storage_state()` em parede-relógio | Fase 04-06, 09 |

---

## 4. Cenários de Benchmark padronizados

Cada benchmark DEVE ser executado com um gerador de dataset sintético fixo (`scripts/bench-gen.rs` ou assistente Python no `benchmarks/`), configuração fixa, corridas frias vs. quentes (mínimo 5 iterações quando aplicável), e registros brutos capturados sob `benchmarks/results/` (gitignored except cured audit summits).

| ID do cenário | Descrição da carga de trabalho | Métricas Primárias Gravadas |
|---|---|---|
| **B-01: Daemon Inativo** | 1 conta, arquivos indexados 10,000, FUSE montado, zero atividade do sistema de arquivos por 5 min | RSS, PSS, CPU%, wakeups/sec (`perf stat`), FDs abertos |
| **B-02: Interface gráfica inativa** | GUI aberto para "My Drive" (itens 1,000), intocado por 2 min em Wayland e X11 | RSS, PSS, CPU%, contagem de repintas (deve ser igual a 0 após a liquidação inicial) |
| **B-03: Hidratação de metadados frios** | Obtenção de catálogo completo inicial de arquivos 10,000 em 200 pastas no SQLite | Tempo de parede, chamadas API, RSS pico, SQLite tamanho DB no disco |
| **B-04: Explosão de arquivos pequenos** | Criar e sincronizar arquivos 1,000 × 10 KiB numa pasta espelhada | Tempo de parede, eficiência de chamada de API, RSS pico, CPU%, contagem de erro / tentativa |
| **B-05: Transferência Resumível de Grande Arquivo** | Carregar e baixar 1 × 2 arquivo binário GiB incompressível (8 blocos MiB) | Produção (MB/s), pico RSS (deve permanecer plana, não proporcional ao tamanho do arquivo!), tempo de verificação SHA-256 |
| **B-06: Navegação de Hierarquia Profunda** | 20 níveis de diretório aninhados × 1,000 arquivos navegados via FUSE e GUI | FUSE `lookup`/`readdir` p50/p95 latência, SQLite tempo de consulta |
| **B-07: FUSE Random-Access Streaming** | Sequencial + aleatório 4 KiB / 128 KiB lê em um arquivo de mídia 500 MiB sobre FUSE | Tempo-para-primeiro-byte, procura latência, uso esparso de disco de cache, eficiência HTTP Range |
| **B-08: Carga de isolamento multi-conta** | 3 contas ativas simultaneamente (1 transferência pesada, 2 ociosas) | RSS/PSS agregado, bloqueio de linha zero entre contas |
| **B-09: Interrupção e Recuperação** | Daemon `SIGKILL` a 50% do envio de 2 GiB + 200 pendentes operações de sincronização de pequenos arquivos | Tempo de recuperação, bytes re-transmitido (deve retomar do último bloco 8 MiB), zero arquivos corrompidos |

---

## 5. Protocolo de Benchmark Comparativo (Rclone e Google Drive para área de trabalho)

### 5.1. Comparação Rclone (Mesma Host, Comparação Linux Controlada)
Como o `rclone v1.75.2` é executado nativamente na mesma estação de trabalho do Fedora 45, comparações diretas de maçãs para maçãs são factíveis para:
- `rclone mount --vfs-cache-mode full` vs. nosso daemon FUSE3 (idle RSS/PSS, diretório frio listando latência, mídia 500 MiB procuram latência, tempo de sincronização de gravação).
- `rclone copy` / `rclone bisync` vs. nosso motor de transferência / sincronização (1,000 pequenos arquivos, 2 arquivo único GiB, RSS pico, tempo de CPU).
- Ambas as ferramentas DEVE usar tamanhos de pedaços equivalentes (8 MiB), tampas de concorrência equivalentes, contas de teste/pastas sintéticas idênticas e corridas separadas espaçadas para evitar estrangulamento de quotas compartilhadas.

### 5.2. Google Drive para comparação de área de trabalho (apenas referência de Cross-OS)
Como o Google Drive para Desktop não existe no Linux, qualquer comparação DEVE ser executada dentro de uma VM controlada do Windows 11 com documentação explícita de variáveis ambientais não equivalentes:
- Windows NTFS + Dokan/CFAPI vs. Linux Btrfs + FUSE3.
- Windows WebView2 UI stack (`~457 MB` não comprimido on-disk x64 conteúdo observada estaticamente no `GoogleDriveSetup.exe` v134.0.1.0 — **nota: tamanho do instalador e presença do WebView2 NÃO estabelecem o uso de RAM/CPU em tempo de execução, que permanece sem observação até ser medido em uma VM ao vivo**) vs. nativo Rust `egui`/`eframe`.
- virtualização VM sobrecarga no disco E/S e contabilidade de memória.
- Os resultados das execuções da VM do Windows serão reportados em uma seção separada de "Cross-Platform Behavioral Reference" e NUNCA serão apresentados como benchmarks Linux com variáveis únicas controladas.

---

## 6. Monitores contínuos de desempenho (Critérios do CI e das etapas)

1. **Suite de Marcas Microbench (`Criterion`):** Adicionado no Etapa 01/05 para caminhos quentes (3-way sync reconciliar diff em nós 100k, sanitizer caminho, SQLite upsert lote, bloco anel-buffer).
2. **Verificação do fumo do orçamento da memória:** Cada release candidate executa uma verificação de memória ociosa programada medindo o daemon `Pss` e GUI `Pss`, sinalizando regressões >15% em relação aos marcos anteriores.
3. **Auditoria de IU reativa:** Debug build instrumentation registra qualquer repintação de quadro que ocorra sem um evento de entrada do usuário ou mudança explícita do estado do D-Bus, capturando regressões de repintação contínua acidentais imediatamente.
