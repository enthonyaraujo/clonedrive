# Roteiro de Execução — Etapas 00 a 10

[Original em inglês](../ROADMAP.md) · [Documentação em português](README.md)

**Projeto:** Cliente Google Drive nativo do Linux em Rust
**Data:** 2026-12-08
**Método:** Entrega incremental, com data de entrega. Cada etapa requer todos os 10 itens de governança (Objetivos, Requisitos, Arquitetura, Dependências, Riscos, Critérios de Aceitação, Testes, Evidência de Validação, Itens Abertos, Documentação) antes de avançar.

---

## Etapa 00 — Pesquisa e Planejamento (Refinado — Aguardando a saída final)

1. **Objetivos:** Pesquisa técnica completa, auditoria de viabilidade da API do Google, matriz de paridade funcional, matriz de rastreabilidade, arquitetura de software, validação de stack de tecnologia, modelo de ameaça STRIDE, protocolo de desempenho, estratégia de teste, roteiro e organização Trello placa.
2. **Requisitos:** Código de produto zero escrito; separação estrita de fatos comprovados, inferências, hipóteses e limitações; Inspecção autorizada apenas para leitura do `GoogleDriveSetup.exe`; Não foram feitas medições; Fluxo de trabalho Trello integrado em `AGENTS.md` e `HANDOFF.md`.
3. **Arquitetura:** Área de trabalho Cargo refinada com 11 grades (`core`, `ipc`, `storage`, `auth`, `drive-api`, `transfer-engine`, `sync-engine`, `filesystem`, `daemon`, `desktop`, `cli`).
4. **Dependências:** Apenas ferramentas de pesquisa e governança (`rea` MCP, local `rclone v1.75.2`, Fedora 45 utilitários, Trello MCP).
5. **Riscos:** OAuth verificação de escopo restrito e classificação CASA indeterminada para credenciais empacotadas; falta de webhooks sem servidor; Janela não atômica `headRevisionId` TOCTOU; Limites de conversão do servidor `exportLinks`; Incompatibilidade da caixa de areia Flatpak FUSE; diretório pai git repo hazard.
6. **Critérios de aceitação:** Todos os produtos do Stage 00 são refinados, cross-consistentes, mapeados no `docs/audits/TRACEABILITY_MATRIX.md`, organizados em Trello (`T0.1`–`T10.3`) e aprovados pelo mantenedor.
7. **Estratégia de teste:** Auditoria programática da contagem de paridade/rastreabilidade e integridade do documento de referência cruzada.
8. **Prova de validação:** IDs de evidência REA (`ev_67867b30...`, `ev_1b50a2e9...`, `ev_40b6b7b1...`, `ev_983d8b65...`, `ev_7698b067...`, `ev_488ad90c...`), observações locais do Fedora 45 / `rclone v1.75.2`, contagens de paridade de capacidade 66 e placa Trello `https://trello.com/b/sF4gup9J/google-drive-linux`.
9. **Abrir itens:** Manutenção final de assinatura no Stage 00 refinamentos e organização Trello; Decisão sobre os nomes oficiais do projeto/binário e a licença SPDX de código aberto antes do início da Fase 01.
10. **Documentação:** Todas as entregas de 10 estágios 00 + `docs/audits/TRACEABILITY_MATRIX.md` + `HANDOFF.md`.
- **Tarefas Trello:** `T0.1`, `T0.2`, `T0.3`.

---

## Fase 01 — Projeto de Fundação e Sistema de Design

