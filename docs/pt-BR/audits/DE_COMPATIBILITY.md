# Compatibilidade com ambientes gráficos e gerenciadores de arquivos (`T8.4`)

[Original em inglês](../../audits/DE_COMPATIBILITY.md) · [Documentação em português](../README.md)

**Data:** 2026-12-14
**Etapa:** 08 — Integração de Desktop nativo Linux e Polonês CLI
**Requisitos abrangidos:** `LNX-01`, `LNX-06`, `LNX-07`
**Política de Honestidade (`AGENTS.md` §1 e `T8.4`):** Apenas os ambientes realmente executados e medidos em hardware ao vivo estão marcados **Verificado**. Ambientes de trabalho desinstalados estão explicitamente marcados **Ainda não testado em hospedeiro** — zero créditos de compatibilidade fabricados.

---

## 1. Ambiente de testes na máquina local

- **Distribuição:** Fedora lança 45 (Fortaleza Cinco)
- **Kernel:** `7.3.8-300.fc45.x86_64`
- **Ambiente de Trabalho:** GNOME Shell `51.2` (`XDG_CURRENT_DESKTOP=GNOME`, `XDG_SESSION_TYPE=wayland`)
- **Gerenciador de Arquivos Instalado:** Arquivos GNOME (`nautilus 51.2`)
- **Serviços de sessão observados ao vivo (`busctl --user list`):**
  - `org.freedesktop.portal.Desktop` (`xdg-desktop-portal-gnome` + `xdg-desktop-portal-gtk`) — O `org.freedesktop.appearance/color-scheme` devolveu o `u 1` (Prefer Dark).
  - `org.freedesktop.Notifications` — ativo (`gnome-shell` / `gjs`).
  - `org.kde.StatusNotifierWatcher` — ativo (extensão do AppIndicador `gnome-shell`).
  - `org.freedesktop.secrets` — ativo (`oo7-daemon`).
  - `/dev/fuse` (`crw-rw-rw-`) + `/usr/bin/fusermount3` (`3.18.3`, `-rwsr-xr-x`).

---

## 2. Matriz de Compatibilidade Empírica do Desktop

| Ambiente de Trabalho / Protocolo | Inicialização da GUI e Repintas Idle (`clonedrive-gui`) | Tema Auto (XDG Portal) / Luz / Escuro | Notificações (`org.freedesktop.Notifications`) | Bandeja Opcional (`ksni` SNI) | Navegar por Acionamento Virtual (`FUSE3`) e Espelho | Situação |
|---|---|---|---|---|---|---|
| **Fedora 45 — GNOME 51.2 (Wayland)** | Verificado: inicialização a frio do `86 ms`; laço reativo de repintação sem condições; Solução alternativa `accesskit=false` para GNOME 51 `H-03`; 83.1 FPS em itens 10k (`T3.3`) | Verificado: Portal `color-scheme=1` ao vivo; A chave de luz/escuro/auto persistiu atomicamente (`0600`) | Verificado: `NotificationCenter` ligado para `org.freedesktop.Notifications` vivo com EN/PT-BR e redaction secreta (`desktop_notify_tray_t82`) | Verificado: registro `ksni 0.3.9` ao vivo, atualização e desligamento limpo quando `StatusNotifierWatcher` está presente; Opt-out explícito testado | Verificado: FUSE3 RO sem privilégios + RW (`TS-02` 10k items, `TS-03` 25 níveis, `B-07` 500 MiB procurar em 60ms, `VFS-08` salvo seguro e unlink-enwhile-aberto, `TS-08` recuperação) compatível com Nautilus 51.2 | **Verificado (máquina ao vivo)** |
| **Fedora 45 — GNOME 51.2 (XWayland / X11)** | Verificado (`WAYLAND_DISPLAY=""`): inicialização a frio do `101 ms`, `spurious_repaints=0` sobre a janela de 2 s; 88.2 FPS em itens 10k (`T3.3`) | Verificado: Os temas Light/Dark/Auto renderizam limpo em X11/OpenGL (`glow`) | Verificado: mesma sessão D-Bus `org.freedesktop.Notifications` | Verificado: mesma sessão D-Bus SNI watcher + limpo `DegradedNoWatcher` codepath verificado para baunilha GNOME sem AppIndicator | Verificado: a montagem do kernel FUSE3 é agnóstico do protocolo de exibição | **Verificado (máquina ao vivo)** |
| **Plasma 6 do KDE (Wayland / X11 + Golfinho)** | * Ainda não testado na máquina (`dolphin` / sessão Plasma não instalada)* — usa `winit`/Wayland/X11 + `egui_glow` padrão | Usa o `org.freedesktop.portal.Settings` padrão (`color-scheme`) | Usa o `org.freedesktop.Notifications` padrão | Usa o `org.kde.StatusNotifierWatcher` nativo através do `ksni` | Montagem POSIX FUSE3 padrão (`~/Google Drive/<account>`) | **Validação manual pendente da VM do KDE (Stage 10)** |
| **Xfce 4 (X11 + Thunar)** | * Ainda não testado na máquina (sessão `thunar` / Xfce não instalada)* — Infraestrutura X11 verificada através do XWayland | Selecção Manual Luz/Escreve suportada se o portal não existir | Usa o `org.freedesktop.Notifications` padrão | Usa o `org.kde.StatusNotifierWatcher` (plugin-comunicador de status xfce4-) ou degrada-se de forma limpa | Montagem POSIX FUSE3 padrão (`~/Google Drive/<account>`) | **Validação Manual Pendente da VM do Xfce (Stage 10)** |

