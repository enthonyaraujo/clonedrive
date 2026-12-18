# Análise de Viabilidade e Restrição da API Google Drive v3

[Original em inglês](../../research/GOOGLE_API_FEASIBILITY.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento (Revisão Refinada)
**Data:** 2026-12-08
**Alvo da API:** Google Drive API v3 (`https://www.googleapis.com/drive/v3`, `https://www.googleapis.com/upload/drive/v3`)
**Situação:** Refinado para a Fase 00

---

## 1. Objetivo

Este documento avalia o **totalmente viável**, **parcialmente viável**, **dependente de uma investigação posterior**, or **limitado/indisponível** ao construir um cliente de desktop Linux de código aberto que se comunica **diretamente** com o público Google Drive API v3 sem qualquer servidor intermediário ou protocolos privados proprietários.

Cada reclamação é classificada em **Fatos da API verificados**, **Restrições Técnicas e Solução**, **Riscos regulamentares/OAuth**, **Decisões de Arquitetura**.

---

## 2. OAuth 2.0, Âmbitos restritos, modo pessoal e verificação CASA

### 2.1. Fatos verificados (Política Oficial de Verificação do Google OAuth e Espaço de Trabalho)

| Âmbito de aplicativo | Classificação | Capacidade | Carga de verificação (produção pública) |
|---|---|---|---|
| `https://www.googleapis.com/auth/drive` | **Restrito** | Acesso completo de leitura/escrita/delete/compartilhamento de todos os arquivos e unidades compartilhadas | Requer verificação do aplicativo do Google OAuth + justificação do escopo restrito + classificação da avaliação de segurança pelo Google (framework CASA, quando aplicável) |
| `https://www.googleapis.com/auth/drive.readonly` | **Restrito** | Acesso somente para leitura a todos os arquivos e metadados | O mesmo processo de verificação do âmbito restrito |
| `https://www.googleapis.com/auth/drive.file` | **Não sensível** | Acesso SOMENTE aos arquivos criados por ou explicitamente abertos com o aplicativo via Picker | Verificação padrão da aplicativo (sem o âmbito restrito CASA); **incompatível com espelhamento/streaming completo da unidade** |
| `https://www.googleapis.com/auth/drive.metadata.readonly` | **Restrito** | Apenas listagem de metadados | Processo de verificação do âmbito restrito |

- **Fluxo de autenticação nativo da área de trabalho:** O Google requer aplicativos instalados/desktop para autenticar através do **navegador padrão do sistema** usando **Fluxo de código de autorização OAuth 2.0 com PKCE (S256)** e a **Reencaminhar IP em loopback** (`http://127.0.0.1:<ephemeral-port>/callback`). WebViews incorporados e o fluxo desactualizado OOB (`urn:ietf:wg:oauth:2.0:oob`) estão bloqueados.
- **Modo pessoal / Teste (Desenvolvimento Individual e Uso Pessoal):**
  - De acordo com as regras da tela do Google OAuth, mantendo um projeto individual do Google Cloud **Teste** status de publicação (ou se enquadrando no explícito do Google **Uso pessoal** exceção para ferramentas usadas apenas pelo proprietário ou uma pequena lista de permissão de até 100 usuários de teste) **não requer verificação pública da aplicativo OAuth nem uma avaliação de segurança CASA**, mesmo ao solicitar `auth/drive`.
  - **Caveat operacional chave do modo de ensaio:** Atualizar tokens emitidos para aplicativos externos no status do `Testing` normalmente expirar após **7 dias**, requerendo re-autenticação periódica a menos que o projeto seja movido para a Produção ou pertença a uma organização interna do Google Workspace.
- **Arquitetura Local vs. Classificação do nível CASA (não pré-assumir um nível):**
  - A política de escopo restrito da Google vincula terceiros obrigatórios **Avaliação de segurança de aplicativos em nuvem (CASA)** avaliações (construídas na OWASP ASVS, abrangendo o nível 1, o nível 2 e o nível 3) para aplicativos que solicitam âmbitos restritos — particularmente quando os dados do usuário são acessados de ou transmitidos através de servidores de terceiros.
  - Porque o nosso cliente é... **100% local no dispositivo do usuário com zero servidores de desenvolvimento/terceiros**, como a revisão de confiança e segurança da Google classifica um binário de desktop de código aberto distribuído publicamente (por exemplo, se uma isenção se aplica ou se a CASA Tier 1, Tier 2, ou Tier 3 é mandatada) **não pode ser assumido antecipadamente** e é **apenas confirmado oficialmente pela Google durante a revisão formal de verificação do OAuth**.
- **Segredo do Cliente nos repositórios de código aberto:** A codificação de um Google OAuth `client_secret` em código fonte público é insegura e operacionalmente frágil.
- **2026 Ecossistema Precedente (observado no `rclone v1.75.2`) local:** A infraestrutura do Rclone Drive informa explicitamente aos usuários que seu `client_id` compartilhado está sendo aposentado durante 2026, direcionando os usuários a criar suas próprias credenciais do Google Cloud OAuth.

### 2.2. Decisão de Arquitetura (AD-API-01: Modo pessoal + BYOC Primeiro, Verificação Pública diferida)

1. **Modo A — Modo pessoal / Teste (fase 02, desenvolvimento individual e auto-uso):**
   - Documentado como o desenvolvimento padrão e configuração de uso pessoal usando o próprio cliente do desenvolvedor Google Cloud Desktop OAuth no modo `Testing` (claramente surfaceing o comportamento de expiração de atualização de 7 dias e gracioso reautth UX).
2. **Modo B — Traga suas próprias credenciais (BYOC, P0 na fase 02):**
   - Configuração guiada em GUI e CLI permitindo que qualquer usuário final forneça seu próprio Google Cloud Console Desktop OAuth `client_id` (e `client_secret`) opcional, armazenado exclusivamente em Secret Service (`oo7`). Garante infraestrutura de terceiros zero, quotas de API isoladas por usuário e funcionalidade de escopo restrito completa imediatamente.
3. **Modo C — Credenciais oficiais do projeto verificados (Stage 10 Investigation e Release Gate, `AUTH-08`):**
   - Classificado como **Depende de investigação adicional** até apresentação formal à verificação do Google OAuth. Credenciais padrão agrupados podem ser enviados somente após o Google concluir a revisão formal e confirmar os requisitos exatos de verificação/CASA (nenhuma camada CASA é assumida como confirmado anteriormente).
   - Nunca extraia, empreste ou imponha credenciais ou usuários do Google Drive para Desktop, Rclone ou qualquer cliente de terceiros.

---

## 3. Cotas, Níveis de Uso e Limites de Taxa

### 3.1. Fatos Verificados

- **Níveis de Uso (Standard vs. Escalado:** APIs do Google Workspace organizam projetos em um free **Nível Padrão** (por omissão, sujeito a licenças de utilização publicadas) e a uma facturação ligada **Nível Escalado** para aplicativos de alto volume.
- **Limites de quota e taxa:** Pedidos de consumo dependente do método **unidades de quota** (linhas de base típicas publicadas ~1,000,000 unidades de cota/minuto por projeto e ~325,000 unidades de cota/minuto por usuário, aplicadas dinamicamente pelo Google).
- **Limites de transferência:**
  - Tamanho máximo do arquivo binário único: **5 TB** (documentado).
  - Rodando teto de upload 24 horas por usuário: **~750 GB/dia** (empiricamente estabelecido em Drive ops e Rclone; Os uploads ativos terminam enquanto novos uploads falham com erros de limite de taxa/upload).
  - Rodando teto de download 24 horas por usuário: **~10 TB/dia** (empiricamente estabelecido).
- **Sinais de limitação de velocidade:** HTTP `429 Too Many Requests` e HTTP `403 Forbidden` (`rateLimitExceeded`, `userRateLimitExceeded`, `sharingRateLimitExceeded`, `quotaExceeded`).

### 3.2. Decisão de arquitectura (AD-API-02: Adaptive Pacer e Quota Conservation)

- Aplicar a **pacer adaptativo por conta** dentro do `crates/drive-api`:
  - Pacitação inicial do token-bucket (restaurante configurável + espaçamento mínimo).
  - **Retrocesso exponencial truncado com jitter completo** no `429`, respostas retráteis `403` e `5xx` (honrando `Retry-After`).
  - Sinal de contrapressão em toda a conta que estrangula trabalhadores simultâneos quando a taxa limita o fogo.
  - Detecção explícita do teto de upload de 750 GB/dia -> pausar fila de upload graciosamente com notificação de usuário acionável em vez de tentar de novo indefinidamente.
- Sempre passe máscaras de resposta parcial `fields=...` mínimas em cada solicitação de API.

---

## 4. Alterar a Detecção (`changes.list`) sem Servidores Intermediários

### 4.1. Fatos Verificados

- **Mecanismo de Sincronização Incremental:** `GET /drive/v3/changes` usando cursores `pageToken` opacos semeados via `GET /drive/v3/changes/startPageToken`.
- **Isolamento do cursor por condução:** `My Drive` e **cada unidade compartilhada** manter fluxos de mudança independentes (`driveId` + `supportsAllDrives=true` + `includeItemsFromAllDrives=true`).
- **Limitação das Notificações (`changes.watch`):** Requer um endpoint HTTPS webhook acessível publicamente com verificação de domínio. Porque o nosso produto proíbe estritamente os servidores intermediários, **direto Google push webhooks não estão disponíveis** (`SYNC-04`: Limitado ou Indisponível).
- **Semântica do `removed: true`:** Indica a exclusão permanente, sair do âmbito de aplicativo ou o acesso ao compartilhamento revogado; arquivos destruídos normalmente chegam com `removed=false` e `file.trashed=true`.

### 4.2. Decisão de Arquitetura (AD-API-03: Adaptive Smart Polling)

- Poll `changes.list` adaptativamente por conta e por unidade compartilhada subscrita (ativa 30-60s; Retrocesso inactivo 2-5 min; gatilho imediato no wake via `PrepareForSleep(false)`, rede de reconectar, foco/refresh GUI ou verificação pré-upload).
- Persista `startPageToken` atomicamente no SQLite **apenas após** todas as alterações nessa página são aplicadas de forma duradoura.

---

## 5. Transferências e Protocolo de Envio Resumível

### 5.1. Fatos Verificados

- **Modos de Envio:** `media`, `multipart` (`<= 5 MiB`) e `resumable` (sessão bifásica retornando `Location` URI).
- **Regras de Chunk Resumíveis:**
  - Cada pedaço, exceto o último **Deve ser um múltiplo de 256 KiB (bytes 262,144)**.
  - Tamanho padrão do bloco: **8 MiB** (potência configurável de 2 de 256 KiB a 64 MiB).
  - Recuperação de deslocamento após a interrupção: `PUT <session_uri>` com `Content-Length: 0` e `Content-Range: bytes */<total_size>` -> `308 Resume Incomplete` com `Range: bytes=0-<last_byte>` (sessões expiram após ~1 semana).
- **Downloads:** Arquivos binários usam `GET /drive/v3/files/{fileId}?alt=media&supportsAllDrives=true` com suporte HTTP `Range`. Arquivos com Malware devolvem `403 cannotDownloadAbusiveFile` a menos que o usuário explicitamente consente (`acknowledgeAbuse=true`, nunca habilitado automaticamente).

---

## 6. Concurrência, Não-Atomicidade do `headRevisionId` e Estratégia Conservadora de Conflitos

### 6.1. Fatos verificados e prova de não-atomicidade

- **Códigos de verificação fornecidos pela API:** Arquivos binários expõem `sha256Checksum`, `sha1Checksum` e `md5Checksum`. Documentos nativos do Google Workspace, atalhos e pastas têm **nenhuma verificação de conteúdo do lado do servidor** (`null`).
- **Ausência de Gravações Condicionadas Obrigadas pelo Servidor (`If-Match`):** A API Google Drive v3 `files.update` faz **não** aplicar bloqueios otimistas condicionais `If-Match` / `ETag`. Os uploads simultâneos têm sucesso como últimos write-wins, criando uma nova revisão de cabeça enquanto empurram a gravação concorrente anterior para o histórico de revisão.
- **Não-Atomicidade explícita da verificação do `headRevisionId` pré-voo:** Verificar o `headRevisionId` remoto antes de chamar o `files.update` **NÃO garante a atomidade**. Entre timestamp $t_0$ (pré-voo `files.get`) e timestamp $t_1$ (commit final do bloco do `files.update`), outro cliente ou editor web pode commit revisão $R_{\text{concurrent}}$. Consequentemente, uma janela de corrida TOCTOU (Time-of-Check to Time-of-Use) sempre existe no Google Drive API v3.

### 6.2. Decisão de Arquitetura (AD-API-04: Conservadora Preservação da Versão Multifase)

Porque a atomicidade não pode ser forçada servidor-lado, o nosso motor de sincronização DEVE implementar um **protocolo de preservação de versão conservadora de quatro camadas**:

1. **Camada 1 — Detecção de Divergência Pré-Voo (Antes do Envio):**
   - Obter metadados remotos atuais (`headRevisionId`, `modifiedTime`, `sha256Checksum`, `md5Checksum`, `trashed`, `version`).
   - Compare com SQLite `base_remote_head_rev` e `base_remote_checksum`.
   - Se o comando já divergiu (`remote.headRevisionId != base.headRevisionId` ou `trashed=true`), **abortar imediatamente o `files.update` no local**, preservar as mudanças locais em uma cópia determinística de conflito, puxar o estado remoto, e salvar um conflito não resolvido.
2. **Camada 2 — Verificação da linha de revisão pós-carregamento (detecção TOCTOU):**
   - Imediatamente após o `files.update` retornar o `new_head_rev`, inspecione o histórico de revisão do arquivo via `revisions.list` (verificando a revisão imediatamente anterior ao `new_head_rev`).
   - **Linha limpa:** Se o antecessor imediato é igual a `base_remote_head_rev`, nenhuma gravação simultânea ocorreu durante a janela `[t_0, t_1]` -> verificar o estado de verificação retornado e enviar SQLite estado base de forma limpa.
   - **Raça concomitante detectada (`predecessor != base_remote_head_rev`):** Uma gravação remota simultânea $R_{\text{concurrent}}$ pousou durante nossa janela de upload! Activar imediatamente **Recuperação de Raça Conservadora**:
     - Baixe $R_{\text{concurrent}}$ via `revisions.get(alt=media)` (quando binário e legível) em uma cópia de conflito determinística `<stem> (remote concurrent conflict YYYY-MM-DD HH-MM-SS)<ext>`, OU se bytes de revisão não estiverem disponíveis/restritos, registre um alerta de conflito de alta prioridade referenciando ambos IDs de revisão.
     - Solicitar `revisions.update(keepForever=true)` em $R_{\text{concurrent}}$ onde suportado por recursos de arquivos/quota (nunca silenciosamente permitindo que poda automática de revisão de 30 dias para destruir uma versão raced sem notificar o usuário).
     - Grave o evento na tabela `conflicts` e superficie uma notificação acionável na GUI/CLI.
3. **Camada 3 — Retorno conservador sobre a ambiguidade da rede:**
   - Se a falha de rede ocorrer após a transmissão do bloco final de upload e a resposta `files.update` for perdida, consulte o status da sessão reutilizável (`Content-Range: bytes */<total>`) E `revisions.list` antes de tentar novamente. Se o estado permanecer ambíguo (por exemplo, o `404`/`410` expirado da sessão e o checksum da cabeça diferem do `base` e do `local`), **nunca sobrepor cegamente** — upload sob um nome de arquivo com conflito e notificação do usuário.
4. **Camada 4 — Política de História Não Destrutiva:**
   - Nunca apague revisões históricas automaticamente; nunca solte edições locais não sincronizadas sob qualquer caminho de erro.

---

## 7. Google Workspace Native Document Export Limitations e Non-POSIX Semântica

### 7.1. Análise revisada dos limites de exportação do espaço de trabalho (`FM-13`)

- **Capa do `files.export` documentada:** O `GET /drive/v3/files/{fileId}/export` impõe um duro **10 MiB** limite de tamanho de saída exportado (`403 exportSizeLimitExceeded` / `400`).
- **Limites realistas do `exportLinks` (sem assunção universal do bypass):**
  - Embora o `file.exportLinks[mimeType]` (obtido via `files.get(fields="exportLinks")`) seja amplamente observado para permitir exportações que excedam o limite máximo de 10 MiB `files.export`, **O `exportLinks` NÃO elimina universalmente as limitações de exportação do servidor do Google.**
  - Restrições e modos de falha conhecidos do `exportLinks`:
    1. **Tamanho/complexidade/limites de tempo- limite do servidor não documentado** ainda se aplica durante a renderização/conversão dinâmica do Google (placas muito grandes, slides/Docs pesados de mídia ainda podem falhar com HTTP `403`, `404`, `500`, `504`, ou conversões truncadas).
    2. **Autenticação e redirecionamento da fragilidade:** Endpoints de exportação centrados na Web podem rejeitar solicitações somente para o portador sob certas políticas de domínio do Workspace ou retornar redirecionamentos de login/erro HTML em vez de cargas binárias — nosso cliente DEVE validar `Content-Type` e rejeitar páginas de erro HTML em vez de salvar arquivos corrompidos!
    3. **Tipos de espaço de trabalho não exportáveis:** O Google Forms, Sites, Mapas, Jamboard/Shortcuts e Apps Script não podem ser exportados via `files.export` ou `exportLinks`.
    4. **Conversão de perdas:** O `.gdoc` -> `.docx` -> `.gdoc` pode alterar a formatação, comentários e aplicativos incorporados.
- **Estratégia Arquitectónica (`AD-API-05`):**
  - Trate os arquivos do Google Workspace principalmente como **Documentos em nuvem abertos pelo navegador** (por meio de cortes leves apenas para leitura `.gdoc`/`.gsheet`/`.gslides` ou `.desktop` que apontem para `webViewLink`) validado.
  - Fornecer explicitamente sob demanda **Exportar** usando o `files.export` primeiro, voltando ao streaming autenticado GET no `exportLinks` como um **Retalho do melhor esforço** (validando `Content-Type` e streaming para o disco sem buffer RAM). Se a conversão do lado do servidor ainda falhar, surja uma oferta de erro honesta e acionável para abrir o documento diretamente no navegador para exportação nativa do Google Workspace.

### 7.2. Outros Resumo Semântico Não Posix

| Concepção de Acionamento | Comportamento da API v3 | Estratégia Arquitectónica |
|---|---|---|
| **Duplicar nomes** | Múltiplos irmãos podem compartilhar `name` idêntico; identidade é `fileId`. | Estado interno da âncora pelo `fileId`; deterministicamente desambiguar colisões de irmãos locais (`<stem> (id-<short>).<ext>`) e persistir o mapeamento no SQLite (`SYNC-10`: parcialmente viável). |
| **Caracteres POSIX Ilegais** | Nomes remotos podem conter `/`, `\0`, `.`, `..`. | Sanitar/escapar deterministicamente na materialização local; armazenar o `name` remoto na SQLite; Rejeitar estritamente a travessia. |
| **Atalhos** | `application/vnd.google-apps.shortcut` + `shortcutDetails.targetId`; pode balançar ou pedalar. | Manter a guarda de ciclo do antepassado `fileId`; Alvos de superfície suspensos claramente. |
| **Unidades Compartilhadas** | Raízes separadas (`drives.list`), `capabilities.*` distintos, fichas `changes.list` por unidade. | Suporte de primeira classe via `supportsAllDrives=true` e `includeItemsFromAllDrives=true`. |
| **Lixeira vs. Apagar** | `files.update(trashed=true)` recuperável 30 dias; `files.delete` permanente. | Sincronizar as exclusões do e FUSE SEMPRE mova para o Lixeira; apagar permanente reservado estritamente para a ação de visão de Lixeira confirmada. |
| **Tab Computadores / Fechaduras de escritório em tempo real** | Mecanismos não públicos proprietários. | Classificado como **Limitado ou indisponível** (`SYNC-13`, `SYNC-14`); Nunca me enganei. |

---

## 8. Veredicto de viabilidade (Nunciado)

- **Núcleo totalmente viável:** Autenticação via loopback PKCE + BYOC/Modo pessoal, arquivo Drive v3 CRUD, unidades compartilhadas, transferências resumidas em blocos, ritmo adaptativo, votação incremental `changes.list`, persistência de estado / cache SQLite WAL e navegação somente leitura FUSE3 são **totalmente viável** usando APIs públicas e primitivos padrão do Linux.
- **Parcialmente viável (Requisito de Mitigações Conservadoras de Engenharia):** Atomicidade de conflito concomitante (`headRevisionId` TOCTOU -> linhagem de revisão pós-upload + cópias de conflito), exportação de documento de espaço de trabalho (`files.export` 10 MiB limit + best-effort `exportLinks` + fallback do navegador), nomes de irmãos remotos duplicados, checksums somente binários, semântica de write-back FUSE, stubs `.gdoc`, bandeja do sistema GNOME (dependência de extensão SNI) e comportamento de CPU `egui` + AccessKit GNOME Wayland.
- **Depende de investigação adicional:** Btrfs/ext4 sparse-file hole-punching (`VFS-03`), FUSE open-handle/safe-save concurrence (`VFS-08`), gerenciador de arquivos plug-ins de sincronização emblemático (`LNX-07`) e verificação oficial compartilhada OAuth Client ID/CASA tier classification (`AUTH-08`).
- **Limitado ou Indisponível (Transparentemente Fora do Escopo):** Servidores Google push webhooks (`SYNC-04`), edição offline nativa do Google Docs (`FM-14`), registro oficial da guia "Computadores" (`SYNC-13`), bloqueios de co-edição do Office em tempo real (`SYNC-14`) e FUSE montados no host dentro de caixas de areia rígidas do Flatpak (`LNX-11`).