1. **Objetivos:** Inicialize o repositório de Git dedicado dentro do espaço de trabalho (preservando `GoogleDriveSetup.exe` fora do git via `.gitignore`), scaffold o espaço de trabalho Cargo de 11 grades, a camada de configuração/XDG, o registro estruturado redigido, o pipeline CI e o shell inicial do `egui` Design System.
2. **Requisitos:** Espaço de trabalho limpo construído no Fedora 45; Advertências de zero; Filtro de reprodução secreta `tracing`; `desktop` lançamento a frio `< 1s` com CPU/GPU reativa 0% ocioso; Tema Light/Dark/Auto + EN/PT-BR i18n andaimes; `daemon` <-> `desktop`/`cli` hello-world sobre D-Bus.
3. **Arquitetura / Crates:** `core`, `ipc`, `storage` (arnês de migração), `daemon`, `desktop`, `cli`.
4. **Dependências:** `tokio`, `zbus`, `serde`, `toml`, `directories`, `tracing`, `tracing-subscriber`, `thiserror`, `anyhow`, `clap`, `egui`, `eframe`, `rusqlite`.
5. **Riscos:** `eframe` + `accesskit` ocioso / rolagem CPU sobrecarga em GNOME 51.1 Wayland; Alinhamento MSRV através de caixas.
6. **Critérios de aceitação:** `cargo fmt`, `clippy -D warnings`, `test`, `deny`, `audit` verde em IC; D-Bus ping funciona entre `daemon`, `desktop` e `cli`; contador de repintas GUI inativos == 0; Galeria de componentes do sistema de design renderiza de forma limpa em Wayland e X11.
7. **Estratégia de teste:** Testes unitários para config/XDG/redaction/i18n; Teste de fumo D-Bus; Auditoria Wayland ocioso repintar.
8. **Prova de validação:** Registro de execução CI, medição de latência de inicialização, contagem de repintura ociosa e leitura RSS no Fedora 45.
9. **Abrir itens:** Confirmar o nome da caixa final/binário e a escolha da licença SPDX.
10. **Documentação:** `README.md`, `CONTRIBUTING.md`, `docs/architecture/DESIGN_SYSTEM.md`, `CHANGELOG.md`.

---

## Etapa 02 — Autenticação e Isolamento de Conta Multi- Conta

1. **Objetivos:** Implemente o acesso seguro do navegador OAuth 2.0 + PKCE, o assistente de credencial pessoal / modo de teste e BYOC, atualização automática do token, revogação/logout, armazenamento Secret Service (`oo7`) e isolamento restrito multi-conta.
2. **Requisitos:** Ouvinte de uso único Loopback `127.0.0.1`; Validação do PKCE S256 e `state`; zero tokens de texto simples no disco; bloqueio de atualização serializado por conta; criação de diretórios DB/cache por conta (`0700`); Mensagem UX explícita para modo de teste 7 dias de expiração do token de atualização.
3. **Arquitetura / Crates:** `auth`, `storage`, `ipc`, `daemon`, `desktop` (visão de contas), `cli` (`auth login/logout/list`).
4. **Dependências:** `oo7`, `secrecy`, `zeroize`, `sha2`, `rand`, `base64`, `reqwest` (`rustls`), `open`.
5. **Riscos:** Secret Service bloqueado/ausente em WMs mínimos; Modo de teste expiração do token de atualização de 7 dias (claramente documentado no guia pessoal/BYOC).
6. **Critérios de aceitação:** Login/refresh/logout verificado de ponta a ponta contra o verdadeiro Google OAuth (conta de teste isolada no modo pessoal/ensaio) e simular servidor OAuth; strings de token zero verificados em logs `TRACE`; 2+ contas simultâneas isoladas de forma limpa.
7. **Estratégia de teste:** Testes unitários para PKCE/estado/redação; testes do servidor OAuth simulado (`401`, `invalid_grant`, corrida de atualização simultânea); Teste de fumo vivo com conta de teste.
8. **Prova de validação:** Relatório de teste automatizado + auditoria de grep log comprovando vazamento secreto zero + inspeção do Fedora GNOME Keyring `secret-tool`.
9. **Abrir itens:** Documente passo-a-passo Modo pessoal e guia BYOC do Console do Google Cloud para usuários.
10. **Documentação:** `docs/security/OAUTH_BYOC_GUIDE.md`, atualizado `CHANGELOG.md`.
- **Tarefas Trello:** `T2.1`, `T2.2`, `T2.3`.

---

## Fase 03 — Cloud File Manager e Drive API v3 Cliente

