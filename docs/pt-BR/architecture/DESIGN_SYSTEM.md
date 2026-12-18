# Sistema de Design e Arquitetura GUI Linux Nativa (`clonedrive-gui`)

[Original em inglês](../../architecture/DESIGN_SYSTEM.md) · [Documentação em português](../README.md)

**Etapa:** 01 — Sistema de Fundação e Desenho do Projeto (`T1.4`)
**Data:** 2026-12-09
**Quadro:** `egui` `0.38` + `eframe` `0.38` (`glow` OpenGL/EGL renderizador, Wayland e X11) nativo
**Plataforma-alvo:** Linux somente (empiricamente validado no Fedora Linux 45, GNOME Shell 51.1 Wayland e XWayland)

---

## 1. Princípios de Identidade Visual e Núcleo

1. **Identidade Original do Linux Utilitário:** Limpeza, contenção, precisão de desktop de alto contraste projetado para gerenciamento de arquivos diários e observação de armazenamento. Nunca copia logotipos proprietários do Google, motivos de triângulo de 4 cores, ou material cromo web.
2. **Limite do Cliente D-Bus Puro:** `crates/desktop` (`clonedrive-gui`) depende estritamente do `clonedrive-core` e `clonedrive-ipc`. Zero dependência de tempo de compilação em `drive-api`, `sync-engine`, `transfer-engine`, `filesystem` ou `rusqlite`.
3. **Reative Zero-Odle Rendering:** Sem loops de repintação contínua, sem temporizadores de votação e `style.animation_time = 0.0`. A UI dorme em `0` frames/sec e `~0%` CPU/GPU quando inativo, acordando apenas na entrada do usuário ou sessão D-Bus `StatusChanged` sinais de `clonedrived`.
4. **Estados de Superfície Honestos:** Capacidades programadas para as fases 02-07 exibem avisos de roteiro explícitos em vez de dados fabricados ou tocos não funcionais.
5. **Base de Acessibilidade:** Todos os emblemas de texto e estado semântico atendem ou excedem o WCAG 2.2 AA (texto normal do `>= 4.5:1`, texto primário do `>= 7.0:1`, aplicado pelo teste unitário automatizado `theme::tests::palettes_meet_wcag_aa_text_contrast`). A altura mínima interativa de hit é `34 px`.

---

## 2. Tokens de cores (Claro e escuro)

Temas suportam `Auto` (leia XDG Desktop Portal `org.freedesktop.portal.Settings::ReadOne("org.freedesktop.appearance", "color-scheme")` sobre a sessão D-Bus), `Light` (*Nordic Slate*), e `Dark` (*Carbon Graphite*).

### 2.1. Superfícies, Fronteiras e Tipografia

| Token | Luz (`Nordic Slate`) | Escuro (`Carbon Graphite`) | Utilização |
|---|---|---|---|
| `bg_canvas` | `#F7F8FA` | `#12151B` | Tela primária da janela |
| `bg_sidebar` | `#EFF2F6` | `#171B23` | Fundo do carril de navegação |
| `bg_surface` | `#FFFFFF` | `#1D222C` | Cartões, painéis, mesas |
| `bg_surface_elevated` | `#F2F5F9` | `#252C39` | Controles secundários, amostras |
| `border_subtle` | `#D8DEE9` | `#2C3443` | Linhas de cabos de cartão e de carris |
| `border_strong` | `#BCC6D6` | `#3B4559` | Dividentes, quadros activos |
| `text_primary` | `#161B22` | `#EDF1F7` | Títulos e cópia primária (`>= 14:1`) |
| `text_secondary` | `#4B5563` | `#B4BECA` | Descrições de suporte (`>= 7.4:1`) |
| `text_muted` | `#5B677A` | `#8B97A8` | Legendas, atalhos, metadados (`>= 4.6:1`) |
| `accent` | `#1D5FD1` | `#5B9BFF` | Ações primárias, indicador de navegação ativo (`>= 5.7:1`) |
| `accent_hover` | `#174EB0` | `#7DB1FF` | Hover / curso ativo |
| `accent_tint` | `#E7F0FD` | `#1E304F` | Preenchimento de navegação selecionado, superfície do hover |

### 2.2. Distintivos de Estado Semânticos

