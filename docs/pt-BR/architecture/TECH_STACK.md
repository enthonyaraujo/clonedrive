# Validação das tecnologias e gestão de dependências

[Original em inglês](../../architecture/TECH_STACK.md) · [Documentação em português](../README.md)

**Etapa:** 00 — Pesquisa e Planejamento
**Data:** 2026-12-08
**Alvo MSRV:** Rust `1.95+` (verificado em Host: `rustc 1.99.1`, `cargo 1.99.1`; MSRV exato preso na Etapa 01 `Cargo.toml`)
**Situação:** Projeto para aprovação da fase 00

---

## 1. Critérios de validação

Cada caixa proposta e integração do sistema foram avaliadas em função de seis critérios obrigatórios:
1. **Maturidade e Manutenção (2025-2026 saúde ecossistêmica)**
2. **Compatibilidade com a Licença** (licenças permissivas: MIT, Apache-2.0, BSD, CC0-1.0, ISC — sem contaminação copyleft)
3. **Linux / Fedora 45 Compatibilidade** (Wayland + X11, execução sem raízes, SELinux-friendly)
4. **Pegada de memória e CPU** (sem crómio/WebView, inchaço transitivo mínimo)
5. **Preferência e Pura de Segurança Rust** (evitar superfícies C FFI desnecessárias em que existam alternativas Rust puras maduras)
6. **Necessidade** (nenhuma caixa redundante que sirva funções sobrepostas)

---

## 2. Matriz Definitiva Consolidada