1. **Objetivos:** Crie o cliente `drive-api` digitado e o gerenciador de arquivos em nuvem completa através do daemon, GUI e CLI.
2. **Requisitos:** Navegue no My Drive, Compartilhado comigo, Unidades Compartilhadas, Recentes, Estrelado, Lixeira; procurar e sort; Lista/visões de grelha; criar pasta, renomear, mover, copiar, destruir, restaurar, confirmar exclusão permanente; propriedades e permissões; Google Workspace doc browser-open e export (`files.export` <=10 MiB + melhor esforço `exportLinks` fallback validando `Content-Type` + gracioso alternativa navegador sobre limites de exportação do servidor); Apresentação da quota de armazenamento; Carregamento/download de arquivo único básico com thread limpo para a expansão do estágio 04.
3. **Arquitetura / Crates:** `drive-api`, `storage` (`remote_nodes`), `ipc`, `daemon`, `desktop`, `cli`.
4. **Dependências:** `reqwest`, `serde_json`, `chrono`/`time`.
5. **Riscos:** Dirija arquivos duplicados, resolução de atalhos e ciclos, unidades compartilhadas `supportsAllDrives` edge cases, 10k-file pasta renderização desempenho no `egui`.
6. **Critérios de aceitação:** Todos os itens da matriz do gerenciador de arquivos P0/P1 (`FM-01`..`FM-13`) funcionais em GUI e CLI; A lista virtualizada lida com os itens 10,000 sem problemas; A exportação de espaço de trabalho lida com caminhos `<=10 MiB` e `>10 MiB`.
7. **Estratégia de teste:** Compilar o servidor de simulação `tests/fake_drive` v3; testes de contrato para cada endpoint, paginação, nomes duplicados, atalhos, unidades compartilhadas e permissões.
8. **Prova de validação:** Mock contrato suite pass + ao vivo validação conta de teste + GUI frame-time check em 10k itens.
9. **Abrir itens:** Afinação de cache de disco em miniatura.
10. **Documentação:** `docs/architecture/DRIVE_API_CLIENT.md`.

---

## Fase 04 — Motor de Transferência Persistente

1. **Objetivos:** Crie um mecanismo de upload e download resiliente, resumido, limitado-concurrence com filas SQLite persistentes, limites de largura de banda, validação de checksum e ritmo de API adaptativo.
2. **Requisitos:** Envios recuperáveis (256 KiB alinhados, 8 blocos padrão MiB, currículo `308`); Resumidos downloads HTTP `Range` com `.part` atômico -> `fsync` -> `rename`; Recuperação persistente de postos de trabalho através de reinícios; progresso e global por arquivo ao longo do D-Bus; cancelamento seguro; Limites de velocidade configuráveis; Retrocesso exponencial + jitter no `403`/`429`/`5xx`; Detecção do limite de 750 GB/dia; Verificação da integridade do SHA-256/MD5; Consciência offline do NetworkManager.
3. **Arquitetura / Crates:** `transfer-engine`, `drive-api` (paceador adaptativo), `storage` (`transfer_jobs`), `ipc`, `daemon`, `desktop` (Visão de transferências), `cli` (subcomandos `transfers`).
4. **Dependências:** `md-5`, `sha2`, `tempfile`, `tokio-util` (`CancellationToken`).
5. **Riscos:** O HTTP/2 para o fluxo de envios no Drive (avaliar a opção `http1_only`); expiração da URI (>7 dias).
6. **Critérios de aceitação:** 2 GiB resumido upload/download sobrevive TCP simulado gota e `SIGKILL` com RAM plana e correspondência exata de soma de verificação; A tempestade com limite de velocidade provoca retrocesso sem falhas; Transferências GUI permanece >= 60 FPS durante 4 transferências simultâneas.
7. **Estratégia de teste:** Testes de injeção de falhas (queda de meia-pedaço, `SIGKILL`, `ENOSPC`, `429`/`403`, erro de verificação corrupto) contra o `fake_drive`.
8. **Prova de validação:** Registros de teste por injeção de falhas, rastreamento RSS durante 2 transferências GiB, HTTP/2 vs HTTP/1.1 registro de experiência.
9. **Abrir itens:** Ajustar o tamanho padrão do bloco contra o orçamento de memória.
10. **Documentação:** `docs/architecture/TRANSFER_ENGINE.md`.

---

## Fase 05 — Motor de Sincronização Bidirecional

