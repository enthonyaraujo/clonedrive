# Estratégia de Teste e Verificação

[Original em inglês](../TEST_STRATEGY.md) · [Documentação em português](README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Situação:** Projeto para aprovação da fase 00

> **Regra principal:** Nenhum componente crítico do motor de sincronização, do motor de transferência, da camada de armazenamento ou do subsistema FUSE pode ser marcado completo sem provas de ensaio automáticas e reprodutíveis. A funcionalidade simulada zero pode ser apresentada como funcionando.

---

## 1. Camadas de Teste da Pirâmide e Automação

| Camada | Ferramentas e Framework | Cadence de Execução | Âmbito de aplicativo |
|---|---|---|---|
| **L1 — Testes unitários** | `cargo test` | Cada persistência e PR (CI) | Lógica de domínio, higienização de caminho, desambiguação duplicada, validação PKCE/estado, matemática de faixa de blocos, backoff pacer, regras de conflito, consultas SQLite / migrações. |
| **L2 — Testes baseados em propriedades** | `proptest` | Cada PR (IC) | 3-way sync reconciliants (comutatividade, perda de dados local silenciosa zero, idempotência entre sequências aleatórias de eventos), caminho sanitizer fuzzing, sparse hidratação bitmap álgebra. |
| **L3 — Testes de API de e Mock de Contrato** | `wiremock` + servidor HTTP falso personalizado Google Drive v3 | Cada PR (IC) | Fidelidade do protocolo da API v3 da unidade completa: upload resumido `308` currículo e alinhamento de blocos, `403`/`429` backoff, `5xx` repetições, token exchange/refresh races, `changes.list` pagination e Shared Drives, 10 MiB exportação fallback, nomes duplicados, atalhos. |
| **L4 — Testes de Injecção e Recuperação de Falhas** | `tokio` ganchos de falha, criança-processo `SIGKILL`, pequeno loopback `tmpfs`/`ext4` para `ENOSPC`, dispositivos de blob corrompidos | Cada PR (sob a forma de banho prolongado por noite) | Mid-transfer kill e reinicie a recuperação, consistência de falha de DB WAL, corrupção cache auto-cura, pausa graciosa de disco, disquete em massa disjuntor. |
| **L5 — Testes de Integração e Concorrencial FUSE** | O FUSE3 real sem privilégios é montado contra o servidor Fake Drive (`fuser` + `fusermount3`) | PR (host/runner Linux com `/dev/fuse`) e validação local do Fedora | Transmissão somente leitura, busca aleatória, simultânea aberta/leitura/escrita, renome-over-aberto (editor seguro-salvar), unlink-enquanto-aberto, recuperação de montagem estagnada. |
| **L6 — Testes vivos Google Drive E2E** | Teste sintético isolado Contas Google + pastas dedicadas de raspar | Manual / fechado por noite (nunca contas pessoais!) | Real OAuth atualização, real Drive v3 uploads/downloads/alterações/exportações/dirigíveis compartilhados verificação. |
| **L7 — Suíte de Performance e Análise** | `Criterion`, `perf`, `valgrind`, `heaptrack`, `hyperfine`, `pidstat` | Portões de distância (estágios 03, 05, 07, 09) | Valida os orçamentos no `docs/audits/PERFORMANCE_BASELINE.md`. |

---

## 2. Matriz obrigatória de cobertura de cenários (seção 10 Conformidade)

Cada um dos 16 cenários obrigatórios de resiliência e caso de borda DEVE ter um caso de teste automatizado explícito mapeado para uma caixa/suite antes do v1.0:

| ID | Cenário Obrigatório | Camada de Teste | Etapa- Alvo | Método de verificação do concreto |
|---|---|---|---|---|
| `TS-01` | **Pequenos e grandes arquivos** (0 B, 1 B, 4 KiB, 5 MiB limite, 256 KiB desalinhado, 1-2 GiB) | L1, L3, L6 | Fase 04 | Verificar multiparte vs. comutação reutilizável, exatamente SHA-256 correspondência, RSS plano durante 2 GiB fluxo. |
| `TS-02` | **Milhares de arquivos em uma única pasta** (por exemplo, irmãos 5,000–10,000) | L3, L5, L7 | Etapa 03, 05, 07 | Verifique `files.list` paginado, renderização de GUI virtualizada, planos de consulta de índice SQLite, latência FUSE `readdir`. |
| `TS-03` | **Hierarquias profundas de pastas** (20–50 níveis aninhados) | L2, L3, L5 | Etapa 05, 07 | Verifique o registro recursivo do `inotify`, o manuseio do comprimento do caminho, a busca do FUSE e o fluxo de pilha zero. |
| `TS-04` | **Duplicar nomes e caracteres especiais** (mesmo nome na mesma pasta, Unicode NFC/NFD, emojis, `/`, aspas, espaços, pontos finais) | L1, L2, L3 | Etapa 03, 05, 07 | Verifique a desambiguação determinística do `file_id`, renomeie fidelidade de ida e volta e o caminho zero. |
| `TS-05` | **Edições simultâneas de nuvem e locais (incluindo corrida de upload TOCTOU)** | L2, L3 | Fase 05 | Injectar tanto a divergência pré-voo como a colisão de revisão remota simultânea de carga média (anzol `fake_drive` TOCTOU); asseverar que a linhagem `revisions.list` pós-carga detecta a raça, preserva ambas as versões sem sobrescrever silenciosamente, e registra um conflito. |
| `TS-06` | **Perda de rede no meio da carga e no meio da descarga (incluindo resposta ambígua final)** | L3, L4 | Etapa 04, 05 | Soltar o soquete TCP no meio do cilindro E imediatamente após o bloco final antes de HTTP 200; assevere currículo do último envio reconhecido de 256 KiB block / `.part` byte offset, ou conservador de conflito-suffixed em ambiguidade não-resolvível. |
| `TS-07` | **Terminação forçada (`SIGKILL`) no meio da sincronização e entre a mudança de nome/SQLite** | L4 | Etapa 04, 05, 06 | Injectar o `SIGKILL` durante as fases do `storage_journal` (`preparing`, `staged`, pós-`rename` antes da autorização WAL e `cache_evict`); reinicie e assevere `recover_storage_state()` restaura SQLite completo <-> consistência do disco com perda de dados zero. |
| `TS-08` | **Recuperação de reinicialização do sistema** | L4, L5 | Etapa 07, 08 | Simular o estado persistente + ponto de montagem FUSE obsoleto através da inicialização fria do servidor; asseverar remount limpo e envios duplicados zero. |
| `TS-09` | **Disco cheio (`ENOSPC`)** | L4 | Fase 04, 06 | Montar um sistema de arquivos limitado por tamanho pequeno (imagem `tmpfs` ou loopback) para encenação/cache; Activar a transferência/sincronização; asseverar pausa limpa, corrupção SQLite zero, arquivos de destino truncados zero. |
| `TS-10` | **Credenciais expirados e revogados (incluindo o modo de teste 7 dias de validade)** | L3 | Fase 02, 04 | Mock `401 Unauthorized` e `invalid_grant`; asseverar atualização serializada única (sem atualizar tempestade) e transição de estado limpa re-auth na revogação sem limpar arquivos locais. |
| `TS-11` | **Limites de taxa de API e quotas diárias** (`403`/`429`, 750 GB/dia) | L3 | Fase 04 | Explosão de mock de `429` com `Retry-After` e `userRateLimitExceeded`; asseverar retrocesso do pacer adaptativo com jitter e pausa da fila graciosa no teto de upload. |
| `TS-12` | **Supressões em massa** | L2, L3 | Fase 05 | Excluir >50 arquivos remotamente ou localmente em uma explosão; Asseverar que a propagação dos blocos de segurança da Deleção em Massa é feita até confirmação explícita. |
| `TS-13` | **Cache corrupção e blob órfão / recuperação de blob sujo perdido** | L4 | Etapa 06, 07 | Inverter bytes em bolhas limpas e sujas em cache, apagar uma bolha física `dirty=1`, e soltar uma bolha órfã não rastreada no `blobs/`; asseverar blobs limpos auto-cura, faltando / corrupto sujo blobs parar upload e alerta usuário, e órfãos quarentena com segurança. |
| `TS-14` | **Operações simultâneas** (Ops paralelos, leituras/escritas do FUSE e ciclo de sincronização) | L3, L4, L5 | Etapa 05, 07 | Arreios de tensão multi-threaded executando leituras simultâneas, escreve, renomeia e ingestão de `changes.list`; asseverar zero impasses, zero corridas, checksums válidos. |
| `TS-15` | **& Retomar o sistema** | L4 | Etapa 07, 08 | Emite sinais sintéticos `PrepareForSleep(true)` / `PrepareForSleep(false)` D-Bus; Afirmar suspensão de transferência limpa e pesquisa imediata delta após a vigília. |
| `TS-16` | **Isolamento multi-conta** | L3, L4 | Etapa 02, 05, 07 | Executar 2-3 contas simuladas simultaneamente com colidindo nomes de arquivos e fichas; asseverar zero arquivo de conta cruzada/metadados/token/mount fure. |

---

## 3. Propriedades Invariantes da Sincronização Principal (Oráculo `proptest`)

Cada teste de propriedade executado no 3-way sync reconciliador afirma quatro invariantes matemáticas inquebráveis:
1. **Sem perda de dados locais não sincronizados:** Para qualquer arquivo localmente modificado ainda não reconhecido pelo servidor, após qualquer sequência de alterações remotas, exclusões ou falhas, o conteúdo exato do SHA-256 dessa edição local DEVE existir no seu caminho original ou em uma cópia de conflito preservada.
2. **Idempotência:** Executar reconciliação duas vezes sem mutações externas produz zero operações adicionais na segunda passagem.
3. **Convergência:** Na ausência de conflitos não resolvidos ou mutações em curso, o estado espelhado local e o estado remoto convergem para tuplas idênticas do `(file_id, content_sha256, tree_structure)`.
4. **Contenção:** Cada caminho do sistema de arquivos local materializado resolve estritamente dentro de seu prefixo canônico `sync_root` configurado.

---

## 4. Servidor falso Google Drive v3 (`tests/fake_drive`)

A partir da Etapa 03/04, manteremos um Rust `wiremock`/Axum em processo **Servidor falso Google Drive v3** no interior do `tests/` que suporta:
- Arquivo/pasta/curto-corte/direção compartilhada com `fileId`, `headRevisionId`, `md5Checksum`, `sha256Checksum`, nomes duplicados, e Lixeira.
- Tokens de página `changes.list` monotônicos por unidade.
- Authentic Resumible Upload state machine (`Location`, 256 KiB alinhamento, `308 Resume Incomplete`, `Range` offsets, expiração da sessão).
- Os botões de injeção de falhas determinísticos (injete `401`, `403 rateLimitExceeded`, `429 Retry-After`, `503`, TCP RST de corpo médio, resposta final-chunk caiu, colisão silenciosa de revisão simultânea entre a verificação pré-voo e `files.update` para testar a recuperação de linha de revisão TOCTOU, e falha `files.export` 10 MiB + erro `exportLinks` / resposta HTML-redireta para verificar graciosa retorno do navegador).

Isso permite que 95%+ de integração, caos e testes FUSE executem off-line, deterministicamente, e rapidamente em ações GitHub sem tocar cotas ao vivo do Google.

---

## 5. Portões de Qualidade CI (Ações do GitHub)

Cada pedido de pull deve passar:
1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (L1, L2, L3, L4)
4. `cargo audit` e `cargo deny check` (consultores, licenças, proibições)
5. Verificação de compilação de containers do Fedora (verificando os cabeçalhos nativos da compilação e do sistema do Fedora)
6. Conjunto de integração FUSE (onde o `/dev/fuse` está disponível; validação obrigatória de pré-fusão no servidor Fedora).