| Componente | Tecnologia selecionada | Via (2025-2026) | Licença | Veredicto e Racional |
|---|---|---|---|---|
| **Idioma** | Rust (Edição 2024) | `rustc 1.99.1` (máquina) | MIT / Apache- 2.0 | Segurança da memória, pausas de GC zero, binários estáticos/eslimes ELF simples, ecossistema forte de sistemas async +. |
| **Interface gráfica nativa** | `egui` + `eframe` (regresso `wgpu` + `glow`) | `0.30–0.34+` | MIT OU Apache- 2.0 | Puro Rust, nativo Wayland e X11 via `winit`, zero WebView/Crômio, repintado de zero-ídle, ~15–40 MB base RSS. **Caveat:** Benchmark `accesskit` no GNOME 51.1 Wayland no Etapa 01/03 devido à sobrecarga documentada da CPU D-Bus em eventos rápidos de rolagem / ponteiro. |
| **Tempo de execução do Assync** | `tokio` | `1.54.x` | MIT | De facto Rust async standard (`async-std` desactualizado). Usar o conjunto mínimo de funcionalidades (`rt-multi-thread`, `macros`, `sync`, `time`, `net`, `fs`, `signal`) — Evitar o `full`. |
| **Cliente HTTP / TLS** | `reqwest` (`rustls-tls`, sem OpenSSL) | `0.13.x` | MIT OU Apache- 2.0 | Puro-Rust TLS (`rustls` + certificados de raiz nativa), elimina o sistema OpenSSL ABI deriva através de distros. Inclua a alternativa configurável HTTP/1.1 (`http1_only`) espelhando a solução de unidade HTTP/2 do Rclone. |
| **API em nuvem** | API direta Google Drive v3 (cliente personalizado digitado no `drive-api`) | REST v3 sobre HTTPS | N/A | Evite caixas auto-geradas do Google API inchadas (`google-drive3` puxa pesados deps `hyper`/legacy). Um cliente `reqwest` + `serde` magro, construído para fins específicos, dá total controle sobre o `fields` parcial, ritmo adaptativo e sessões de `308` reutilizáveis. |
| **OAuth 2.0 + PKCE** | Personalizado mínimo PKCE + ouvinte loopback no `auth` (ou caixa `oauth2` v5) | RFC 7636 / RFC 8252 | MIT / Apache- 2.0 | Área superficial muito pequena; controle explícito sobre a conexão loopback `127.0.0.1`, verificação `state`, PKCE S256, e redação de zero-log estrita. |
| **Armazenamento Credencial** | **`oo7`** (Primário) por trás do traço `CredentialStore` | `0.6–0.7+` | MIT | **Refinamento vs. proposta inicial (`keyring`):** `oo7` é puro Rust, construído diretamente no `zbus` (que já usamos!), suporta o Freedesktop Secret Service (GNOME Keyring, KWallet, KeePassXC) e XDG Portal criptografado backend de arquivos com dependência zero C `libsecret`. Manter um traço `CredentialStore` preserva fácil recuo/mocking para testes. |
| **Higiene de Memória Secreta** | `secrecy` + `zeroize` | `0.10` / `1.8+` | MIT OU Apache- 2.0 | Previne o registro acidental do token `Debug`/`Display` e zeroes buffers secretos na gota. |
| **Base de Dados Local** | `rusqlite` (`bundled`, `modern_sqlite`) | `0.38–0.41+` | MIT | Conexões SQLite síncronas comprovadas, comportamento previsível da WAL, inchaço ORM zero, baixa pegada RAM. Executar em bloqueio dedicado ator / piscina para manter Tokio não-bloquear. |
| **Sistema de Arquivos Virtual** | `fuser` (FUSE3 via `fusermount3`) | `0.15–0.18+` | MIT | Implementação de protocolo Rust FUSE maduro puro com montagem `fusermount3` sem privilégios. O pool de thread do OS dedicado isola de forma limpa as chamadas do kernel FUSE das tarefas de assincronização do Tokio. |
| **Monitorização de arquivos** | `notify` + `notify-debouncer-full` | `8.x / 9.x` | CC0-1.0 / MIT- Apache- 2.0 | Infra- estrutura nativa do Linux `inotify`; o debouncer coalesces temp/rename bursts rápido editor. |
| **IPC** | `zbus` | `6.x` | MIT | Implementação do Puro-Rust async D-Bus (`zbus_names` absorvido em `zbus` v6); compartilha tempo de execução com `oo7`, notificações, NetworkManager e logind (`PrepareForSleep`). |
| **Notificações do Tela** | `notify-rust` (ou chamada direta `zbus` para `org.freedesktop.Notifications` / `ashpd`) | `4.x` / `ashpd 0.10+` | MIT / Apache- 2.0 | Notificações padrão do Freedesktop sem dependência do C `libnotify`. |
| **Bandeja do Sistema (Opcional)** | `ksni` | `0.3.x` | Apache- 2.0 | Notificador de Estado Puro do RustItem (SNI) sobre o D-Bus; funciona nativamente no KDE Plasma, COSMIC, Waybar, Xfce e GNOME com extensão do AppIndicator. Graciosamente, não funciona se não existir nenhum observador SNI. |
| **Lançamento dos Caminhos e Navegadores do XDG** | `directories` + `open` (or `ashpd::open_uri`) | Estável | MIT / Apache- 2.0 | Cumprimento rigoroso do diretório base XDG + abertura segura de navegação padrão (`xdg-open`/Portal). |
| **Serialização** | `serde` + `serde_json` + `toml` | `1.0.x` / `0.8+` | MIT OU Apache- 2.0 | Serialização padrão Rust zero-overhead para unidade JSON, config TOML e IPC. |
| **Criptografia / Hashing** | `sha2`, `md-5`, `rand`, `base64` | RustCrypto estável | MIT OU Apache- 2.0 | Streaming SHA-256 e MD5 verificação de integridade, verificador/desafio PKCE e CSPRNG `state`. |
| **Registro e Diagnósticos** | `tracing` + `tracing-subscriber` + `tracing-journald` | `0.1.x` / `0.3.x` | MIT | Espaçamentos estruturados, integração nativa do `systemd` em diário, formatação de redação personalizada. |
| **Tratamento de Erros** | `thiserror` (libs) + `anyhow` (bins) | `2.x` / `1.x` | MIT OU Apache- 2.0 | Erros de domínio digitados em caixas de biblioteca; cadeias de contexto ricas em `daemon`, `desktop`, `cli`. |
| **CLI** | `clap` (`derive`) | `4.5.x` | MIT OU Apache- 2.0 | CLI ergonómico, completações de shell (`clap_complete`), modo de saída JSON. |
| **Teste de e Benchmarks** | `proptest`, `wiremock`, `tempfile`, `criterion` | Apenas Dev-deps | MIT / Apache- 2.0 | Testes de propriedade para máquina de estado de sincronização, simulação de contrato HTTP, microbenchmarks. |
| **Auditoria da Cadeia de Suprimentos** | `cargo-audit`, `cargo-deny` | Ferramentas IC | MIT / Apache- 2.0 | Força zero alertas vulneráveis, licença permissiva allowlist, controle de dependência duplicado. |