| Situação | Luz (`fg` / `bg`) | Escuro (`fg` / `bg`) | Significado |
|---|---|---|---|
| **Sincronizado** | `#157347` / `#E6F4EC` | `#6EE7B7` / `#132E24` | Daemon conectado / arquivo sincronizado |
| **Sincronização** | `#1D5FD1` / `#E7F0FD` | `#7DB1FF` / `#1E304F` | Transferência ativa / tag de estágio agendado |
| **Desligado Pined** | `#0F766E` / `#E6F6F4` | `#5EEAD4` / `#123236` | Localmente fixado para leituras offline |
| **Conflito** | `#9A4506` / `#FEF3C7` | `#FBBF24` / `#3A2B12` | Cópia de conflito local/remote preservada |
| **Erro** | `#B91C1C` / `#FEE2E2` | `#F87171` / `#3B181B` | Daemon offline / integridade ou erro de API |
| **Pausa** | `#475569` / `#E2E8F0` | `#CBD5E1` / `#28303E` | Sincronizar ou daemon manualmente em pausa |

---

## 3. Tipografia, Espaçamento e Iconografia

- **Escala de Tipo (`egui::TextStyle`):**
  - Ver Título: `22.0 pt` bold proporcional
  - Seção / Título do cartão: `15.5 pt` negrito proporcional
  - Corpo: `13.5 pt` proporcional
  - Navegação / Botão: `13.0 pt` proporcional
  - Legenda / Metadados: `11.5–12.0 pt` proporcional ou `12.5 pt` monoespaço para PIDs, tamanhos, caminhos
- **Grade Espacial 4px (`Spacing`):** `XS = 4`, `SM = 8`, `MD = 12`, `LG = 16`, `XL = 24`; Largura da barra lateral `224 px`; Raio de canto `SM = 6`, `MD = 10`, `PILL = 255`.
- **Iconografia Original:**
  - As fontes de SVG de desktop/embalamento vivem no `assets/icons/` (`clonedrive.svg`, `overview.svg`, `folder.svg`, `sync.svg`, `transfers.svg`, `settings.svg`).
  - Ícones GUI Runtime são pintados através de primitivas geométricas `egui::Painter` no `crates/desktop/src/icons.rs`, garantindo renderização HiDPI afiada sem dependências SVG rasterizer runtime.

---

## 4. Estrutura de navegação e atalhos de teclado

O aplicativo fornece todas as 10 visualizações de nível superior definidas em `docs/architecture/ARCHITECTURE.md` §4.7 com `en` completo e `pt-BR` localização ao vivo (`crates/core/src/i18n.rs`):

| Atalho | Ver (PT) | Ver (PT-BR) | Disponibilidade da Etapa |
|---|---|---|---|
| `Ctrl+1` | Visão geral | Visão geral | Ao vivo no Etapa 01 (status D-Bus, métricas, pausa/resumo) |
| `Ctrl+2` | Os Meus Arquivos | Meus arquivos | Fase 03 |
| `Ctrl+3` | Partilhado | Compartilharados | Fase 03 |
| `Ctrl+4` | Recentes | Recentes | Fase 03 |
| `Ctrl+5` | Estrelado | Favoritos | Fase 03 |
| `Ctrl+6` | Lixeira | Lixeira | Fase 03 |
| `Ctrl+7` | Transferências | Transferências | Fase 04 |
| `Ctrl+8` | Sincronizar e montagens | Sincronização | Fases 05-07 |
| `Ctrl+9` | Contas | Contagens | Etapa 02 |
| `Ctrl+0` / `Ctrl+,` | Configurações | Configuração | Ao vivo no Etapa 01 (Tema, Língua, Galeria do Sistema de Design) |
| `F5` | Atualizar o estado do servidor | Atualizar o estado do servidor | Viver na Etapa 01 |

---

## 5. Auditoria empírica Fedora 45 — Wayland, X11 e AccessKit (`H-03`)

Medida em **2026-12-09** no posto de trabalho de referência: **Fedora Linux 45 (GNOME Shell 51.1, kernel `7.3.7-300.fc45.x86_64`, Intel Core i5-13420H, `rustc 1.99.1`, `eframe 0.38.0`, binários de lançamento)** usando observadores passivos incorporados (`--audit-idle-secs 3` e `--audit-scroll-frames 240` sobre a tabela virtualizada da linha 1,000 em Configurações).

### 5.1. Resultados medidos (Estresse de Rolo Inativo 3 s e 240-Frame)

