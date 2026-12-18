# AGENTS.md — Diretrizes de engenharia para o cliente nativo do Google Drive para Linux

[Original em inglês](../../AGENTS.md) · [Documentação em português](README.md)

Este documento define as regras de engenharia não negociáveis, fronteiras de arquitetura, invariantes de segurança, fluxo de trabalho de governança Trello/Git/HANDOFF e critérios de verificação para todos os agentes de codificação de IA e colaboradores humanos que trabalham neste repositório.

---

## 1. Princípios da Missão e Não-Negócios

- **Plataforma-alvo:** Apenas Linux. **Fedora Linux** (actualmente validado no Fedora 45, GNOME Wayland + X11) é o principal objetivo de desenvolvimento e verificação. NÃO adicione camadas de portabilidade do Windows ou do macOS.
- **& UI da língua:** Lógica de aplicativo, daemon, motor de sincronização e GUI nativo são escritos em **Rust**. Usos da interface gráfica **`egui` / `eframe`**. **Eletronos, Crômios e WebViews são estritamente proibidos.**
- **Comunicação direta da nuvem:** Comunique diretamente sobre HTTPS/TLS com os terminais oficiais do Google OAuth 2.0 e Google Drive API v3. **Nenhum servidor intermediário ou proxies.**
- **Embrulhadores de sincronização externa zero:** NÃO desloque para o `rclone` ou dependa de quaisquer binários oficiais do cliente Windows. REA (`reverse-engineer-anything`) foi usado estritamente para a pesquisa Stage 00 e nunca deve se tornar uma dependência de construção ou execução.
- **Integridade sobre o desempenho:** Nunca sacrifique a integridade do arquivo, verificação da soma de verificação, escrita atômica, consistência `storage_journal`, ou durabilidade SQLite para a velocidade.
- **Sem características simuladas:** Nunca fure uma capacidade e apresente-a ao usuário como trabalhando. Os recursos não implementados, parcialmente viáveis ou limitados por API devem ser superfície transparente.
- **Identidade original:** Construa um design visual original, minimalista e confiável. Nunca copie os ativos de UI proprietários do Google, ícones, código ou credenciais.

---

## 2. Arquitetura do repositório (11-Crate Cargo Workspace)

```text
crates/
├── core/              # Shared domain types (AccountId, FileId), config, XDG paths, errors, i18n
├── ipc/               # Pure-Rust D-Bus (zbus) interfaces, DTOs, signals
├── storage/           # SQLite WAL state DB, migrations, storage_journal, bounded content cache, staging
├── auth/              # OAuth 2.0 + PKCE loopback server, Personal/BYOC config, token refresh, oo7 Secret Service
├── drive-api/         # Typed Google Drive API v3 client, adaptive pacer, resumable HTTP transport
├── transfer-engine/   # Persistent transfer queue, bounded concurrency, bandwidth limits, checksums
├── sync-engine/       # ID-anchored 3-way reconciler, inotify watcher, per-drive Changes API, conflicts
├── filesystem/        # Unprivileged FUSE3 (fuser) virtual drive (Phase A RO -> Phase B RW)
├── daemon/            # Bin: clonedrived (headless systemd --user service)
├── desktop/           # Bin: clonedrive-gui (egui/eframe, pure D-Bus client — NO direct DB/API deps!)
└── cli/               # Bin: clonedrive-cli (clap CLI, D-Bus client + offline diagnostics)
```

### Limites Arquitetônicos Duros
1. O `desktop` deve depender apenas do `core` e do `ipc`. Nunca ligue `drive-api`, `sync-engine`, `filesystem` ou `rusqlite` ao `desktop`.
2. O `clonedrived` DEVE continuar a sincronizar, transferir e servir as montagens do FUSE quando o `clonedrive-gui` estiver fechado.
3. Todas as contas devem ser estritamente isoladas (separar SQLite DB, diretório de cache `0700`, FUSE mountpoint, Secret Service namespace e pacer).
4. A renderização `egui` DEVE permanecer estritamente reativa (`0` repintas/sec quando ocioso). Nunca adicione loops `request_repaint()` incondicionais.

---

## 3. Regras de Codificação de Segurança e Integridade de Dados (Mandatório)