### Verificações de Integração do Ambiente de Trabalho Verificadas pela Chave (Fedora 45)
- `systemd-analyze --user verify` on `packaging/systemd/clonedrived.service`: **PASS (0 avisos, 0 erros)**; `NoNewPrivileges` intencionalmente omitido para preservar compatibilidade sem privilégios `/usr/bin/fusermount3` setuid.
- `desktop-file-validate` on `assets/desktop/org.clonedrive.CloneDrive.desktop` & `assets/desktop/org.clonedrive.WorkspaceOpener.desktop`: **PASS (erros de 0 dicas)**.
- `update-mime-database` on `assets/mime/clonedrive-workspace.xml`: **PASS** (`*.gdoc`, `*.gsheet`, `*.gslides`, `*.gdraw`, `*.gform` registrado de forma limpa -> `clonedrive-cli open-stub %f` com `T-E03` HTTPS allowlist).
- Diagnósticos offline do `clonedrive-cli doctor`: **PASS** (limpo, zero stderr perdido, zero vazamento secreto).

---

## 3. Estudo de viabilidade técnica e decisão formal: Emblemas e Menus de Contexto (`LNX-07`, P2)

### 3.1. Gestores de Arquivos Alvo e APIs de Extensão Nativa

| Gerenciador de arquivos | Mecanismo de Extensão | Impacto na Dependência do Tempo de execução | Empacotamento e ABI Risco de Estabilidade |
|---|---|---|---|
| **Arquivos GNOME (Nautilus 43+/51+)** | `libnautilus-extension-4` (plugin C/Rust `.so`) ou `nautilus-python` (sessão de chamada de script Python D-Bus) | `nautilus-python` is **não instalado por padrão** no Fedora 45 Workstation (`rpm -q nautilus-python` -> não instalado). Nativo C ABI `.so` deve ser reconstruído por GNOME SONAME bump. | Médio-Alto: GTK4/Nautilus ABI muda em todas as versões do Fedora; O script Python evita quebras do ABI, mas adiciona uma dependência de execução Python + GI. |
| **Dolphin do KDE (Plasma 6 / KF6)** | `KFileItemActionPlugin` (menu de contexto) + `KOverlayIconPlugin` (emblemas) compilado como plug- ins C++/Qt6 `.so` | Requer `kf6-kio-devel`, `qt6-qtbase-devel`, C++ toolchain — completamente separado do espaço de trabalho CloneDrive puro-Rust. | Alta: fortemente acoplado aos Frameworks 6 do KDE SONAME; deve ser embalado como um subpacote opcional isolado (`clonedrive-dolphin`). |
| **Xfce Thunar** | 'Plugin' de biblioteca partilhada do `thunarx-3` C (`ThunarxMenuProvider`) | Requer cabeçalhos `Thunar-devel` / GTK3 C; O Thunar não expõe uma API de sobreposição de emblema leve estável comparável ao Dolphin/Nautilus sem atributos de metadados GIO. | Médio: plugin ABI GTK3 separado dos binários do Rust do núcleo. |

### 3.2. Requisitos de arquitetura dissociados (não negociáveis)

Se/quando implementado, **zero** código do plugin do gerenciador de arquivos pode nunca ligar em `clonedrived`, `clonedrive-gui`, ou `clonedrive-cli`, nem abrir diretamente bancos de dados SQLite. Any optional extension MUST be an isolated, read-only D-Bus client calling a future lightweight method (e.g., `org.clonedrive.Sync1::GetPathStatus(path) -> ("synced" | "Sincronização" | "conflito" | "offline_pined" | "desencaminhado")`) with aggressive short timeouts (`<= 50 ms`) so file managers can never stall.

### 3.3. Decisão formal de arquitetura (`LNX-07` — Resumo ADR)

- **Decisão:** **Defere extensões emblemáticas/menu de contexto (`LNX-07`, Priority P2) para pós-v1.0 (`v1.1` sub-pacotes de distribuição opcionais: `clonedrive-nautilus`, `clonedrive-dolphin`, `clonedrive-thunar`).**
- **Razão:**
  1. **Higiene de núcleo zero e dependência:** Manter C++/Qt6 (`KF6`), GTK3 (`thunarx-3`) e Python/GI (`nautilus-python`) fora do v1.0 preserva um espaço de trabalho 100% puro-Rust, auditável, de construção rápida (`REL-03`, `REL-06`).
  2. **Cobertura funcional completa já entregue:** Os usuários já possuem controles completos de Sincronização, Pinagem Offline, Compartilhamento e Conflito dentro do `clonedrive-gui`, `clonedrive-cli`, notificações de desktop nativas, bandeja SNI opcional e navegação POSIX perfeita dentro do Nautilus/Dolphin/Thunar via FUSE3 (`VFS-01`..`VFS-09`, `LNX-06`).
  3. **Limpar o Caminho de Atualização para o v1.1:** Como o `clonedrived` já expõe interfaces limpas e livres de fichas de sessão D-Bus (`org.clonedrive.*`), sub-pacotes opcionais v1.1 podem consultar status sobre D-Bus sem alterar invariantes de núcleo ou armazenamento.