1. **Objetivos:** Implemente o motor de sincronização bidirecional bidirecional de 3 vias com monitoração local do `inotify`, cursores `changes.list` por unidade, sincronização seletiva, exclusões, preservação de conflitos e proteção contra deleção em massa.
2. **Requisitos:** Espelho e selective sync roots; Exclusões do `.clonedriveignore`; pausa/resumo/sincronização manual; Proteção de conflitos não atômicos `headRevisionId` em duas fases (verificação pré-voo + verificação pós-carga da linhagem `revisions.list` + preservação conservadora do `keepForever`/conflito); Desambiguação determinística do nome duplo; Detecção de movimento/renomeamento sem recarga; Porta de segurança da descompressão em massa (>50 arquivos ou >20%); Reconciliação total periódica; `inotify` transbordar e recuperação watch-limit.
3. **Arquitetura / Crates:** `sync-engine`, `storage` (`sync_roots`, `sync_state`, `change_cursors`, `conflicts`), `transfer-engine`, `ipc`, `daemon`, `desktop` (Visões de Sync e Conflitos), `cli` (Subcomandos de `sync`).
4. **Dependências:** `notify`, `notify-debouncer-full`, `globset`/`ignore`.
5. **Riscos:** Casos de conexão/caminho-vergal; Raças de salvamento atômico do editor (`rename` sobre o arquivo existente); `inotify` assistir exaustão em árvores enormes.
6. **Critérios de aceitação:** Zero perda de dados em 10,000 caso `proptest` estado-suite máquina; todos os conflitos, deletes em massa, renomear, nome duplicado, link simbólico e cenários de recuperação `SIGKILL` passam deterministicamente.
7. **Estratégia de teste:** Extenso `proptest` oráculo + `fake_drive` suites de mutação local/remote simultâneas + `SIGKILL` Ensaios de imersão.
8. **Prova de validação:** Resumo do `proptest`, relatório de injeção de falhas, verificação de sincronização de 2 máquinas (ou 2 clientes) ao vivo na conta de teste sintética.
9. **Abrir itens:** Visualização opcional do conflito de nível de arquivo na GUI (post-v1.0 P2).
10. **Documentação:** `docs/architecture/SYNC_ENGINE.md`.

---

## Fase 06 — Cache e Modo Seletivo Desligado

1. **Objetivos:** Implemente caches de conteúdo/metadados limitados com rastreamento de intervalo esparso, pinning offline seletivo, despejo LRU, validação de integridade e recuperação de cache segura.
2. **Requisitos:** SQLite formal <-> protocolo de consistência física de cache (`storage_journal` 4 fases estadiamento/compromisso + `fsync` + inicialização idempotente `recover_storage_state()`); Pin/desligar as e pastas para disponibilidade offline; tamanho máximo configurável da 'cache' e minimum free disk space guard; Duas fases de despejo da LRU que nunca toquem em blobs fixados, sujos ou de mãos abertas; SHA-256 verificação e corrompido-blob auto-cura / sujo-blob quarentena; Validação empírica de arquivos esparsos e buracos Btrfs/ext4 (`VFS-03`).
3. **Arquitetura / Crates:** `storage` (`cache/`), `transfer-engine`, `ipc`, `daemon`, `desktop`, `cli`.
4. **Dependências:** `libc`/`rustix` (embrulhos seguros para verificações de espaço livre `statvfs` e operações de intervalo esparso).
5. **Riscos:** Corridas de despejo com alças FUSE abertas (must referência-contagem de alças ativas antes de despejar); Btrfs CoW nuances de contabilidade espacial.
6. **Critérios de aceitação:** Cache permanece dentro do teto configurado sob carga de leitura contínua; arquivos presos permanecem 100% legíveis com rede desconectada; blobs limpos corrompidos auto-cura; as bolhas sujas corrompidas param e alertam.
7. **Estratégia de teste:** Testes de estresse de despejo de cache, testes `ENOSPC`, testes de corrupção de bit-flip, testes de leitura de desconexão offline.
8. **Prova de validação:** Relatórios de teste de despejo e corrupção no Fedora Btrfs.
9. **Abrir itens:** Decida a tampa de cache padrão (por exemplo, 5 GiB ou 10% de espaço livre).
10. **Documentação:** `docs/architecture/CACHE_DESIGN.md`.

---