1. **Nunca registe segredos:** Enrole fichas e segredos de cliente BYOC no `secrecy::SecretString` (`zeroize`). Nunca log `Authorization`, `access_token`, `refresh_token`, `client_secret`, ou OAuth redirecionar params de consulta (`code=`, `state=`).
2. **Nunca guarde os tokens de texto simples no disco:** Persista credenciais estritamente via `oo7` (Freedesktop Secret Service). Falha ao fechar se não estiver disponível.
3. **Nunca exponha fichas sobre o D-Bus.**
4. **Nunca assuma uma camada CASA específica antes da classificação Google:** Suporte pessoal / modo de teste e BYOC primeiro; nunca incorpore segredos não verificados compartilhados do OAuth em código público.
5. **Nunca descarte edições locais não sincronizadas:** Em qualquer conflito, TOCTOU upload race, ou exclusão remota de um arquivo localmente modificado, preservar ambas as versões deterministicamente e notificar o usuário.
6. **Nunca tome decisões destrutivas do `mtime` sozinho:** Reconciliar-se sempre através dos valores de verificação `base` × `local` × `remote`), `headRevisionId` e SHA-256/MD5.
7. **Defesa de conflitos não-atómicos em duas fases:** Uma vez que a API do Google Drive v3 não possui `If-Match`, a verificação do `headRevisionId` pré-voo é **não-atómico**. SEMPRE emparelhe verificação pré-voo com **verificação da linhagem `revisions.list` pós-carregamento** e preservação conservadora da versão (`keepForever` onde permitido + cópia de conflito em raça ou ambiguidade).
8. **SQLite formal <-> recuperação de cache física:** Cada gravação/evicção de disco DEVE seguir o protocolo `storage_journal` de 4 fases (estadiamento do mesmo sistema de arquivos `.part` -> checksum -> `fsync(file)` -> atômico `rename` -> `fsync(parent_dir)` -> SQLite WAL commit) e executar idempotent `recover_storage_state()` na inicialização.
9. **Tratamento honesto da exportação de espaço de trabalho:** Nunca assuma que o `exportLinks` ignora universalmente todas as tampas de exportação do Google; valida o `Content-Type` contra os redirecionamentos de erros HTML, transmita para o disco e volte graciosamente para abrir o `webViewLink` no navegador padrão.
10. **Exclui remotamente o Lixeira:** As deleções Sync/FUSE devem chamar `files.update(trashed=true)`, NUNCA `files.delete` permanente (reservado exclusivamente para o esvaziamento explícito confirmado da Lixeira).
11. **Disjuntor de descompressão em massa:** Pare a propagação e exija confirmação explícita do usuário se um lote excluir arquivos `> 50` ou `> 20%` de uma raiz de sincronização.
12. **Nomes de arquivos e links simbólicos remotos não confiáveis:** Sanitar/validar todos os `name` remotos contra o caminho transversal (`..`, `/`, `\0`), lidar com nomes de irmãos duplicados deterministicamente via `file_id`, e nunca seguir as conexões simbólicas locais fora da raiz de sincronização (`O_NOFOLLOW`).
13. **Zero `unsafe` por padrão:** Enforce o `#![forbid(unsafe_code)]` em crates do workspace, a menos que seja documentado um envoltório isolado e revisto explicitamente para Linux.

---

## 4. Obrigatório Trello + Git + HANDOFF.md Workflow (Todos os agentes de IA)

**Projeto Trello Board:** `https://trello.com/b/sF4gup9J/google-drive-linux`
*(Metodologia de referência adaptada do `gitRUST`; NUNCA modifique a placa `gitRUST`.)*

Cada agente de codificação de IA (Antigravity, Codex, Claude Code, OpenCode) trabalhando neste repositório DEVE seguir este exato ciclo de 9 passos:

1. **Primeiro, leia o contexto:** Leia `AGENTS.md`, `HANDOFF.md`, `docs/ROADMAP.md`, `docs/audits/TRACEABILITY_MATRIX.md`, e inspecione a placa Trello (listas `Em andamento` e `A fazer`) mais `git status` / `git log -n 5` antes de iniciar qualquer trabalho.
2. **Identificar o próximo cartão autorizado:** Escolha APENAS o próximo cartão pronto para a dependência, mantenedor-autorizado do `A fazer` (nunca puxe etapas futuras para fora do `Backlog` sem autorização).
3. **Mover apenas a carta ativa para `Em andamento`:** Mantenha o `Em andamento` estritamente limitado à tarefa ativa única que está sendo implementada.
4. **Aplicar estritamente no âmbito do cartão:** Siga a carta `**Onde**`, `**O que fazer**`, `**Regras que não podem faltar**`, and checklist. Não expandir o escopo silenciosamente ou implementar recursos não aprovados.
5. **Execute todos os portões de qualidade e segurança obrigatórios:** Execute formatação, linting, testes, auditorias de segurança e quaisquer verificações UI/Wayland/X11 ou FUSE exigidas pelo cartão.
6. **Registar provas concretas no cartão:** Atualizar a descrição do cartão Trello (ou postar um comentário estruturado) com **Estado implementado**, **Enviar**, **Validações** (saídas de comandos reais, nunca inventadas), e **Pendências**. Verificar apenas os itens verificados da lista de verificação.
7. **Mover a carta para a coluna de Revisão correspondente:** Mover as cartas de back-end/core/infra/docs para **`REVISÃO (BACK END)`** e GUI/UX/tray cards para **`REVISÃO (FRONT END)`**.
8. **Aguarde a aprovação do mantenedor antes do `Concluído`:** **NEVER** marcar uma carta feita ou movê- la para **`Concluído`** sem aprovação explícita do mantenedor (Enthony).
9. **Sincronizar `HANDOFF.md` e `TRACEABILITY_MATRIX.md`:** Atualizar o `docs/audits/TRACEABILITY_MATRIX.md` com o status de implementação/teste e sobrescrever o `HANDOFF.md` (gitignored uma vez que o Git é inicializado) com o repositório exato, commit, test e Trello.

