# Investigação técnica — Cliente Google Drive nativo do Linux em Rust

[Original em inglês](../../research/TECHNICAL_RESEARCH.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Plataforma-alvo:** Linux (Ambiente de validação primária: Fedora Linux 45 Workstation, Wayland/GNOME 51.1, Kernel 7.3.7)
**Situação:** Projeto para aprovação da fase 00

> **Classificação das evidências:** Ao longo deste documento, **Fatos verificados (observados)**, **Inferências**, **Hipóteses Técnicas**, **Sem observação / Limitações**, **Decisões de Arquitetura** estão explicitamente separados. As evidências de engenharia reversa, os registros de execução e as referências correspondem ao que foi observado.

---

## 1. Resumo Executivo

Esta pesquisa investiga quatro fundações técnicas primárias para a construção de um cliente de desktop Google Drive independente, nativo e de código aberto exclusivamente para Linux em Rust:

1. **Google Drive para o Tela (Referência de Windows, v134.0.1.0):** Estudo comportamental combinado com inspeção estrutural estática limitada e somente leitura do `GoogleDriveSetup.exe` fornecido localmente através de ferramentas MCP REA (Reverse Engineer Anything).
2. **Avaliação da Cadeia de Ferramentas REA e Ghidra MCP:** Verificação da disponibilidade de REA (`rea-agents v6.8.0`) e Ghidra (`12.1.4`) sem interface gráfica neste host, além de limites éticos, legais e de escopo explícitos.
3. **Rclone (`v1.75.2` inspeccionado localmente + design a montante):** Estudo arquitetônico de integração Google Drive v3, ritmo de ritmo adaptativo, cache VFS, transferências em blocos, sincronização bidirecional e manipulação de documentos do Google Workspace.
4. **Primitivos da Plataforma de Desktop e Kernel Linux:** Avaliação de FUSE3 (`fusermount3`), `inotify`, Secret Service (`oo7` / D-Bus), `systemd --user`, Wayland/X11, e integração do gerenciador de arquivos no Fedora 45.

Principais resultados de manchetes que moldam todo o projeto:
- **Estrutura Oficial de Empacotamento do Cliente vs. Nossa direção nativa do Rust:** A inspeção estática do `GoogleDriveSetup.exe` v134.0.1.0 confirma que o instalador do Google Windows distribui uma instalação de ~457 MB sem compressão x64 contendo um executável nativo ~104 MB (`GoogleDriveFS.exe`), um driver personalizado do kernel derivado do Dokan (`googledrivefs32452.sys` + `dokancc32452.dll`), e componentes Microsoft Edge WebView2 (`WebView2Loader.dll`, `webview2_evergreen_bootstrap.exe` e 603 ativos HTML/JS/SVG UI). **Limite epistêmico importante:** tamanho do instalador e a presença do WebView2 estabelecer estrutura de empacotamento on-disk e UI tecnologia stack apenas — eles fazem. **não** provar o consumo de RAM, CPU ou GPU em tempo de execução do cliente oficial, que permanece sem ser observado até ser medido em uma VM controlada do Windows. Construindo um daemon Rust puro + `egui`/`eframe` UI nativo + Linux FUSE3 ainda assim se alinha diretamente com nossa arquitetura não-WebView estrita, de impressão mínima Linux.
- **2026 OAuth Realidade (fato comprovado de Rclone v1.75.2 e Política Oficial do Google):** A documentação oficial da Rclone CLI no `v1.75.2` afirma explicitamente que seu Google Drive `client_id` compartilhado está sendo aposentado durante 2026. Como o acesso completo ao Google Drive requer o escopo restrito do `auth/drive`, nossa arquitetura suporta **Modo pessoal / de teste** (para desenvolvimento individual e uso pessoal sem verificação pública) e **Traga suas próprias credenciais (BYOC)** a partir da Fase 02, enquanto diferindo qualquer ID de cliente em pacotes públicos até que a revisão formal de verificação OAuth da Google determine os requisitos de avaliação CASA aplicáveis (sem pré-assumir uma camada CASA específica).
- **Nenhum bloqueio otimizado do lado do servidor atômico na API da unidade v3:** O Google Drive não possui bloqueios condicionais `If-Match`/ETag reforçados pelo servidor no `files.update`. Verificação `headRevisionId` pré-voo sozinho é **não-atômico** (sujeito a uma janela de corrida TOCTOU entre check e upload completa). Nosso motor de sincronização DEVE combinar verificações `headRevisionId` pré-voo com **Verificação da linha de revisão pós-carga**, preservação de versões conservadoras e cópias de conflitos não destrutivos sempre que as edições ou ambiguidades simultâneas ocorrem.

---

## 2. Host e Referência Observações do Ambiente

### 2.1. Fatos verificados (Observados na máquina local)

| Propriedade | Valor Observado |
|---|---|
| Sistema Operacional | Fedora Linux 45 (Edição de Estação de Trabalho) |
| Kernel | `7.3.7-300.fc45.x86_64` (`x86_64`) |
| Ambiente de Trabalho | GNOME Shell 51.1 em Wayland (`XDG_CURRENT_DESKTOP=GNOME`, `XDG_SESSION_TYPE=wayland`) |
| CPU / RAM | 13a Gen Intel Core i5-13420H (12 CPUs lógicas), 15 GiB RAM |
| Sistema de Arquivos Domésticos | Btrfs sobre LUKS (`/dev/mapper/luks-...`) |
| Cadeia de Ferramentas Rust | `rustc 1.99.1`, `cargo 1.99.1` |
| Suporte ao FUSE | `/dev/fuse` presente (`crw-rw-rw-`), `/usr/bin/fusermount3` instalado |
| Rclone | `rclone v1.75.2` instalado no `/usr/bin/rclone` |
| Utilitários de Sistema | `sqlite3`, `perf`, `valgrind`, `busctl`, `dbus-send`, `secret-tool`, `systemd-analyze`, `7z` |
| Ferramentas de Análise em Falta | `heaptrack`, `hyperfine`, `pidstat` (`sysstat`) — não instalado ainda |
| Local de trabalho Git State | `~/GitHub/google-drive-linux` tem **sem diretório local do `.git`**; O `git rev-parse --show-toplevel` resolve para o `~` (diretório pai). Etapa 01 DEVE executar `git init` dentro da raiz do projeto e adicionar `GoogleDriveSetup.exe` ao `.gitignore` antes de qualquer commits. |

---

## 3. Google Drive para a área de trabalho — Análise comportamental e estrutural

### 3.1. Modelo de Referência Funcional e Comportamental (Documentação Pública e Arquitetura Conhecida)

Google Drive para Desktop (Windows/macOS) define o benchmark funcional para clientes de armazenamento em nuvem desktop em dois paradigmas complementares:

1. **Modo de transmissão (drive virtual):**
   - Expo a árvore de nuvem do usuário (My Drive, Shared Drives, Computadores) através de uma unidade virtual montada no sistema operacional (`G:\` no Windows via Dokan / Cloud Files API; macOS via API do provedor de arquivos).
   - Guarda apenas metadados localmente numa base de dados SQLite; bytes de arquivo são hidratados sob demanda após leitura/aberto e despejados através de políticas de cache LRU, a menos que explicitamente marcado **Disponível Desligado** (pined).
   - Documentos nativos do Google Workspace (`Docs`, `Sheets`, `Slides`) aparecem como pequenos arquivos de stub de ponteiro (`.gdoc`, `.gsheet`, `.gslides`) contendo IDs de recursos/URLs que lançam o navegador padrão quando aberto.
2. **Modo de Espelho (Sincronização Bidirecional Local):**
   - Armazena cópias físicas de todas as pastas selecionadas no disco local e sincroniza continuamente as mudanças bidirecionais.
   - Permite acesso offline total sem depender de hidratação da unidade virtual, ao custo do espaço em disco local.
3. **Comportamentos Operacionais:**
   - **Suporte a contas múltiplas:** Suporta até 4 contas simultâneas com caches locais isolados, raízes e pontos de montagem.
   - **Detecção de Alterações:** Combina eventos locais do sistema de arquivos OS (`ReadDirectoryChangesW` no Windows; `FSEvents` no macOS) com fluxos delta na nuvem (`changes.list` / sincronização de push interna).
   - **Tratamento de Conflitos:** Preserva ambas as versões criando arquivos irmãos marcados com conflito quando ocorrem modificações simultâneas, ao invés de deixar de lado as edições locais silenciosamente.
   - **& Bandeja de Execução de Fundo:** Funciona continuamente em segundo plano, independentemente da janela de configuração/instrução de estado; A atividade das superfícies, o progresso da transferência, a pausa/resumo e os alertas de erro através de um ícone de bandeja/barra do sistema e notificações nativas.

### 3.2. Inspeção estática REA do `GoogleDriveSetup.exe` (autorizado, limitado, somente leitura)

#### Conformidade e Escopo Limite
- **Autorização:** O `~/GitHub/google-drive-linux/GoogleDriveSetup.exe` binário foi explicitamente fornecido no espaço de trabalho pelo usuário para a fase 00 de pesquisa arquitetônica/componente.
- **Limites Estritas Forçados:**
  - Realizado **Apenas** Inspeção de metadados estruturais PE somente leitura através de analisadores livres de meta REA MCP e tabela de conteúdo ZIP em memória (TOC) enumeração de recipientes de recursos `RT_RCDATA` incorporados.
  - **Nenhum arquivo foi extraído para o disco.**
  - **Nenhum binário proprietário foi descompilado ou executado.**
  - **Nenhum código proprietário, ativos gráficos, credenciais, endpoints de API privados ou protocolos internos foram copiados ou inspecionados.**
  - REA é utilizado **exclusivamente** como instrumento de investigação da Fase 00 e **nunca** ser uma dependência de construção ou execução do nosso produto.

#### Fatos verificados (Observados através das ferramentas REA MCP)

| Artefacto / Inspecção | ID/Método da Prova | Resultado Observado |
|---|---|---|
| Identidade do alvo | `ev_67867b30f7ff07b0e1167c7e0c93e3eef5e8f6ff4228444f417983b78f389bd8` | Caminho: `~/GitHub/google-drive-linux/GoogleDriveSetup.exe`<br>Tamanho: `280,797,848` bytes (~267.8 MiB)<br>SHA-256: `2e723b70b0f6693fb4c9b5e63dc1f484e4874f5a8cbdd2c28c5c392517f95f8e`<br>Formato: PE32+ (`x86_64`, Windows GUI subsistema 6.0) |
| Metadados da Versão | Cabeçalhos `7z l` PE | Nome interno/original: `GoogleDriveFSSetup.exe`<br>ArquivoVersão / ProdutoVersão: `134.0.1.0`<br>Empresa: `Google LLC.`, Criado: `2026-11-09 16:44:01` |
| Tabela de Certificados Autenticação | `ev_67867b30...` (`inspect_pe_certificates`) | 1 entrada PKCS# 7 `signedData` (bytes 10,392 no `280787456`). Assunto do signatário: `organizationName=Google LLC, commonName=Google LLC`, emitido pelo `DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1` (válido `2024-04-08` a `2027-04-10`), cronometrado pelo respondedor DigiCert 2026. *(Criptográfico cadeia/digestão verificação não realizada pelo REA.)* |
| Quadro de importação de PE | `ev_1b50a2e9...` (`inspect_pe_imports`) | 10 DLLs padrão do sistema Windows (`KERNEL32.dll` 183, `USER32.dll` 51, `ADVAPI32.dll` 29, `GDI32.dll` 18, `SHLWAPI.dll` 5, `SETUPAPI.dll` 5, `ole32.dll` 4, `SHELL32.dll` 3, `COMCTL32.dll` 1, `dbghelp.dll` 1); 0 DLLs de atraso de carga; pefile imphash `13b7f37a18e2fee681675ceb37ae74cc`. |
| Quadro de exportação de PE | `ev_488ad90c...` (`inspect_native_exports`) | Exportar o nome DLL `GoogleDriveFSSetup.exe`; 4 exportações de dados de UTI (`uprv_getICUData_bcp47`, `currmeta`, `custom`, `langinfo`). |
| Configuração e TLS de Carga PE | `ev_983d8b65...` (`inspect_pe_load_config`) | 2 Chamadas TLS no `.text`; Sinal `IMAGE_GUARD_CF_INSTRUMENTED` presente (marca do linker CFG inferido). |
| Perfil de Entropia do Byte | `ev_7698b067...` (`inspect_byte_entropy`, 64 blocos KiB) | Entropia geral de Shannon: `7.9829` em blocos 4,285; 3 corridas contíguas de alta entropia (`>=7.2`) que vão de offsets `12.5 MB–141.6 MB`, `141.7 MB–278.8 MB` e `278.9 MB–280.8 MB`, correspondendo diretamente às cargas `.rsrc` compactas. |
| Diretório de Recursos PE | `ev_40b6b7b1...` (`inspect_pe_resources`) | 22 recursos examinados completamente; `.rsrc` abrange bytes `268,904,936` (~95.8% do instalador). Contém 7 cargas de `RT_RCDATA` (tipo ID `10`), todas começando com bytes mágicos ZIP `PK\x03\x04`. |

#### Inventário de componentes verificados das cargas de pagamento ZIP `RT_RCDATA` incorporadas (Toc somente lido)

| RCDATA ID | Tamanho Compresso | Tamanho não comprimido | Entradas | Componentes de Nível Superior Observados |
|---|---|---|---|---|
| `101` | 129,164,211 B | 457,452,880 B | 619 | Pacote de aplicativos x64 (`GoogleDriveFS.exe` 103.9 MB, `drivefsext.dll` 32.4 MB, `x86/drivefsext.dll` 30.0 MB, `account_export_tool.exe` 31.2 MB, `diagnostic_tool.exe` 30.6 MB, `switchblade_host.exe` 25.6 MB, `dfd_mcp_server.exe` 22.9 MB, `crashpad_handler.exe` 1.15 MB, `dokancc32452.dll` 626 KB, `WebView2Loader.dll` 162 KB, `drive_fs/docs/sheets/slides.ico`, `config/` (1 entrada), `html/` (603 arquivos de interface JS/SVG localizados)) |
| `104` | 126,889,053 B | 450,210,273 B | 619 | Pacote de arquitetura paralela (ARM64 Windows — contém `x64/drivefsext.dll` ao lado do `drivefsext.dll` nativo e 97.7 MB `GoogleDriveFS.exe`) |
| `102` | 4,335,418 B | 12,177,560 B | 1 | `uninstall.exe` |
| `103` | 5,987,604 B | 13,283,768 B | 1 | `UpdaterSetup.exe` |
| `231` | 147,931 B | 405,216 B | 1 | `googledrivefs32452.sys` (driver do sistema de arquivos virtual do Kernel — arco 1) |
| `232` | 148,078 B | 419,048 B | 1 | `googledrivefs32452.sys` (driver do sistema de arquivos virtual do Kernel — arco 2) |
| `251` | 1,578,067 B | 1,683,424 B | 1 | `webview2_evergreen_bootstrap.exe` (Microsoft Edge WebView2 runtime bootstrapper) |

#### Inferências de Evidências Estruturais
1. **Separação de múltiplos processos:** Google Drive para Desktop separa seu núcleo sync/VFS runtime (`GoogleDriveFS.exe`) da integração shell (`drivefsext.dll`), diagnósticos (`diagnostic_tool.exe`), exportação de conta (`account_export_tool.exe`), relatórios de falhas (`crashpad_handler.exe`) e serviços de host auxiliares (`switchblade_host.exe`, `dfd_mcp_server.exe`).
2. **Camada de UI Baseada no WebView2 (Somente Observação de Pacote):** A presença de `WebView2Loader.dll`, `webview2_evergreen_bootstrap.exe` e 603 arquivos localizados sob `html/` (por exemplo, `home_dialog__*.js`) indica que a interface de desktop do Windows agrupa ativos Microsoft Edge WebView2 ao lado de executáveis nativos (~457 MB não comprimido x64 conteúdo no disco). **Limitação explícita:** Tamanho da conteúdo no disco e a presença do WebView2 **não** Estabelecer ou provar a pegada de RAM, CPU ou GPU em tempo de execução do `GoogleDriveFS.exe`; o consumo real de recursos em tempo de execução do aplicativo oficial Windows permanece **sem observação** Enquanto se aguarda a medição controlada da VM do Windows.
3. **Ponte VFS do Kernel/User-Space:** O emparelhamento de `googledrivefs32452.sys` e `dokancc32452.dll` indica um driver de sistema de arquivos virtual com assinatura personalizada do Dokan no Windows (utilizado ao lado ou como alternativa para a API de arquivos da nuvem do Windows). No Linux, o equivalente idiomático sem raiz é **FUSE3 (`/dev/fuse` + `fusermount3`)**, exigindo zero módulos de kernel personalizados.

#### Sem observação / Limitações
- **Nenhum teste de execução da VM do Windows executado no estágio 00:** Nenhuma imagem de VM do Windows ou arnês de tempo de execução está presente neste host do Fedora. Observação comportamental ao vivo do Google Drive para Desktop (medidas de RAM/CPU exatas, casos de borda de nome de cópia de conflito, cadência de retentação de rede, UX pin offline) permanece **sem observação** Na fase 00 e está programado como uma referência de validação opcional utilizando uma VM dedicada do Windows com contas de teste sintéticas, se necessário durante a fase 05/07/09.
- **Sem Descompilação Realizada:** Os detalhes da máquina de estado de sincronização interna dentro do `GoogleDriveFS.exe` não foram intencionalmente descompilados para respeitar estritamente os limites de licença / ToS.

---

## 4. REA (Engenheiro Reverso Qualquer coisa) e Avaliação Ghidra MCP

### 4.1. Fatos verificados (Observados via `binary_session`)

| Componente | Situação | Detalhes Observados |
|---|---|---|
| Servidor REA MCP | **Conectado e Operacional** | `rea-agents v6.8.0` (`negotiated_protocol_version: 2026-07-28`), expondo **229 MCP ferramentas** e 175 comandos CLI. |
| Analisadores Portáteis Sem Alvo | **Disponível** | `inspect_pe_certificates`, `inspect_pe_imports`, `inspect_pe_resources`, `inspect_pe_load_config`, `inspect_native_exports`, `inspect_byte_entropy`, `rea-artifact-graph` (5/6 ops), `rea-dotnet-static` (3/3 ops). |
| Fornecedor Ghidra | **Disponível e Verificado** | Ghidra `12.1.4` no `~/.local/opt/ghidra_12.1.4_PUBLIC` com `analyzeHeadless`, Linux `x86_64` descompilador nativo, e OpenJDK `25.0.5.1` (`/usr/lib/jvm/java-25-openjdk/bin/java`). |
| Outros Providenciadores Profundos | **Indisponível / Inconfigurado** | `hopper` (`executable_missing`), `ida` (`not_configured`), `kuna` (`not_configured`), `native-macos` (`unsupported_host`). |

### 4.2. Avaliação arquitectónica do papel da REA

- **Valor como ferramenta de pesquisa:** O REA fornece registros estruturados de evidência com endereço de conteúdo (`evidence_id`, SHA-256 digests, limitações explícitas, observada vs. tagging inferido), evitando reivindicações binárias alucinadas e integrando-se de forma limpa com agentes MCP e Ghidra sem interface gráfica quando é necessária análise autorizada de binários abertos/proprietários (por exemplo, auditoria de nossos próprios binários compilados do Rust ELF no Etapa 09 via `inspect_rust_binary`, `inspect_elf_notes`, `inspect_binary_hardening`!).
- **Regra de Não-Dependência Estrita:** Nem REA nem Ghidra aparecerão em qualquer lugar no `Cargo.toml`, binários de execução, ou scripts de empacotamento.

---

## 5. Estudo de Referência de Código Aberto Rclone

### 5.1. Fatos verificados (Observados no `rclone v1.75.2` Local + Arquitetura Upstream)

Rclone (`github.com/rclone/rclone`, licença MIT) é a referência padrão-ouro de código aberto para interagir com a API Google Drive v3 no Linux. Estudar suas bandeiras, padrões e soluções testadas em batalha revela armadilhas críticas que todo cliente da Drive deve resolver:

1. **Modelo de Objeto Ancorado por ID vs. Cache de Diretório Virtual:**
   - Google Drive é uma loja de objetos plana chaveada por cordas `fileId` opacas; caminhos são calculados através de ponteiros `parents`.
   - Rclone caches árvores de diretório (`--dir-cache-time`, padrão `5m`) e atualiza-os incrementalmente via `changes.list` (`--poll-interval`, padrão `1m`) em vez de repetidamente rastejando `files.list`.
2. **Medição da taxa de adaptação (`pacer`):**
   - Rclone envolve cada chamada HTTP Drive em um pacer token-bucket + adaptive backoff (`--drive-pacer-min-sleep`, `--drive-pacer-burst`).
   - No HTTP `403` (`rateLimitExceeded` / `userRateLimitExceeded`) ou `429` (`Too Many Requests`), o pacer recua exponencialmente com jitter e globalmente retarda chamadas simultâneas ao invés de deixar threads martelar a API.
3. **Envios e Cotas Resumidos Chunked:**
   - Muda para upload resumido em blocos acima do `--drive-upload-cutoff` usando tamanhos de blocos power-of-2 >= 256 KiB (`--drive-chunk-size`). Blocos maiores melhoram a produtividade ao custo de RAM buffering por transferência concorrente.
   - Acompanha explicitamente os limites não documentados de 24 horas da Google (**Envio de 750 GiB/dia**, **10 TiB/dia de download**) via `--drive-stop-on-upload-limit` / `--drive-stop-on-download-limit` para evitar tempestades de repetição sem sentido.
4. **HTTP/2 Compatibilidade Caveat (`--drive-disable-http2`):**
   - Observado diretamente no `rclone v1.75.2 help backend drive`: Rclone ainda documenta um problema com Google Drive e HTTP/2 (desativando HTTP/2 por padrão para Drive com uma opção). Nossa caixa `drive-api` deve testar HTTP/2 vs HTTP/1.1 sob carga de upload/download concorrente pesada e expor um retrocesso explícito de configuração (`force_http1`).
5. **Arquitetura de cache VFS (`rclone mount`):**
   - Quatro modos (`off`, `minimal`, `writes`, `full`), com `full` necessário para leitura / gravação confiável POSIX carga de trabalho aleatória (jogadores de mídia, SQLite, LibreOffice, editores fazendo renome-em-save).
   - Usa arquivos de cache locais esparsos, gravação assíncrona (`--vfs-write-back`, padrão `5s`), despejo de cache limitado (`--vfs-cache-max-size`, `--vfs-cache-max-age`, `--vfs-cache-min-free-space`) e dobrando tamanhos de blocos de pedido de intervalo (`--vfs-read-chunk-size`, padrão `128M`) para equilibrar latência e contagens de chamadas API.
6. **Lições de sincronização bidirecional (`rclone bisync`):**
   - O `bisync` depende de listas salvas (`Path1`/`Path2`) e alerta explicitamente os usuários sobre os riscos de perda de dados e os requisitos de recuperação do `--resync`.
   - Mecanismos de segurança cruciais que valem a pena adotar (e melhorar): limiar de segurança `--max-delete` contra a exclusão de massa, preservação de conflitos (`--conflict-loser num` / `--conflict-suffix`), arquivos de bloqueio explícitos e `--recover` após a interrupção.
   - **Onde o nosso motor Rust vai superar o `rclone bisync`:** Em vez de diffs de lista de caminhos em lote, nosso daemon mantém uma persistência **Máquina de estado de 3 vias SQLite com ancoragem ID** (`base_state` × `local_observed` × `remote_observed`) atualizado continuamente através do `inotify` e `changes.list`, eliminando resincronizações cegas e corretamente rastreando arquivos renomeia/moves.
7. **Google Workspace Native Documents e Edge Cases:**
   - Suporta formatos de exportação configuráveis (`--drive-export-formats`, padrão `docx,xlsx,pptx,svg`), ignorando documentos não exportáveis (`Forms`), manipulando atalhos (`--drive-skip-shortcuts`, `--drive-skip-dangling-shortcuts`), `acknowledgeAbuse` (`cannotDownloadAbusiveFile`), `resourceKey` arquivos compartilhados por links, `use_trash` (padrão `true`) — apagar suave para Drive Trash), e `--drive-fast-list-bug-fix` (trabalhando em torno do bug de consulta `(A in parents) or (B in parents)` da Drive).
8. **Aposentadoria compartilhada OAuth `client_id` (2026 fatos verificados):**
   - Diretamente observado no `rclone v1.75.2`: *"O cliente compartilhado_id está sendo aposentado e vai parar de trabalhar durante 2026, então criar o seu próprio é agora fortemente recomendado."* Isso prova que confiar apenas em um único código aberto compartilhado OAuth Client ID é um risco operacional existencial.

---

## 6. Pesquisa de Integração Linux Desktop e Kernel (Prioridade Fedora)

### 6.1. Realidades e Implicações Arquitetônicas da Plataforma Verificada

1. **Compatibilidade com Wayland e X11:**
   - O Fedora 45 é o padrão do GNOME Shell 51.1 no Wayland; O KDE Plasma 6 e o COSMIC também são padrão para Wayland, enquanto os ambientes Xfce/i3/legacy permanecem no X11.
   - `eframe`/`egui` via `winit` suporta Wayland nativo e X11 simultaneamente. No entanto, **AccessKit** (permitido por padrão no `eframe`) documentou regressões de alta CPU sob o GNOME Wayland durante eventos de ponteiro/rolo devido à inundação de árvores de acessibilidade D-Bus. Devemos avaliar o AccessKit no Fedora 45 GNOME Wayland no Etapa 01/03 e garantir que nosso loop reativo nunca causa repintas contínuas quando inativo.
2. **Fragmentação da Bandeja do Sistema:**
   - Plasma do KDE, COSMIC, Sway/Waybar e Xfce suportam o Freedesktop **StatusNotifierItem (SNI)** protocolo sobre D-Bus (caixa `ksni`).
   - Baunilha Fedora GNOME Shell **não renderiza os ícones da bandeja SNI por padrão** a menos que o usuário instale uma extensão (por exemplo, *AppIndicator e KStatusNotifierItem Support*).
   - **Decisão de Arquitetura:** Implementar suporte opcional à bandeja SNI via `ksni` quando um `StatusNotifierWatcher` está presente no D-Bus, **nunca** Confiar na bandeja como única forma de alcançar a IU ou observar erros; emparelhe-o com notificações de desktop nativas (`org.freedesktop.Notifications` / XDG Portal) e ativação padrão do lançador de desktop.
3. **Montagem FUSE3 e Sem Privilégio:**
   - `/dev/fuse` e `fusermount3` estão disponíveis fora da caixa no Fedora 45 sem privilégios de root.
   - **Limitação da caixa de areia Flatpak:** Executando um daemon FUSE *inside* uma caixa de areia Flatpak estrita é bloqueada pelo isolamento `/dev/fuse` e restrições `fusermount3` setuid/LSM (SELinux no Fedora, AppArmor no Ubuntu). Portanto, a distribuição primária DEVE visar pacotes nativos (**RPM** para o Fedora, **DEB** para o Ubuntu/Debian, **AUR** para o Arch Linux), com Flatpak diferido para a avaliação da Fase 10 (potencialmente somente GUI ou companheiro host-daemon).
4. **Integração com o Gerenciador de Arquivos (Nautilus, Dolphin, Thunar):**
   - A montagem via FUSE sob uma localização padrão XDG/home (por exemplo, `~/Google Drive/<account>` ou `$XDG_RUNTIME_DIR` ligada de forma limpa) torna os arquivos imediatamente passíveis de sobrancelhas em Nautilus, Dolphin, Thunar, e cada ferramenta CLI POSIX sem plugins personalizados de gerenciamento de arquivos.
   - Melhorias opcionais de shell Fase 2 (emblemas/emblemas de sincronização e itens de menu de contexto como "Copy Drive Link" / "Make Available Offline") requerem pontes por gerenciador de arquivos (extensão Nautilus Python/C, KIO Dolphin/KFileItemAction, Thunar Custom Actions) comunicando com nosso servidor sobre D-Bus — estritamente opcional e dissociada da sincronização do núcleo.
5. **Limites de Monitoramento Local do Sistema de Arquivos (`inotify`):**
   - No Linux, o `notify` usa o `inotify`, que requer um descritor de relógio por diretório (não por arquivo). O Fedora defaults `fs.inotify.max_user_watches` generosamente (tipicamente 524,288 no moderno systemd/Fedora), mas repositórios maciços (`node_modules`, build trees) podem esgotar os limites de observação do usuário.
   - **Decisão de Arquitetura:** Suporte Exclusões estilo `.clonedriveignore`, monitor `ENOSPC` watch-creation erros explicitamente, alertar o usuário com remediação acionável (`sysctl fs.inotify.max_user_watches`), e manter reconciliação periódica como uma rede de segurança contra o fluxo de filas de inotify (`IN_Q_OVERFLOW`).
6. **Diretórios de Base do XDG e `systemd --user`:**
   - Configuração: `$XDG_CONFIG_HOME/clonedrive/` (`~/.config/clonedrive/`)
   - Estado e SQLite DBs: `$XDG_STATE_HOME/clonedrive/` (`~/.local/state/clonedrive/`)
   - Cache de Conteúdo Evitável: `$XDG_CACHE_HOME/clonedrive/` (`~/.cache/clonedrive/`)
   - Meias/Fechaduras em Tempo de execução: `$XDG_RUNTIME_DIR/clonedrive/`
   - Serviço de fundo: `~/.config/systemd/user/clonedrived.service` (ou `/usr/lib/systemd/user/clonedrived.service`) embalado gerenciado de forma limpa sem raiz.

---

## 7. Resumo das Decisões de Pesquisa e Hipóteses Abertas

### 7.1. Decisões de Arquitetura Confirmadas (da Fase 00 de Investigação)
- **AD-R01:** Construa um servidor Rust sem interface gráfica (`clonedrived`) + `egui`/`eframe` GUI nativo separado (`clonedrive-gui`) + CLI (`clonedrive-cli`) comunicando exclusivamente sobre a sessão D-Bus (`zbus`).
- **AD-R02:** Substituir o `bisync` com uma lista de localização do estilo Rclone por um **Motor de reconciliação de 3 vias SQLite marcado com ID** acoplado a `inotify` + cursores `changes.list`.
- **AD-R03:** Suporte **Modo pessoal / de teste** (para o desenvolvimento individual) e **Credenciais BYOC OAuth** a partir do Dia 1 (Stage 02), enquanto trata qualquer distribuição pública futura com credenciais de projeto agrupadas como contingente na verificação oficial do OAuth do Google e classificação de nível CASA (Stage 10), sem assumir uma camada CASA específica com antecedência.
- **AD-R04:** Implementar o FUSE3 progressivamente — **transmissão somente- leitura primeiro**, transicionando para o stage-back somente após a verificação completa de recuperação e preservação de conflitos.
- **AD-R05:** Priorize pacotes nativos do Linux (RPM/DEB/AUR) sobre Flatpak devido às restrições de sandbox FUSE3.

### 7.2. Abrir Hipóteses Técnicas para Validar em Etapas de Implementação
- **H-01:** O Idle daemon RSS pode ficar dentro do `10–30 MB` e ocioso GUI RSS dentro do `30–80 MB` com `egui`/`eframe` + `rusqlite` + `tokio` no Fedora 45 Wayland (a ser medido empiricamente nas Etapas 01, 03 e 09).
- **H-02:** Google Drive API v3 sobre HTTP/2 com `reqwest`/`hyper`/`rustls` pode exibir stream-reset ou throughput stanks sob alta concorrência (como observado no `--drive-disable-http2`) de Rclone; será testado experimentalmente na Fase 04.
- **H-03:** `eframe` com o `AccessKit` ativado pode elevar a CPU ociosa/rold no GNOME 51.1 Wayland; requer perfil alvo no estágio 03 antes de finalizar as bandeiras de recursos.
- **H-04:** O cache de bloco de arquivo esparse em Btrfs (padrão Fedora) interage de forma limpa com CoW e reflink/hole-punching (`fallocate(FALLOC_FL_PUNCH_HOLE)`); precisa de verificação tanto em Btrfs como em ext4 na fase 06/07.

---

## 8. Fontes de Referência Primárias

- Documentação da API v3 do Google Drive: `https://developers.google.com/workspace/drive/api`
- Google Drive Muda o Guia da API: `https://developers.google.com/workspace/drive/api/guides/manage-changes`
- Guia de envio do Google Drive: `https://developers.google.com/workspace/drive/api/guides/manage-uploads`
- Google Drive OAuth Âmbitos e verificação: `https://developers.google.com/workspace/drive/api/guides/api-specific-auth`
- Termos de serviço da API Google Drive: `https://developers.google.com/workspace/drive/api/terms`
- Código Rclone e CLI Local (`v1.75.2`): `https://github.com/rclone/rclone`, `https://rclone.org/drive/`
- REA — Engenheiro Inverso Qualquer coisa (`rea-agents v6.8.0`): `https://github.com/morluto/rea`, `https://rea.tools/`
- FUSE para Rust (`fuser`): `https://github.com/cberner/fuser`
- Google Drive para Windows Installer Desktop (`GoogleDriveSetup.exe` v134.0.1.0, SHA-256 `2e723b70b0f6693fb4c9b5e63dc1f484e4874f5a8cbdd2c28c5c392517f95f8e`, inspeção estática de metadados somente leitura via REA).