| Executar | Mostrar a Infra- Estrutura | Característica do `accesskit` | Inicialização a frio (`PERF-06`) | Repintas ociosas / 3 s (`PERF-04/05`) | Tiques de CPU (10 ms/tick) | PSS (`PERF-02`) | RSS | Tamanho binário |
|---|---|---|---|---|---|---|---|---|
| Idle (3 s) | Nativo Wayland | `false` (padrão) | **37 ms** | **0** (`4 -> 4`) | **0** | **49.2 MiB** (`50,337 KiB`) | 110.3 MiB | **17 MiB** |
| Idle (3 s) | Nativo Wayland | `true` | **74 ms** | **0** (`4 -> 4`) | **0** | **52.1 MiB** (`53,334 KiB`) | 113.3 MiB | **22 MiB** |
| Idle (3 s) | X11 / XWayland | `false` (padrão) | **61 ms** | **0** (`8 -> 8`) | **0** | **41.3 MiB** (`42,292 KiB`) | 76.1 MiB | **17 MiB** |
| Idle (3 s) | X11 / XWayland | `true` | **114 ms** | **0** (`8 -> 8`) | **0** | **44.0 MiB** (`45,088 KiB`) | 79.0 MiB | **22 MiB** |
| Estresse de rolagem (240 f, 1k linhas) | Nativo Wayland | `false` | 69 ms | N/A (parede `1,719 ms`, ~140 FPS) | 37 carrapatos | 49.9 MiB | 111.0 MiB | 17 MiB |
| Estresse de rolagem (240 f, 1k linhas) | Nativo Wayland | `true` | 57 ms | N/A (parede `1,713 ms`, ~140 FPS) | 38 carrapatos | 52.4 MiB | 113.5 MiB | 22 MiB |
| Estresse de rolagem (240 f, 1k linhas) | X11 / XWayland | `false` | 76 ms | N/A (parede `1,768 ms`, ~136 FPS) | 42 carrapatos | 41.6 MiB | 76.3 MiB | 17 MiB |
| Estresse de rolagem (240 f, 1k linhas) | X11 / XWayland | `true` | 94 ms | N/A (parede `1,730 ms`, ~139 FPS) | 42 carrapatos | 44.3 MiB | 79.1 MiB | 22 MiB |

### 5.2. Decisão relativa ao sistema de recursos próprios do AccessKit (`AD-UI-01`, `H-03`)

**Resultados empíricos:**
1. **Comportamento Inativo Reativo Verificado:** Ambos os nativos Wayland e X11/XWayland alcançado **exatamente as repintas `0` e os tiques de CPU `0`** sobre uma janela inativa de 3 segundos (`PERF-04`, `PERF-05`), com inicialização a frio entre **37 ms e 114 ms** (`PERF-06` alvo `<= 1,000 ms`) e PSS ocioso entre **41.3 MiB e 52.1 MiB** (alvo `PERF-02` `30–80 MiB`).
2. **AT-SPI Custo de rolagem inativa:** Com `eframe 0.38` + `accesskit_unix 0.24.2` e nenhum leitor de tela ativa consumindo eventos AT-SPI D-Bus, rolagem CPU sobrecarga em 240 quadros sobre linhas 1,000 foi negligenciável (`37` vs `38` carrapatos em Wayland; Marcações `42` vs `42` em X11).
3. **Medido overhead de habilitar o `accesskit` hoje:** Habilitando o `--features accesskit` adds **+5 MiB tamanho binário** (`17 -> 22 MiB`), **+2.8–3.0 MiB PSS**, e puxa `atspi 0.29` -> **`zbus v5.19.0` + `async-io`/`async-executor`** (duplicando tanto o `zbus` quanto o tempo de execução assync ao lado do `zbus v6.6.0` + `tokio`) do nosso espaço de trabalho.

**Decisão (`AD-UI-01`):**
- Manter o `accesskit` como um **recurso explícito de opt-in Cargo** (`crates/desktop/Cargo.toml`: `accesskit = ["eframe/accesskit"]`, desativado no `default`) durante os estágios 01-07.
- Re-benchmark com um leitor de tela AT-SPI ativo (GNOME Orca) contra a tabela de arquivos virtualizada 10,000 linha no estágio 03 (`T3.3`) e no estágio 08 (`T8.4`), e reavaliar habilitando por padrão uma vez que o `atspi` upstream migra para `zbus 6`.