## Etapa 07 — Sistema de Arquivos Virtuais (FUSE3 — RO progressivo -> RW)

1. **Objetivos:** Forneça montagem de unidade virtual sem privilégios FUSE3 em Nautilus, Dolphin e Thunar — estritamente **Fase 07a Transmissão apenas de leitura primeiro**, avançando para **Fase 07b Gravação Segura** apenas após a estabilidade e recuperação RO passar todos os portões.
2. **Requisitos:** Montar/desmontar dinâmico por conta; Navegação de metadados sem download completo; transmissão de HTTP `Range` a pedido esparso; `.gdoc`/`.gsheet`/`.gslides` canhotos abertos para desktop; Fase 07b local-staged escreve com upload assync deduzido + preservação de conflitos; Recuperação de montagem em estado estacionário (`ENOTCONN`); suspender/continuar a recuperação; Pontos de montagem isolados multi-conta.
3. **Arquitetura / Crates:** `filesystem`, `storage` (`fuse_inodes`), `transfer-engine`, `daemon`, `desktop`, `cli`.
4. **Dependências:** `fuser`, sistema `fusermount3`.
5. **Riscos:** Gravação segura do editor (`write tmp -> rename over target`), semântica desconexão-enquanto-aberta, falta de cache do kernel VFS vs. alterações remotas, impasses se os threads do FUSE bloquearem Tokio.
6. **Critérios de aceitação:**
   - * Gate 07a (RO):* Navegue 10k-file Drive em Nautilus/Dolphin/Thunar; transmissão/busca de vídeo 500 MiB sem problemas; abrir o `.gdoc` no navegador padrão; recuperar limpamente de `SIGKILL` e suspensão.
   - *Gate 07b (RW):* LibreOffice, VS Code, Vim e `cp`/`mv`/`rm` funcionam de forma confiável com perda de dados zero e preservação de conflitos em edição remota concorrente.
7. **Estratégia de teste:** Testes automáticos de conformidade FUSE POSIX, teste de esforço concorrente leitor/escritor, testes de montagem e suspensão de recuperação.
8. **Prova de validação:** FUSE logs de suíte de teste + verificações manuais verificadas no Fedora 45 GNOME Nautilus (mais validação do Dolphin / Xfce Thunar do KDE).
9. **Abrir itens:** Avaliar extensões opcionais de emblema de gerenciador de arquivos na Etapa 08.
10. **Documentação:** `docs/architecture/FUSE_FILESYSTEM.md`.

---

## Etapa 08 — Integração de Desktop nativo Linux e Polonês CLI

1. **Objetivos:** Completa integração perfeita do ciclo de vida do desktop Linux (ativação `systemd --user`, D-Bus, notificações de desktop, bandeja SNI opcional, início automático, manipuladores MIME, CLI completo com modo JSON, compatibilidade multi-DE).
2. **Requisitos:** `clonedrived.service` (`systemd --user`), XDG autostart alternância, `org.freedesktop.Notifications` alertas para conflitos/erros/delete-massa, ícone opcional da bandeja `ksni` (degradado com gratidão no GNOME baunilha sem AppIndicator), `.gdoc`/`.gsheet`/`.gslides` `.desktop` MIME manipulador, `clonedrive-cli` completo característica paridade com saída `--json` e acabamentos shell, validação Wayland e X11 em GNOME, plasma do KDE e Xfce/Thunar.
3. **Arquitetura / Crates:** `daemon`, `desktop`, `cli`, `ipc`, `packaging/`, `assets/`.
4. **Dependências:** `ksni`, `notify-rust` (or `ashpd`), `clap_complete`.
5. **Riscos:** Diferenças DE (GNOME vs KDE vs bandejas wlroots, detecção de temas do Portal XDG).
6. **Critérios de aceitação:** Reiniciar automaticamente funciona sem root; A GUI pode abrir/fechar livremente enquanto a sincronização do servidor e serve ao FUSE; Os scripts CLI podem inspecionar status, pausa/resume, fixar off-line e resolver conflitos; As notificações aparecem de forma limpa no GNOME e KDE.
7. **Estratégia de teste:** Testes de ciclo de vida de serviço `systemd --user`, suíte de integração CLI, checklist de verificação multi-DE.
8. **Prova de validação:** Saída `systemd-analyze verify`, relatório de teste CLI, tabela de auditoria de compatibilidade DE.
9. **Abrir itens:** Extensões opcionais P2 Nautilus/Dolphin emblema (separar sub-embalagens opcionais).
10. **Documentação:** `docs/USER_GUIDE.md`, `docs/CLI_REFERENCE.md`.

