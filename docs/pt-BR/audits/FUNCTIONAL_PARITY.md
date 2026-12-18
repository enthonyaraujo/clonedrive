# Matriz de Paridade Funcional — Google Drive para área de trabalho vs. Cliente Linux nativo

[Original em inglês](../../audits/FUNCTIONAL_PARITY.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento (Revisão Refinada)
**Data:** 2026-12-08
**Base de referência:** Google Drive para área de trabalho (Windows/macOS) e Public Google Drive API v3
**Situação:** Refinado para a Fase 00

> **Nota de revisão (Stage 00 Refinamento #1):** Corrigido o quadro de resumos anterior **66 capacidades distintas verificadas**) e classificações de viabilidade P0/P1 refinadas para separar estritamente **Totalmente viável** (`Public API` / `Local Implementation`), **Parcialmente viável**, **Depende de investigação adicional**, **Limitado ou indisponível** Sem colapsar itens parciais ou não verificados em contagens totalmente viáveis.

---

## 1. Legenda da Classificação

| Classificação de viabilidade (EN) | Equivalente (PT-BR) | Significado |
|---|---|---|
| **Viável pela API pública** | Viável pela API pública | Totalmente e diretamente suportado por documentado público Google Drive API v3 / OAuth 2.0 endpoints sem lacunas fundamentais API. |
| **Viável por implementação local** | Viável por implementação local | Totalmente disponível por subsistemas locais Linux/Rust (SQLite, FUSE3, `inotify`, `egui`, D-Bus, `systemd`, `oo7`) sem bloqueadores de plataforma. |
| **Parcialmente viável** | Parcialmente viável | Atingível com as advertências de API ou plataforma documentadas, janelas não-atômicas, melhores recursos ou diferenças de UX vs. cliente oficial do Windows/macOS. |
| **Depende de investigação adicional** | Dependente de investigação adicional | Requer experimentação empírica Linux/Fedora, validação de caso de borda FUSE, ou determinação de política externa (por exemplo, classificação Google OAuth/CASA) antes de finalizar o comportamento exato. |
| **Limitado ou indisponível** | Limitada ou indisponível | Bloqueado por protocolos privados do Google, restrições de API, invariantes de servidor zero ou restrições de sandbox Linux; NUNCA será falsificado ou contornado. |

| Prioridade | Definição |
|---|---|
| **P0** | Bloqueador obrigatório para o Core MVP e Safe v1.0.0 Stable Release (integridade, autenticação, nuvem CRUD, transferências, sincronização, UI/daemon nativo reativo). |
| **P1** | Obrigatório para total paridade funcional no v1.0.0 (FUSE RO->RW, unidades compartilhadas, multi-conta, pinning offline, integração nativa do Linux e empacotamento). |
| **P2** | Melhorias pós-core de alto valor (extensões de gerenciador de arquivos opcionais, miniaturas, AppImage, credenciais OAuth compartilhadas oficiais aguardando revisão do Google). |
| **P3** | Fora do escopo / bloqueado por limites de API ou sandbox externos (documentados de forma transparente). |

---

## 2. Matriz de Paridade Funcional Detalhada (66 Capacidades)

### 2.1. Gerenciamento de Autenticação e Conta (`AUTH-01`..`AUTH-08`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `AUTH-01` | Login via navegador padrão do sistema (OAuth 2.0 + PKCE) | **Viável pela API pública** | P0 | Etapa 02 | Reencaminhamento do Loopback `127.0.0.1:<ephemeral>`, validação do PKCE S256, CSRF `state`. |
| `AUTH-02` | Modo pessoal / de teste e credenciais BYOC OAuth | **Viável por implementação local** | P0 | Etapa 02 | Google Cloud Desktop `client_id`/`client_secret` fornecido pelo usuário (suporta o modo pessoal/ensaio para dev individual e BYOC para usuários finais); notas 7-dias Testando atualizar a vida útil do token. |
| `AUTH-03` | Atualização automática do token de acesso | **Viável pela API pública** | P0 | Etapa 02 | Atualizar a subvenção do token via `oauth2.googleapis.com/token`; bloqueio de atualização serializado por conta. |
| `AUTH-04` | Sair da revogação do token e remoto | **Viável pela API pública** | P0 | Etapa 02 | `oauth2.googleapis.com/revoke` + exclusão Secret Service + limpeza opcional do estado local. |
| `AUTH-05` | Armazenamento de credenciais seguro (Secret Service) | **Viável por implementação local** | P0 | Etapa 02 | `oo7` sobre D-Bus (`org.freedesktop.secrets`) atrás do traço `CredentialStore`; Falha ao fechar se não estiver disponível. |
| `AUTH-06` | Várias contas simultâneas do Google | **Viável por implementação local** | P1 | Etapa 02 | Isolamento rigoroso por conta: SQLite DB separado, dir cache `0700`, motor de sincronização, marcapasso e ponto de montagem. |
| `AUTH-07` | Exibição da quota de armazenamento (usada / total / lixeira) | **Viável pela API pública** | P0 | Fase 03 | `about.get(fields="storageQuota,user")`. |
| `AUTH-08` | Distribuição pública com OAuth Cliente ID compartilhado | **Depende de investigação adicional** | P2 | Etapa 10 | Sujeito ao Google OAuth Revisão restrita do escopo e classificação oficial de nível CASA (não assumido com antecedência); BYOC continua de primeira classe. |

### 2.2. Gerenciador de arquivos em nuvem (`FM-01`..`FM-15`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `FM-01` | Navegar por arquivos e pastas My Drive | **Viável pela API pública** | P0 | Fase 03 | `files.list` + cache de metadados SQLite local para navegação instantânea. |
| `FM-02` | & Ordenação da pesquisa (nome, tamanho, tipo, modificado) | **Viável pela API pública** | P0 | Fase 03 | Consulta indexada local SQLite + consulta remota `files.list(q=...)`. |
| `FM-03` | Listar as vistas da e grade | **Viável por implementação local** | P1 | Fase 03 | Lista/rede virtualizada `egui` nativa com cache de miniaturas delimitada. |
| `FM-04` | Criar pasta, renomear, mover, copiar | **Viável pela API pública** | P0 | Fase 03 | `files.create`, `files.update(addParents/removeParents)`, `files.copy`. |
| `FM-05` | Carregar e transferir diretamente da GUI/CLI | **Viável pela API pública** | P0 | Fase 03-04 | Roteado através da fila `transfer-engine`. |
| `FM-06` | Lixeira, restaurar e excluir permanente | **Viável pela API pública** | P0 | Fase 03 | `files.update(trashed=true/false)`; `files.delete` estritamente de Lixeira com confirmação explícita. |
| `FM-07` | Operações em lote de vários arquivos | **Viável por implementação local** | P1 | Fase 03-04 | Orquestrou-se em daemon com relatórios de concordância e status por item. |
| `FM-08` | Vistas estreladas / Favoritos e Recentes | **Viável pela API pública** | P1 | Fase 03 | As consultas do `starred=true` e do `viewedByMeTime` / `modifiedTime` são alternadas. |
| `FM-09` | Partilhado comigo | **Viável pela API pública** | P1 | Fase 03 | Lista `sharedWithMe=true`; operações obedecem ao `capabilities.*`. |
| `FM-10` | Unidades Compartilhadas (contas do Espaço de Trabalho) | **Viável pela API pública** | P1 | Fase 03–05 | `drives.list` + `supportsAllDrives=true` + `includeItemsFromAllDrives=true`. |
| `FM-11` | Gerenciamento de e permissões de compartilhamento | **Viável pela API pública** | P1 | Fase 03 | `permissions.list/create/update/delete` respeitando `capabilities.canShare`. |
| `FM-12` | Propriedades do arquivo, somas de verificação e histórico de revisão | **Viável pela API pública** | P1 | Fase 03 | `files.get` + `revisions.list`; checksums/revisions aplicam-se apenas a arquivos binários. |
| `FM-13` | Google Workspace Processamento de documentos (browser open + export) | **Parcialmente viável** | P0 | Fase 03 | Lançamento do navegador através do `webViewLink` validado; O `files.export` impõe uma dura tampa de 10 MiB; `exportLinks` is a **Retalho do melhor esforço** sujeito a limites/redirecionamentos/tempo-limites não documentados do servidor; Formulários e Sites não são exportáveis; as conversões podem ser perdidas. |
| `FM-14` | Edição offline nativa do Google Workspace | **Limitado ou indisponível** | P3 | N/A | O proprietário da edição web-offline do Google é o navegador/extensão-somente e ausente da API pública. |
| `FM-15` | Visualização remota de miniaturas | **Parcialmente viável** | P2 | Fase 03 | O `thumbnailLink` de curta duração requer cache de disco LRU autorizada e limitada. |

### 2.3. Motor de sincronização bidirecional (`SYNC-01`..`SYNC-14`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `SYNC-01` | Sincronização bidirecional do espelho (pasta local <-> Unidade) | **Viável por implementação local** | P0 | Fase 05 | Reconciliador de 3 vias marcado pelo ID (`base` × `local` × `remote`) apoiado pelo SQLite WAL. |
| `SYNC-02` | Sincronização de pastas seleccionadas | **Viável por implementação local** | P0 | Fase 05 | Regras de inclusão/exclusão de sub-árvores no SQLite; a deselecção nunca apaga remotamente. |
| `SYNC-03` | Detecção de mudança remota incremental (enquetes `changes.list`) | **Viável pela API pública** | P0 | Fase 05 | `changes.list` com o `startPageToken` persistido por My Drive e por Unidade Compartilhada (a latência de polling se aplica porque os webhooks de push requerem um servidor). |
| `SYNC-04` | Notificações em tempo real do Google (`changes.watch`) | **Limitado ou indisponível** | P2 | N/A | Requer servidor webhook HTTPS acessível publicamente; conflito com invariante de servidor intermediar zero. |
| `SYNC-05` | Monitorização do sistema de arquivos local (`inotify`) | **Viável por implementação local** | P0 | Fase 05 | Alertas `notify` + `notify-debouncer-full` + `ENOSPC` Watch-limit + Escaneamento de retrocesso `IN_Q_OVERFLOW`. |
| `SYNC-06` | Regras de exclusão (globs, pastas, extensões) | **Viável por implementação local** | P0 | Fase 05 | Padrões `.clonedriveignore` estilo + built-in temp-file ignorar regras. |
| `SYNC-07` | Pausa, retomar o gatilho de sincronização e manual | **Viável por implementação local** | P0 | Fase 05 | Transições de estado do servidor expostas sobre D-Bus e CLI. |
| `SYNC-08` | Detecção de conflitos segura e prevenção de substituição simultânea | **Parcialmente viável** | P0 | Fase 05 | A unidade API v3 não possui servidor atômico `If-Match`. A verificação `headRevisionId` pré-voo tem uma janela de corrida TOCTOU; mitigado de forma conservadora através **verificação da linhagem `revisions.list` pós-carregamento**, preservação `keepForever` onde permitido, e cópias de conflito. |
| `SYNC-09` | Disjuntor de proteção contra deleção em massa | **Viável por implementação local** | P0 | Fase 05 | Parar propagação quando as deleções planejadas excedem > 50 arquivos ou > 20% da raiz de sincronização até confirmação explícita do usuário. |
| `SYNC-10` | Duplicar o tratamento remoto do nome de arquivo | **Parcialmente viável** | P0 | Fase 05 | Drive permite nomes idênticos de irmãos enquanto POSIX os proíbe; a desambiguação determinística do sufixo `file_id` preserva a integridade do zero-clobber enquanto altera os nomes materializados locais para colidir itens. |
| `SYNC-11` | Diário de operação persistente e SQLite<-> recuperação de falhas de disco | **Viável por implementação local** | P0 | Fase 05–06 | Diário de intenção formal do `storage_journal`, encenação + `fsync` + `rename` atômico e reconciliador de inicialização do `recover_storage_state()`. |
| `SYNC-12` | Auditoria periódica de reconciliação completa | **Viável por implementação local** | P1 | Fase 05 | Verificação de deriva programada reparando eventos `inotify` perdidos ou símbolos de mudança invalidados. |
| `SYNC-13` | Registro nativo da página "Computadores" | **Limitado ou indisponível** | P3 | N/A | Unidade oficial para Desktop registra raizes do dispositivo através de mecanismos privados; Nunca me enganei. |
| `SYNC-14` | MS Office em tempo real / LibreOffice co-editando presença de bloqueio | **Limitado ou indisponível** | P3 | N/A | Protocolo de presença proprietária ausente da API pública v3; O espaço de trabalho `contentRestrictions` só apareceu somente para leitura. |

### 2.4. Motor de transferência (`XFER-01`..`XFER-09`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `XFER-01` | Envios e downloads simultâneos limitados | **Viável por implementação local** | P0 | Fase 04 | Grupos de trabalhadores ligados ao semáforo Tokio (por conta + limites globais). |
| `XFER-02` | Uploads de arquivos grandes reutilizáveis (até 5 TB API max) | **Viável pela API pública** | P0 | Fase 04 | Protocolo de envio resumido da unidade (256 blocos alinhados KiB, padrão 8 MiB, URI de sessão persistente; inclui a opção de retorno HTTP/1.1). |
| `XFER-03` | Transferências de gama reutilizáveis | **Viável pela API pública** | P0 | Fase 04 | HTTP `Range` solicita com estadiamento atômico `.part` + `fsync` + `rename`. |
| `XFER-04` | Fila de transferência persistente através de reinicialização | **Viável por implementação local** | P0 | Fase 04 | SQLite `transfer_jobs` tabela que armazena o estado, deslocamentos, URIs de sessão, contagens de repetição. |
| `XFER-05` | Per-file e progresso agregado + cancelamento seguro | **Viável por implementação local** | P0 | Fase 04 | `CancellationToken` + sinais de progresso do D-Bus aceleradores (`<=10 Hz`). |
| `XFER-06` | Limites de largura de banda configuráveis para envio/download | **Viável por implementação local** | P1 | Fase 04 | O fluxo de token-bucket está a estrangular no `transfer-engine`. |
| `XFER-07` | Retrocesso exponencial com jitter e pacer adaptativo | **Viável por implementação local** | P0 | Fase 04 | O marcapasso por conta no `403`/`429`/`5xx`, homenageando a detecção de teto `Retry-After` e 750 GB/dia. |
| `XFER-08` | Verificação da integridade da soma de verificação de ponta a ponta | **Parcialmente viável** | P0 | Fase 04 | Totalmente viável para todos os arquivos binários via `sha256Checksum`/`md5Checksum`; documentos e pastas nativas do Google Workspace não têm checksums do lado do servidor. |
| `XFER-09` | Detecção de perda offline/rede e retoma automática | **Viável por implementação local** | P0 | Fase 04 | NetworkManager D-Bus (`org.freedesktop.NetworkManager`) + erro de transporte backoff. |

### 2.5. Sistema de Arquivos Virtuais (FUSE3) e Cache (`VFS-01`..`VFS-09`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `VFS-01` | & Desmontar o FUSE3 sem privilégios | **Viável por implementação local** | P1 | Etapa 07 | `fuser` + `fusermount3`, zero privilégios de raiz. |
| `VFS-02` | Navegue na unidade completa sem baixar o conteúdo | **Viável por implementação local** | P1 | Etapa 07 | Metadados servidos da tabela de inodos SQLite; atualizar pasta preguiçosa no cache miss. |
| `VFS-03` | Leituras de streaming sob demanda (HTTP Range + cache esparsa) | **Depende de investigação adicional** | P1 | Fase 06-07 | O bloqueio HTTP `Range` é comprovado, mas o ajuste esparse-file (`FALLOC_FL_PUNCH_HOLE`) e o comportamento de contabilidade de espaço CoW no Fedora Btrfs vs. ext4 requerem validação empírica (`H-04`). |
| `VFS-04` | O FUSE seguro escreve suporte e upload assync | **Parcialmente viável** | P1 | Etapa 07 | Fase 07b (desbloqueado apenas após a verificação RO): escreve localmente o estágio, emite assíncrono com `headRevisionId`/revision-lineage conflict checks; O POSIX `flock` é apenas local e a persistência na nuvem é assíncrona. |
| `VFS-05` | Disponibilidade off-line seletiva (Pin / Unpin) | **Viável por implementação local** | P1 | Fase 06 | O SQLite `pinned=true` previne o despejo da LRU e desencadeia hidratação ansiosa. |
| `VFS-06` | Tampa de tamanho de cache configurável e despejo de LRU | **Viável por implementação local** | P1 | Fase 06 | Protocolo de despejo bifásico respeitando o `pinned`, `dirty`, obtençõe os refugos do punho FUSE e o espaço livre em disco min. |
| `VFS-07` | Google Docs `.gdoc`/`.gsheet`/`.gslides` em FUSE | **Parcialmente viável** | P1 | Etapa 07 | URL/desktop stubs somente para leitura; requer o registro do manipulador MIME desktop para abrir o navegador sem falhas de duplo clique em Nautilus/Dolphin/Thunar. |
| `VFS-08` | Abrir as manipulações de arquivos e operações FUSE simultâneas | **Depende de investigação adicional** | P1 | Etapa 07 | Requer testes dedicados de unlink-while-open, rename-over-open save patterns (LibreOffice/Vim/VS Code) e invalidação do cache do kernel em sincronização simultânea. |
| `VFS-09` | Recuperação após suspensão, reiniciar e montagem FUSE velho | **Viável por implementação local** | P1 | Etapa 07 | Detecte montagens `ENOTCONN` mortas na inicialização, `fusermount3 -uz` seguro em pontos de montagem verificados, remount e `PrepareForSleep(false)` delta sync. |

### 2.6. Integração e Distribuição do Desktop Linux (`LNX-01`..`LNX-11`)

| ID | Característica | Classificação | Prioridade | Etapa- Alvo | Mecanismo técnico e restrições |
|---|---|---|---|---|---|
| `LNX-01` | GUI nativo em Wayland e X11 (`egui`/`eframe`, ~ 0% ocioso) | **Parcialmente viável** | P0 | Fase 01–03 | A renderização nativa do Rust Puro Wayland e X11 funciona de forma limpa, mas o IPC de acessibilidade do `AccessKit` documentou regressões de CPU no GNOME Wayland que requer um perfil empírico Stage 01/03 (`H-03`). |
| `LNX-02` | Daemon de fundo dissociado (`systemd --user`) | **Viável por implementação local** | P0 | Etapa 01, 08 | Executa independentemente do ciclo de vida da GUI sem privilégios de root. |
| `LNX-03` | API IPC D-Bus entre daemon, GUI e CLI | **Viável por implementação local** | P0 | Etapa 01, 08 | Rust `zbus` puro em barramento de sessão (`org.clonedrive.Daemon1`). |
| `LNX-04` | Notificações de área de trabalho nativas | **Viável por implementação local** | P1 | Etapa 08 | Notificações do `notify-rust` / XDG Desktop Portal. |
| `LNX-05` | Ícone da bandeja do sistema (SNI) | **Parcialmente viável** | P1 | Etapa 08 | O `ksni` funciona nativamente no KDE/COSMIC/Waybar/Xfce; baunilha GNOME requer extensão AppIndicator — nunca o único ponto de entrada em UI. |
| `LNX-06` | Navegação pelo gerenciador de arquivos (Nautilus, Dolphin, Thunar) | **Viável por implementação local** | P1 | Etapa 07 | Funciona nativamente através de pastas de espelhos locais e pontos de montagem FUSE3. |
| `LNX-07` | Gerenciador de arquivos sincronizar emblemas e menus de contexto | **Depende de investigação adicional** | P2 | Etapa 08 | Requer plug-ins específicos de DE opcionais (extensão Nautilus, Dolphin KFileItemAction, Thunar Custom Actions) falando com o daemon sobre o D-Bus. |
| `LNX-08` | CLI para automação e diagnósticos | **Viável por implementação local** | P1 | Etapa 08 | `clap` baseado `clonedrive-cli` com saída `--json` e diagnósticos de DB offline. |
| `LNX-09` | Pacote: RPM (Fedora), DEB, AUR | **Viável por implementação local** | P1 | Etapa 10 | Pacotes nativos agrupando unidade `systemd --user`, `.desktop`, ícones, manipulador MIME. |
| `LNX-10` | Pacote: AppImage | **Parcialmente viável** | P2 | Etapa 10 | Viável para GUI/daemon portátil, com ressalvas em torno de registro `systemd --user` e ninho de FUSE dentro-AppImage. |
| `LNX-11` | Pacote: Flatpak | **Limitado ou indisponível** | P3 | Etapa 10 | Blocos de sandbox de Flatpak rígidos `/dev/fuse` e `fusermount3`; diferido para avaliação pós-v1.0 (potencialmente cliente somente para GUI). |

---

## 3. Estatísticas de Resumo da Paridade Verificadas (66 Capacidades)

| Classificação | Total | P0 | P1 | P2 | P3 |
|---|---:|---:|---:|---:|---:|
| **Viável pela API pública** (Totalmente viável) | **17** | 12 | 5 | 0 | 0 |
| **Viável por implementação local** (Totalmente viável) | **30** | 16 | 14 | 0 | 0 |
| **Parcialmente viável** | **10** | 5 | 3 | 2 | 0 |
| **Depende de investigação adicional** | **4** | 0 | 2 | 2 | 0 |
| **Limitado ou indisponível** | **5** | 0 | 0 | 1 | 4 |
| **Capacidades Total Avaliadas** | **66** | **33** | **24** | **5** | **4** |

### Distribuição de Viabilidade P0 e P1 explícita
- **P0 (33 capacidades essenciais obrigatórias):**
  - **28 Totalmente viável** (`12` via API pública + `16` via Implementação Local).
  - **5 Parcialmente viável** (`FM-13` Workspace export limites, `SYNC-08` não atômico `headRevisionId` mitigação TOCTOU, `SYNC-10` desambiguação de nome de irmão duplicado, `XFER-08` somente binário checksums, `LNX-01` AccessKit Wayland CPU perfilação / gating).
  - **0 Dependente de uma investigação posterior**, **0 Limitado ou Indisponível**.
- **P1 (24 capacidades de paridade obrigatórias):**
  - **19 Totalmente viável** (`5` via API pública + `14` via Implementação Local).
  - **3 Parcialmente viável** (`VFS-04` assync FUSE write-back e local-only `flock`, `VFS-07` Workspace stubs MIME registry, `LNX-05` GNOME bandeja dependência extensão).
  - **2 Dependente de Investigação Adicional** (`VFS-03` Btrfs/ext4 validação esparse holle-punching, `VFS-08` simultânea open-handle / editor save FUSE semântica).
  - **0 Limitado ou Indisponível**.
- **P2 (5 melhorias):** `2` parcialmente viável (`FM-15`, `LNX-10`), `2` dependente de investigação adicional (`AUTH-08` pendente classificação Google OAuth/CASA, extensões `LNX-07` DE emblema), `1` limitada ou indisponível (`SYNC-04` empurrar webhooks).
- **P3 (4 itens fora do escopo):** `4` Limitado ou Indisponível (`FM-14`, `SYNC-13`, `SYNC-14`, `LNX-11`).
