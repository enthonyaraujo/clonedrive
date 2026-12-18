# ADR: Estratégia de empacotamento Linux — Pacotes Nativos vs. AppImage (`LNX-10`) e Flatpak (`LNX-11`)

[Original em inglês](../../architecture/ADR_PACKAGING_FLATPAK.md) · [Documentação em português](../README.md)

**Situação:** Aceito (stage 10) — `T10.1`)
**Data:** 2026-12-15
**Âmbito:** Arquitetura de distribuição para `clonedrived`, `clonedrive-gui`, `clonedrive-cli`, `systemd --user`, ativação D-Bus, manipuladores MIME e montagem de unidade virtual FUSE3 sem privilégios.

---

## 1. Contexto

CloneDrive é um sistema de desktop Linux nativo de múltiplos componentes que combina:
1. Um daemon de fundo sem interface gráfica (`clonedrived`) gerenciado por `systemd --user` e sessão de ativação D-Bus (`org.clonedrive.Daemon1`).
2. Um sistema de arquivos virtual FUSE3 sem privilégios (`fuser` -> `/dev/fuse` + `/usr/bin/fusermount3`) montando unidades de usuário sob `~/Google Drive/<account>` acessíveis para gerenciar arquivos (Nautilus, Dolphin, Thunar) e aplicativos de host (LibreOffice, VS Code, mpv).
3. Sessão direta D-Bus comunicação com Freedesktop Secret Service (`org.freedesktop.secrets`), `org.freedesktop.Notifications`, `org.freedesktop.login1` (`PrepareForSleep`), `org.freedesktop.NetworkManager` e opcional `StatusNotifierWatcher`.
4. Manipuladores MIME de desktop registrados no sistema (`assets/mime/clonedrive-workspace.xml`, `org.clonedrive.WorkspaceOpener.desktop`) para os tocos `.gdoc`/`.gsheet`/`.gslides`.

---

## 2. Decisão