---

## 3. Principais alternativas de comércio e avaliação da arquitetura

### 3.1. Framework GUI: `egui`/`eframe` vs. Alternativas
- **`egui`/`eframe` (Selecionado):** Puro Rust, iteração rápida, repintação reativa de idle zero, Wayland e X11 nativo, pegada binária/RAM minúscula, sistema de design personalizado fácil, acoplamento ABI zero C GTK/Qt em distros.
  - *Risk para gerenciar:* virtualização complexa de tabelas de arquivos, diálogos nativos de captura de arquivos (use `rfd` / XDG FileChooser Portal via `ashpd`) e perfil de CPU `accesskit` no GNOME Wayland.
- **`gtk4-rs` / `libadwaita` (Não Selecionado):** Grande visual nativo do GNOME, mas pesado C GObject/GTK4 dependência de tempo de execução, aparência estranha no KDE Plasma/Xfce, e acoplamento de empacotamento mais íngreme/ABI.
- **`iced` (Não Selecionado):** Alternativa Rust pura, mas historicamente superior API churn entre versões menores e estado widget retido mais pesado; O `egui` corresponde bem à pilha proposta do projeto e ao arquivo/transferência de UIs utilitarista.
- **`Tauri` / `Electron` (Explicativamente Rejeitado):** Viola o Princípio #4 (sem Electron, Chromium, ou WebView).

### 3.2. Armazenamento secreto: `oo7` vs. `keyring`
- **`oo7` (Primário Recomendado):** Linux-nativo, Rust, async puro sobre `zbus` (já no daemon), lida com Secret Service (`org.freedesktop.secrets`) sem puxar em C `libsecret` ou shims multi-plataforma Windows/macOS.
- **`keyring` v4 (Opção de Recuo):** Modularizado em v4 (`keyring-core`), ainda viável se uma infra-estrutura alternativa é necessária, então o envolvimento do `oo7` atrás de um traço interno do `CredentialStore` nos dá a arquitetura mais limpa com bloqueio zero.

### 3.3. Biblioteca do FUSE: `fuser` vs. `fuse3`
- **`fuser` (Selecionado):** Testes de batalha, correspondências breves do projeto, callbacks de traço síncrono limpo executados em um grupo limitado de thread do sistema operacional comunicando com Tokio através de canais — evita impasses entre o kernel FUSE writeback locks e executores de execução async.
- **`fuse3` (Alternativo):** Integração pura de async Tokio, bom projeto, mas menor registro comunitário e maior sensibilidade à fome de tempo de execução de async sob o writeback pesado do kernel.

### 3.4. Base de Dados: `rusqlite` vs. `sqlx`
- **`rusqlite` (Selecionado):** SQLite sincronizado com zero assync-pool overhead, acesso total a SQLite pragmas/backup/blob incremental APIs, menor pegada de tempo de compilação (sem configuração de macro DB em tempo de compilação necessária para contribuidores).
- **`sqlx` (Não Selecionado):** Adiciona abstração multi-base desnecessária e complexidade de construção macro para uma loja de estado SQLite de arquivo único local.

---

## 4. Regras de Higiene de Dependência

1. **Versões Centralizadas no Espaço de Trabalho:** Todas as dependências de terceiros são declaradas no `[workspace.dependencies]` na raiz do `Cargo.toml` para evitar versões principais duplicadas.
2. **Bandeiras de Característica Minimais:** Nunca use `tokio = { features = ["full"] }` ou recursos padrão desnecessários (`reqwest` com `default-features = false, features = ["rustls-tls", "json", "stream", "gzip"]`).
3. **Aplicativo da CI (`deny.toml`):** Rejeitar engradados transitivos GPL/AGPL/proprietário, avisos RustSec conhecidos e dependências git não verificadas.
4. **Compatibilidade com o pacote do sistema (Fedora RPM):** Preferir crates Rust puras (`rustls`, `oo7`, `zbus`, `rusqlite` empacotadas ou sistema `sqlite-libs` de característica-gated para os mantenedores de distro) para que a empacotamento RPM/DEB/AUR permaneça limpa e reprodutível.