---

## Fase 09 — Reforço da segurança, teste de estabilidade e otimização de desempenho

1. **Objetivos:** Execute auditoria formal de segurança contra o `THREAT_MODEL.md`, execute testes de caos/soak, perfil CPU/RAM/I/O, otimize caminhos quentes sem comprometer a integridade e publique auditorias reprodutíveis de referência (incluindo comparação Rclone).
2. **Requisitos:** Validar todas as mitigação das ESTRUTURAS; binários compilados por auditoria com `cargo-audit`, `cargo-deny` e REA (`inspect_rust_binary`, `inspect_binary_hardening`); executar todos os 9 cenários de referência (`B-01`..`B-09`) no `PERFORMANCE_BASELINE.md`; comparar com `rclone v1.75.2` no Fedora 45 (e opcionalmente Google Drive para Desktop em uma VM do Windows se disponível).
3. **Arquitetura / Crates:** Todos os crates + `benchmarks/`.
4. **Dependências:** `criterion`, `perf`, `valgrind`, `heaptrack`, `hyperfine`, `pidstat`.
5. **Riscos:** Inchaço de memória em caches de textura/font `egui` ou caches de página SQLite; Regressões de CPU do `accesskit` Wayland; vazamentos de caso de borda abaixo de 24h de molho.
6. **Critérios de aceitação:** Zero resultados críticos/alta segurança não resolvidos; perda de dados zero no teste de estabilidade por injeção de falhas de 24 horas; métricas ociosas/ativas medidas documentadas honestamente contra alvos preliminares (com quaisquer desvios explicados e otimizados).
7. **Estratégia de teste:** Conjunto completo de resiliência de 16 cenários + 24h de imersão + vazamento de memória (`valgrind`/`heaptrack`) + flamegraphs de CPU (`perf`).
8. **Prova de validação:** `docs/security/SECURITY_AUDIT_REPORT.md` & `docs/audits/BENCHMARK_REPORT.md`.
9. **Abrir itens:** Remediar quaisquer estrangulamentos antes do estágio 10 congelar.
10. **Documentação:** Relatório de Auditoria de Segurança e Relatório de Auditoria de Desempenho Final.

---

## Etapa 10 — Empacotamento, Conformidade OAuth e liberação v1.0.0 (Implementado — Aguardando a autorização do mantenedor)