### Convenção das línguas (Strict Split)
- **Inglês:** Código-fonte, comentários, identificadores, mensagens de compromisso convencionais, RAMs e documentação técnica do repositório (`docs/`, `AGENTS.md`, `README.md`, `CHANGELOG.md`).
- **Português do Brasil (`pt-BR`):** Trello cartões/comentários e conversa direta com o mantenedor.
- **GUI/CLI do usuário final:** Localização dupla em **Inglês (`en`)** e **Português do Brasil (`pt-BR`)**.

---

## 5. Git, Segurança no Espaço de Trabalho e Autorização Gates

> **NOTA DE ESPAÇO DE TRABALHO CRÍTICO (Observado na fase 00):** Antes do início da Fase 01, o `~/GitHub/google-drive-linux` NÃO contém seu próprio diretório `.git`, fazendo com que os comandos `git` resolvam para `~`. Tarefa `ETAPA 01 - T1.1` DEVE inicializar um `git init` dedicado dentro `~/GitHub/google-drive-linux` e IMEDIATAMENTE adicionar `GoogleDriveSetup.exe` (268 MiB instalador de referência) e `HANDOFF.md` para `.gitignore` antes de criar qualquer commit.

- **Execução por Fase:** Siga o `docs/ROADMAP.md`. Cada etapa fornece todos os 10 itens de governança.
- **& Commits de ramificações:** Por diretiva mantenedor (2026-12-09), trabalhe diretamente no `main` usando pequenos Commits Convencionais atômicos em inglês (`feat(auth): ...`, `fix(sync): ...`, `docs(arch): ...`) — não criar novos branches de funcionalidades, a menos que explicitamente solicitado.
- **Portões de Autorização Estrita:** **NEVER** execute o `git push`, `git push --force`, crie tags de lançamento ou publique versões sem autorização explícita do mantenedor.

---

## 6. Comandos de verificação obrigatórios (fase 01+)

Antes de mover qualquer placa de implementação Stage 01+ para `REVISÃO (BACK END)` ou `REVISÃO (FRONT END)`, execute e relate a saída real de:

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo audit
cargo deny --locked check
```

* (Quando tocar no `crates/desktop` / UI / windowing, também execute verificações de fumaça Wayland e X11/XWayland e verifique o comportamento repintado de zero-ídle repintado reativo.)*

---

## 7. Documentos-chave de referência

- Pesquisa Técnica e Evidência de REA: [docs/research/TECHNICAL_RESEARCH.md](research/TECHNICAL_RESEARCH.md)
- Google Drive API v3 Viabilidade: [docs/research/GOOGLE_API_FEASIBILITY.md](research/GOOGLE_API_FEASIBILITY.md)
- Matriz de Paridade Funcional (66 capacidades): [docs/audits/FUNCTIONAL_PARITY.md](audits/FUNCTIONAL_PARITY.md)
- Matriz de rastreabilidade (Requisitos <-> Trello <-> Testes): [docs/audits/TRACEABILITY_MATRIX.md](audits/TRACEABILITY_MATRIX.md)
- Arquitetura de Software (11-crate workspace): [docs/architecture/ARCHITECTURE.md](architecture/ARCHITECTURE.md)
- Validação da pilha de tecnologia: [docs/architecture/TECH_STACK.md](architecture/TECH_STACK.md)
- Modelo de Ameaça de Segurança (STRIDE): [docs/security/THREAT_MODEL.md](security/THREAT_MODEL.md)
- Performance Baseline e Protocol: [docs/audits/PERFORMANCE_BASELINE.md](audits/PERFORMANCE_BASELINE.md)
- Estratégia de Teste (16 cenários obrigatórios): [docs/TEST_STRATEGY.md](TEST_STRATEGY.md)
- Roteiro de execução (estágios 00–10): [docs/ROADMAP.md](ROADMAP.md)
- Estado de Continuidade da Sessão (local, gitignored in Stage 01): [HANDOFF.md](../../HANDOFF.md)
