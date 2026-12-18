# Arquitetura de segurança e modelo de ameaça STRIDE

[Original em inglês](../../security/THREAT_MODEL.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Âmbito:** Cliente de área de trabalho completo (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`, FUSE3 mount, SQLite state, OAuth 2.0 flow, D-Bus IPC)
**Situação:** Projeto para aprovação da fase 00

---

## 1. Postura de segurança e Invariantes de tempo de projeto

Segurança e integridade de dados são invariantes arquitetônicos fundamentais, nunca pós-hoc patches:
- **Servidores Intermediários Zero:** Arquivos de usuário e tokens OAuth NUNCA transitam por qualquer servidor proxy controlado pelo desenvolvedor ou por terceiros.
- **Execução sem privilégios:** Cada binário roda estritamente como o usuário Linux não-root logado; nenhum binário personalizado do `setuid`, nenhum módulo personalizado do kernel.
- **Preservação de dados acima de tudo:** Nunca descarte modificações locais não sincronizadas; nunca tome decisões destrutivas remotas/locais apenas a partir de datas de modificação (`mtime`).
- **Menor Privilégio e Higiene Secreta:** Zero arquivos token de plaintext no disco, registro secreto zero, permissões `0700` estritas em diretórios de estado/cache/runtime.

---

## 2. Limites de ativos e confiança protegidos

### 2.1. Ativo Crítico
1. **Arquivos de usuário (Local e Cloud):** Confidencialidade, integridade e disponibilidade de documentos pessoais/empresas em todas as contas.
2. **Credenciais do OAuth:** Acesse tokens, refresque tokens e BYOC `client_secret` fornecido pelo usuário.
3. **& Cache de metadados locais:** Nomes de arquivos, hierarquias de pastas, permissões de compartilhamento, blobs de arquivos em cache e estado de sincronização no SQLite.
4. **Sincronizar estado de integridade:** Cursores `startPageToken`, instantâneos `headRevisionId`, e periódicos de transferência/sincronização pendentes.

### 2.2. Limites de Confiança

```mermaid
flowchart LR
    subgraph TB1["Boundary 1: External Network / Google Cloud"]
        G["Google OAuth & Drive API v3\n(Untrusted Network Path -> TLS 1.3)"]
    end

    subgraph TB2["Boundary 2: Local User Processes (Same UID)"]
        B["System Browser\n(Loopback OAuth Redirect)"]
        GUI["clonedrive-gui & CLI\n(D-Bus Clients)"]
        APPS["Arbitrary Local Apps\n(Accessing FUSE & Mirror Dirs)"]
    end

    subgraph TB3["Boundary 3: Daemon Core (clonedrived)"]
        D["Auth | API | Sync | Transfer | FUSE | Storage"]
    end

    subgraph TB4["Boundary 4: OS Secret & Kernel Services"]
        SS["Secret Service (oo7)"]
        K["Linux Kernel (/dev/fuse, inotify, VFS)"]
    end

    G <-->|"HTTPS (rustls)"| D
    B -->|"127.0.0.1 Ephemeral HTTP"| D
    GUI <-->|"Session D-Bus"| D
    APPS <-->|"POSIX I/O"| K
    K <--> D
    D <-->|"Session D-Bus"| SS
```

---

## 3. Catálogo de Ameaças E Mitigações Obrigatórias STRIDE

### 3.1. Spoofing (Autenticação e Identidade)

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-S01** | **Intercepção do código de autorização OAuth / CSRF** no redirecionamento de loopback | Alta | Enforce o PKCE (`S256` com verificador CSPRNG >=32-byte), criptográfico de 256 bits `state` nonce verificado em tempo constante, vincular o ouvinte loopback estritamente ao `127.0.0.1:<ephemeral>` (nunca `0.0.0.0`), desligamento de uso único após o primeiro callback válido ou tempo limite 180s. |
| **T-S02** | **Processo Local Malicioso / Personagem do Cliente Oficial do Google** | Alta | Nunca imite o Google Drive para Agentes de Usuário do Desktop ou extraia credenciais OAuth de terceiros. Session D-Bus restringe IPC a processos do mesmo UID; nunca expor fichas sobre o D-Bus. |
| **T-S03** | **Diminuição do grau MITM / TLS** no Google API endpoints | Alta | TLS rígido 1.2+/1.3 via `rustls` com sistema verificado/Raiz WebPKI CAs; zero "aceitar certificados inválidos" bandeiras de execução; execute HTTPS-somente para todos os URIs de sessão de unidade e resumido (rejeitar redirecionamentos `http://` ou cabeçalhos de sessão `Location`). |

### 3.2. Tamperamento (dados, sistema de arquivos e integridade do estado)

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-T01** | **Caminho Traversal via nomes de arquivos remotos maliciosos** (por exemplo, `../../.bashrc`, `/` incorporado ou `\0`, `.` / `..`) | Crítico | Trate cada `name` remoto da API do Google Drive como **Entrada não confiável**. Rejeitar/sanitizar `/`, `\0`, caracteres de controle, `.`, `..` e anomalias de início/trailamento; canonicalize caminhos alvo e assevere contenção estrita dentro da raiz de sincronização configurada antes de cada abertura/escrita/desligação. |
| **T-T02** | **Fugir do Simlink / Ataques TOCTOU** nas pastas de espelhos locais | Crítico | Nunca siga as conexões simbólicas que apontam para fora da raiz de sincronização. Abrir arquivos com `O_NOFOLLOW` onde suportado (resolução relativa do `openat`); política de link simbólico padrão = **ignorar com aviso** (nunca envie arquivos de destino arbitrários como `/etc/shadow` ou `~/.ssh/id_rsa` apontados por um link simbólico!). |
| **T-T03** | **Sobreposição remota silenciosa / corrida TOCTOU (o drive não tem `If-Match`) atômico** | Alta | Como a verificação do `headRevisionId` pré-voo não é atômica (janela de corrida TOCTOU entre check e upload commit), faça cumprir **proteção conservadora em duas fases**: (1) `headRevisionId` de pré-voo + verificação da soma de verificação abortando in-place sobrescrita em divergência conhecida; (2) **verificação da linhagem `revisions.list` pós-carregamento** detectando erros simultâneos invisíveis durante o upload, baixando a revisão raced como uma cópia de conflito preservada, solicitando `keepForever=true` onde suportado, e nunca carregando cegamente na ambiguidade da rede. |
| **T-T04** | **Gravações parciais corrompidas / Interrupção do meio de transferência / SQLite- Disk Split-Brain** | Alta | Execute o protocolo formal de 4 fases do `storage_journal` (`preparing` -> `staged` -> `committed` -> `cleaning`): fluxo para o mesmo sistema de estadiamento `.part` -> verificar SHA-256/MD5 -> `fsync(file)` -> `rename` atômico -> `fsync(parent_dir)` -> SQLite WAL commit (`synchronous=FULL` em transições de diário), emparelhado com a startup idempotent `recover_storage_state()`. |
| **T-T05** | **Corrupção local do bloco de cache, Faltando Bloco Sujo, ou Bit Rot** | Médio | Salvar o `verified_sha256` no `cache_entries`; verificar blobs sujos na inicialização e antes do upload; em caso de incompatibilidade para bolhas limpas, quarentena/evict através de despejo bifásico e reidratação; nos blobs corrompidos ou ausentes do `dirty=1`, parar o upload imediatamente, colocar em quarentena quaisquer bytes órfãos e alertar o usuário (nunca fabricar upload vazio). |
| **T-T06** | **Duplicar nomes de arquivos remotos Causando o Clobber Local** | Alta | Âncora todo o estado interno pelo `file_id`, nunca caminho string. Deterministicamente desambiguar colisões de irmãos (`<stem> (id-<short>).<ext>`) e persistir mapeamento no SQLite. |

### 3.3. Repúdio e Auditabilidade

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-R01** | **Inexplicável Sincronização Deleções ou Conflitos** | Médio | Grave eventos de auditoria estruturados, apenas locais no SQLite/journald para cada conflito, gatilho de porta de remoção em massa, ação de lixeira e link/desligação de conta (apenas metadados, conteúdo de arquivo zero ou segredos). |

### 3.4. Divulgação de Informação (Privacidade e Proteção Secreta)

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-I01** | **OAuth Tokens / Segredos do Cliente Vazamento em Logs ou Crash Dumps** | Crítico | Quebrar os segredos no `secrecy::SecretString` (`zeroize` na gota). Implementar uma camada de redação `tracing` personalizada que tira `Authorization`, `Bearer`, `access_token`, `refresh_token`, `client_secret` e OAuth strings de consulta de retorno de chamadas (`code=`, `state=`) em todos os níveis de log, incluindo `TRACE`. |
| **T-I02** | **Armazenamento de Token de Texto Simples no Disco** | Crítico | Salvar todos os símbolos estritamente no Secret Service (`oo7`). Se o Secret Service não estiver disponível (por exemplo, servidor sem interface gráfica sem daemon de keyring), recuse o retorno silencioso do texto simples e requeira explicitamente a ação do usuário / portal criptografado ou falhe fechado. |
| **T-I03** | **Fuga de Dados de Conta Cruzada** | Alta | Por conta estrita SQLite DB, por conta diretório de cache (`0700`), por conta diretório de montagem, por conta provedor de HTTP `reqwest::Client` / token e `account_id` explícito scoping em cada caminho de objeto D-Bus. |
| **T-I04** | **Outros usuários locais lendo arquivos ou metadados em cache** | Médio | Crie todos os diretórios de configuração, estado, cache, tempo de execução e FUSE com permissões `0700` (e FUSE montados sem `allow_other` por padrão). |
| **T-I05** | **Arquivo Compartilhado Malicioso (`cannotDownloadAbusiveFile`)** | Médio | Nunca defina automaticamente o `acknowledgeAbuse=true`. Surface Aviso de malware do Google explicitamente e requerem op-in deliberado usuário por arquivo. |

### 3.5. Negação de Serviço (Disponibilidade e Exaustão de Recursos)

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-D01** | **Propagação em massa acidental ou maldosa** | Crítico | O disjuntor de descompressão em massa para a execução da sincronização quando as deleções planeadas excederem o limiar de segurança (>50 arquivos ou >20% da raiz) até confirmação explícita do usuário; Exclusões remotas por omissão **Lixeira**, nunca apagar permanentemente. |
| **T-D02** | **Ciclos de Atalho Causando Recursão Infinita Sincronização/FUSE** | Alta | A trilha visitou os ancestrais do `file_id` durante cada gráfico transversal; detectar e quebrar ciclos de atalhos de forma limpa com metadados de aviso. |
| **T-D03** | **Exaustão da quota API / Tempestade de repetição** | Alta | Por conta pacer adaptativo com backoff exponencial + jitter no `403`/`429`, além de explícita detecção de teto de upload de 750 GB/dia pausando a fila de upload. |
| **T-D04** | **Exaustão de disco (`ENOSPC`) via cache ou logs não ligados** | Alta | Cache de conteúdo LRU com tampa dura com guarda de espaço livre mínimo (`min_free_space_bytes`), cache de miniatura limitado, registros diagnósticos girados e pausa graciosa `ENOSPC` sem corromper SQLite WAL. |
| **T-D05** | **FUSE Deadlock / Stale Mount Hang** | Médio | Isolar os tópicos de trabalho FUSE do Tokio; execute os intervalos de tempo limite HTTP na hidratação do FUSE; recuperar automaticamente as montagens do `ENOTCONN` ao reiniciar. |
| **T-D06** | **Bomba Zip/Exportar ou Exportação de Documentos Nativos** | Médio | Forçar a transmissão de mensagens para o disco com verificações de espaço em disco durante os downloads do `files.export` / `exportLinks` — nunca buffer exportou documentos para RAM. |

### 3.6. Elevação de Privilégio e Cadeia de Abastecimento

| ID | Ameaça | Severidade | Mitigação obrigatória |
|---|---|---|---|
| **T-E01** | **Plataforma Transitiva Transitiva Comprometida Rust / Dependença Vulnerável** | Alta | Pin `Cargo.lock`, faça vigorar `cargo-audit` e `cargo-deny` em CI em cada PR, minimize a contagem de engradados e as bandeiras de recursos, gere CycloneDX/SPDX SBOM para lançamentos. |
| **T-E02** | **Código Inseguro / Corrupção de Memória** | Médio | Espaço de trabalho `#![forbid(unsafe_code)]` em todas as caixas de aplicativos (exceção isolada somente se estritamente necessário para embalagens de baixo nível de Linux syscall no `storage`/`filesystem`, cada justificado e auditado). |
| **T-E03** | **Injecção de Shell via lançamento do navegador ou `.gdoc` Stub Open** | Alta | O Validate `webViewLink` começa estritamente com `https://docs.google.com/` ou `https://drive.google.com/` (ou lista de allowlists de host validadas do `https://` Drive) antes de passar através do `open` / XDG Portal (`OpenURI`), nunca interpolando em uma cadeia de shell. |

---

## 4. Lista de verificação de prontidão de avaliação do Google OAuth

Antes de qualquer lançamento público distribui pacotes de credenciais padrão OAuth (facultativo Stage 10 track — **Modo pessoal / de teste** e **BYOC** permanecer de primeira classe sem exigir credenciais centralizadas):
- [ ] **Sem nível de CASA pré-estabelecido:** Envie um dossiê de verificação formal do OAuth para o Google para obter classificação oficial (O Google determina se um cliente 100% local zero-servidor requer CASA e, em caso afirmativo, qual nível — Nível 1, nível 2, ou nível 3 — aplica- se).
- [ ] Diagrama de fluxo de dados do lado do cliente puro que prova zero desenvolvimento / armazenamento de backend de terceiros ou proxy de dados restritos do usuário.
- [ ] Published Privacy Policy e Terms of Service compliance with Google API Services User Data Policy (Requisitos de Uso Limitado).
- [ ] Zero resultados críticos/altos no `cargo-audit`, `cargo-deny` e análise estática (SAST/SCA).
- [ ] Armazenamento de token criptografado verificado (`oo7` / Secret Service) e aplicativo de TLS 1.2+/1.3 (`rustls`).
- [ ] Política de divulgação de vulnerabilidade documentada (`SECURITY.md`) e artefatos de liberação assinados (checksums + GPG/Sigstore).
