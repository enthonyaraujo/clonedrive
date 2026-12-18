# Instalação, atualização e remoção

[English](../INSTALLATION.md) · [Documentação](README.md)

Baixe o pacote para seu sistema e o arquivo de mesmo nome com a extensão `.sha256` na [versão 1.0.0](https://github.com/enthonyaraujo/clonedrive/releases/tag/v1.0.0). Os três pacotes são para **x86-64**. Abra o terminal na pasta de downloads e siga apenas a seção da sua distribuição.

**Se a verificação falhar, interrompa a instalação.** Baixe também o arquivo `.sig` correspondente e o certificado `clonedrive-release.asc`. [Confira a assinatura GPG e a atestação do GitHub](security/VERIFY_RELEASE.md) antes de instalar.

Use uma sessão Wayland ou X11 com D-Bus e um chaveiro desbloqueado que ofereça o serviço `org.freedesktop.secrets`, como GNOME Keyring ou KWallet. A unidade virtual precisa de `/dev/fuse` e `fusermount3`. Os pacotes instalam o FUSE3 como dependência.

## Fedora 45

```bash
sha256sum -c clonedrive-1.0.0-4.fc45.x86_64.rpm.sha256
sudo dnf install ./clonedrive-1.0.0-4.fc45.x86_64.rpm
```

## Debian 12 e Ubuntu 24.04

```bash
sha256sum -c clonedrive_1.0.0-1_amd64.deb.sha256
sudo apt install ./clonedrive_1.0.0-1_amd64.deb
```

## Arch Linux

```bash
sha256sum -c clonedrive-1.0.0-1-x86_64.pkg.tar.zst.sha256
sudo pacman -U ./clonedrive-1.0.0-1-x86_64.pkg.tar.zst
```

## Primeira conexão

Abra **CloneDrive** pelo menu de aplicativos ou execute `clonedrive-gui`. Siga o [guia do Google OAuth](security/OAUTH_BYOC_GUIDE.md) e [escolha as pastas](USER_GUIDE.md). Se precisar iniciar o serviço ou verificar a instalação, execute os comandos abaixo com seu usuário, sem `sudo`.

```bash
systemctl --user daemon-reload
systemctl --user enable --now clonedrived.service
clonedrive-cli ping
clonedrive-cli doctor
```

## Atualização

Repita a instalação com o novo pacote e reabra a janela. No Fedora, o RPM solicita o reinício do serviço ativo ao fim da transação. Se ele estava parado, continuará parado. No Debian, Ubuntu e Arch, depois da atualização, execute na sua sessão gráfica os comandos abaixo.

```bash
systemctl --user daemon-reload
systemctl --user try-restart clonedrived.service
```

A revisão 4 do RPM preserva a fila, sessões de envio retomáveis e o progresso verificável dos downloads durante o encerramento. Sessões expiradas e downloads sem soma de verificação podem recomeçar do zero. Transferências pausadas ou canceladas, inclusive as canceladas por versões antigas, permanecem nesse estado. A migração do banco para o esquema 6 impede o uso de serviços anteriores com essa base.

## Remoção e dados locais

Para revogar o acesso, desconecte a conta antes de remover o programa. Pare o serviço com `systemctl --user disable --now clonedrived.service`. Escolha **um** comando conforme o sistema.

| Sistema | Comando |
|---|---|
| Fedora | `sudo dnf remove clonedrive` |
| Debian e Ubuntu | `sudo apt remove clonedrive` ou `sudo apt purge clonedrive` |
| Arch Linux | `sudo pacman -Rns clonedrive` |

O gerenciador de pacotes preserva os arquivos sincronizados, os pontos de montagem e os dados do usuário. Se quiser apagar as configurações, o estado do banco e o cache, confira antes se há edições pendentes e faça uma cópia. Os diretórios padrão são `~/.config/clonedrive`, `~/.local/state/clonedrive` e `~/.cache/clonedrive`. Confira também as entradas do CloneDrive no chaveiro da sessão.

## Compilação local

Com Rust, ferramentas de compilação e bibliotecas de desenvolvimento instaladas, execute `cargo build --release --locked --bins` na raiz do projeto. O serviço `clonedrived`, a interface `clonedrive-gui` e o utilitário `clonedrive-cli` ficam em `target/release/`. Para criar um pacote local, use o script correspondente.

```bash
./packaging/rpm/build-rpm.sh 1.0.0 dist
./packaging/deb/build-deb.sh 1.0.0 dist
./packaging/aur/build-arch-bin-pkg.sh 1.0.0 dist
```

A versão 1.0.0 não oferece AppImage nem Flatpak. A [decisão de empacotamento](architecture/ADR_PACKAGING_FLATPAK.md) explica as limitações de montagem FUSE e da integração com o serviço de usuário.