1. **Objetivos:** Pacote nativo para Fedora (RPM), Ubuntu/Debian (DEB) e Arch (AUR); avaliar honestamente o AppImage e Flatpak; Governação legal/OAuth de fonte aberta pública completa; preparar o v1.0.0 GitHub Release (stritamente fechado em autorização explícita do usuário).
2. **Requisitos:** RPM reprodutível (`packaging/rpm/clonedrive.spec`, COPR-ready), DEB (`packaging/deb/build-deb.sh`), AUR `PKGBUILD` (`packaging/aur/`); Avaliação da imagem e Flatpak FUSE limite ADR (`docs/architecture/ADR_PACKAGING_FLATPAK.md`); Licença dupla `MIT OR Apache-2.0` e CycloneDX 1.5 SBOM (`scripts/generate-sbom.py`, `THIRD_PARTY_NOTICES.md`); política de distribuição OAuth clara (`docs/security/OAUTH_VERIFICATION_DOSSIER.md` — Pessoal/BYOC de primeira classe, sem nível CASA pré-assumido).
3. **Arquitetura / Crates:** `packaging/`, `scripts/generate-sbom.py`, `.github/workflows/release.yml` (acionamento manual, publicação assinada com verificação de origem).
4. **Dependências:** `rpmbuild`, `ar`/`tar`/`dpkg-deb`, sem raiz `podman`, `sha256sum`, `cargo metadata`.
5. **Riscos:** Google OAuth cronologia de revisão de escopo restrito e classificação/custo indeterminado CASA para credenciais compartilhadas; `glibc` / FUSE3 / versão da biblioteca de Wayland (mitida pela construção de DEB nativa no `ubuntu:24.04` no `release.yml`).
6. **Critérios de aceitação:** Limpar instalação, atualização, verificação de fumaça não-root Runtime e desinstalar a preservação de dados sincronizados do usuário verificados em recipientes limpos `fedora:45`, `ubuntu:24.04` e `archlinux:base` Podman; zero root necessário no tempo de execução; Todos os critérios do v1.0 Stable Gate (`REL-01`..`REL-06`) auditados no `docs/audits/RELEASE_READINESS_v1.0.0.md`.
7. **Estratégia de teste:** O container Clean-OS Podman instala/atualiza/desinstala testes de fumaça em todo o Fedora 45, Ubuntu 24.04 e Arch Linux + portas de segurança Cargo/.
8. **Prova de validação:** Registros de contentores (`FEDORA_CONTAINER_PASS`, `UBUNTU_CONTAINER_PASS`, `ARCH_CONTAINER_PASS`), pacote `SHA256SUMS`, CycloneDX 1.5 SBOM (componentes `573`), `docs/audits/RELEASE_READINESS_v1.0.0.md`.
9. **Abrir itens:** Revisão do mantenedor e autorização explícita para `git push`, `git tag v1.0.0` e opcional durante a noite `./scripts/run-soak-24h.sh` + conta de teste E2E do Google sintético vivo.
10. **Documentação:** `docs/INSTALLATION.md`, `docs/architecture/ADR_PACKAGING_FLATPAK.md`, `PRIVACY.md`, `SECURITY.md`, `THIRD_PARTY_NOTICES.md`, `docs/security/OAUTH_VERIFICATION_DOSSIER.md`, `docs/audits/RELEASE_READINESS_v1.0.0.md`, `CHANGELOG.md`.
- **Tarefas Trello:** `T10.1`, `T10.2`, `T10.3`.

---

## v1.0.0 Critérios de porta de liberação estável (Go/Não-Go obrigatório)

Uma etiqueta estável `v1.0.0` só pode ser declarada quando **todos** seis critérios são verificados com evidência registrada e explicitamente autorizado pelo mantenedor:
1. **`REL-01` (Portão de integridade dos dados):** 100% taxa de passagem em todos os 16 cenários de teste obrigatórios (`TS-01`..`TS-16`) + `proptest` sincronização oráculo + SQLite<->cache `storage_journal` crash-recuperação suite + 24h falha-injeção embebido com **zero perda de dados e zero substitui silenciosa**.
2. **`REL-02` (Portão de Paridade Funcional):** 100% do `P0` (`33/33`: 28 totalmente viável + 5 parcialmente viável com mitigação verificada) e `P1` (`24/24`: 19 totalmente viável + 3 parcialmente viável + 2 investigações resolvidas `VFS-03`/`VFS-08`) itens no `docs/audits/FUNCTIONAL_PARITY.md` implementados e verificados — zero recursos simulados/simulados.
3. **`REL-03` (Portão de Segurança):** Zero resultados críticos/altos na verificação do `THREAT_MODEL.md` (`T-S01`..`T-E03`), `cargo-audit` e `cargo-deny`; zero fuga secreta em logs `TRACE`.
4. **`REL-04` (Portão de desempenho):** Relatório de benchmark Fedora 45 medido (`B-01`..`B-09`, `PERF-01`..`PERF-10`) publicado com UI zero-repintado verificado, cache limitado, e RSS plano em transferências multi-GiB.
5. **`REL-05` (OAuth Governance Gate):** Modo pessoal/ensaio sem costura e fluxos de trabalho BYOC verificados de ponta a ponta; Credenciais padrão empacotados enviados APENAS se o Google concluir a verificação formal do OAuth e confirmar os requisitos de avaliação de segurança aplicáveis.
6. **`REL-06` (Portão de Distribuição):** Os pacotes nativos verificados no Fedora (RPM), Debian/Ubuntu (DEB) e Arch (AUR), com operação `systemd --user` limpa e sem privilégios no Wayland e X11.