1. **Distribuição primária (`LNX-09`, P1 — Suportado para v1.0.0):** Pacotes de distribuição nativos — **Fedora RPM** (`packaging/rpm/clonedrive.spec`, COPR-pronto), **Debian/Ubuntu DEB** (`packaging/deb/`) e **Arch Linux AUR** (`packaging/aur/PKGBUILD`).
2. **Aplicativo (`LNX-10`, P2 — Avaliado, não recomendado como primário:** Documentado honestamente abaixo; Adiado como um pacote experimental opcional de GUI/CLI único-binário apenas se um usuário não aceita nenhum autostart `systemd --user` e nenhuma garantia FUSE3 aninhada.
3. **Flatpak (`LNX-11`, P3 — Fora do âmbito de aplicativo do v1.0.0):** Explicitamente rejeitado para v1.0.0 devido a incompatibilidades fundamentais da caixa de areia `bubblewrap` com montagem FUSE3 e orquestração do servidor `systemd --user`.

---

## 3. Avaliação técnica do AppImage (`LNX-10`)

AppImage empacota binários e bibliotecas compartilhadas em uma imagem squashfs montada em um caminho transiente (`/tmp/.mount_CloneDXXXXXX`) via FUSE em tempo de execução. A avaliação do CloneDrive sob AppImage expõe quatro limitações operacionais de concreto:

| Área | Restrição técnica observada | Impacto no CloneDrive |
|---|---|---|
| **Activação do `systemd --user` e D-Bus** | Os arquivos de unidade requerem um caminho `ExecStart=/usr/bin/clonedrived` absoluto estável. Usuários rotineiramente mover ou renomear arquivos `.AppImage` através de `~/Downloads` ou `~/Applications`, silenciosamente quebrando login autostart e ativação D-Bus, a menos que um daemon externo (`appimaged` / Gear Lever) reescreva caminhos unitários. | Quebra a sincronização de fundo sem interface gráfica do `LNX-02` através de reinicialização. |
| **Ciclo de vida FUSE aninhado** | O AppImage Type 2 em si depende do `libfuse2` (ou `libfuse3` em tempos de execução estáticos) para montar o `/tmp/.mount_*`. Invocando o host `/usr/bin/fusermount3` de dentro de um FUSE montado AppImage cria aninhados monte riscos de demolição no logout/crash e falha em sistemas mínimos do Fedora/Ubuntu faltando `libfuse2`. | Riscos montagens antigas (`VFS-09`) e falhas de montagem em instalações limpas do Fedora 45 / Ubuntu 24.04. |
| **Integração de Stub MIME e `.gdoc`** | Registrar `shared-mime-info` XML (`clonedrive-workspace.xml`) e `WorkspaceOpener.desktop` requer extrair arquivos do AppImage para `~/.local/share/mime/` e reescrever `Exec=` para o caminho atual `.AppImage`. | Manipulação de duplo-clique do `.gdoc` frágil (`VFS-07`). |
| **Ergonomia Multibinária** | O CloneDrive envia 3 binários coordenados (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) mais completações de conchas; AppImage é otimizado para aplicativos GUI de ponto único. | Invocação estranha da CLI (`CloneDrive.AppImage --cli ...`). |

**Veredito (`LNX-10`):** AppImage é tecnicamente possível apenas com UX degradado (extracção manual de desktop/MIME/unidades sistematizadas e nenhuma garantia aninhada-FUSE). Pacotes nativos de RPM, DEB e AUR oferecem segurança mais limpa, compatibilidade `glibc`/Mesa nativa e sobrecarga zero FUSE em FUSE.

---

## 4. Decisão formal de arquitectura sobre o Flatpak (`LNX-11`)

Flatpak executa aplicativos dentro de uma sandbox de espaço de nomes Linux sem privilégios (`bubblewrap`) com o `PR_SET_NO_NEW_PRIVS` ativado incondicionalmente. Isso cria barreiras de nível de kernel rígido para a arquitetura central do CloneDrive:

1. **`/dev/fuse` e Setuid bloqueados `fusermount3`:** Dentro do `bubblewrap`, o `/dev/fuse` não está exposto a aplicativos e o `PR_SET_NO_NEW_PRIVS` impede a execução do auxiliar setuid `/usr/bin/fusermount3`. Consequentemente, uma aplicativo Flatpak **não é possível montar uma unidade virtual FUSE3 visível pelo usuário** (`VFS-01`..`VFS-09`) em `~/Google Drive` para o hospedeiro Nautilus, Dolphin, LibreOffice, ou VS Code.
2. **Nenhum Portal XDG para Montes FUSE:** Nem o `xdg-desktop-portal` nem o `xdg-document-portal` fornecem uma API para clientes de nuvem de terceiros registrarem um sistema de arquivos FUSE3 ao vivo visível para processos host arbitrários.
3. **Isolamento da Ativação `systemd --user` e D-Bus da Máquina:** O portal `Background` da Flatpak (`org.freedesktop.portal.Background`) só suporta o lançamento do próprio aplicativo sandboxed; não suporta o registro de um daemon sem interface gráfica dissociado (`clonedrived.service`) com ativação nativa do host D-Bus (`org.clonedrive.Daemon1.service`) ou acesso CLI do host (`clonedrive-cli`).
4. **Conflito de Espelho do Sistema de Arquivos da Máquina Completo:** Arbitrário mirror sync roots (`~/Documents`, `~/Projects`, unidades externas) mais `inotify` assistindo iria exigir `--filesystem=host` e `--talk-name=org.freedesktop.secrets`, negando o modelo de segurança da caixa de areia de Flatpak enquanto ainda falha FUSE3.

**Veredito (`LNX-11`):** Flatpak é **Fora de alcance para v1.0.0**. CloneDrive NUNCA enviará uma construção degradada ou falsa de Flatpak que silenciosamente deixa cair FUSE3 suporte à unidade virtual (`AGENTS.md` §1 — Sem recursos simulados). A reavaliação é condicionada no suporte do portal Freedesktop para suporte FUSE3 com o escopo do usuário.

---

## 5. Consequências

- Todos os oleodutos de lançamento v1.0.0 compilam e verificam nativo **RPM** (Fedora / COPR), **DEB** (Ubuntu / Debian), e **AUR** Pacotes (`PKGBUILD`).
- Desinstalação de cada pacote nativo remove estritamente apenas os binários/unidades/ativos pertencentes ao pacote e **nunca apaga as pastas sincronizadas pelo usuário, `~/.config/clonedrive`, `~/.local/state/clonedrive` ou `~/.cache/clonedrive`**.
