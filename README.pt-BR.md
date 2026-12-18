# CloneDrive

[English](README.md) · [Baixar](https://github.com/enthonyaraujo/clonedrive/releases/latest) · [Documentação](docs/pt-BR/README.md)

O CloneDrive é um cliente nativo do Google Drive para Linux. Sincronize pastas, trabalhe offline ou acesse todo o Drive pelo gerenciador de arquivos. A sincronização e as transferências continuam mesmo com a janela fechada.

![Visão geral do CloneDrive com quatro transferências de exemplo](docs/images/clonedrive-pt-BR.png)

## Escolha como acessar seus arquivos

- **Sincronização de pastas** mantém as cópias locais e as da nuvem atualizadas nos dois sentidos. Espelhe todo o Meu Drive ou escolha pastas específicas.
- **Unidade virtual** permite abrir arquivos sob demanda pelo FUSE3. Antes de ficar sem internet, marque os arquivos ou pastas que deseja usar offline.
- **Múltiplas contas** permitem separar arquivos pessoais e de trabalho. Cada conta tem suas próprias pastas e seu próprio cache.

O CloneDrive se conecta diretamente ao Google e guarda as credenciais no chaveiro do Linux. Se um arquivo mudar no computador e na nuvem, você pode revisar as duas versões antes de decidir qual manter.

## Instalação no Linux

[Baixe o pacote assinado](https://github.com/enthonyaraujo/clonedrive/releases/latest) para seu sistema x86-64 e [verifique a assinatura](docs/pt-BR/security/VERIFY_RELEASE.md).

| Distribuição | Pacote | Gerenciador |
|---|---|---|
| Fedora 45 | `.rpm` | DNF |
| Debian 12 / Ubuntu 24.04 | `.deb` | APT |
| Arch Linux | `.pkg.tar.zst` | pacman |

Consulte o [guia de instalação](docs/pt-BR/INSTALLATION.md) para ver os comandos de instalação, atualização e compilação.

## Primeira conexão

1. [Crie um cliente OAuth do Google para computador](docs/pt-BR/security/OAUTH_BYOC_GUIDE.md). Você vai precisar do ID e da chave secreta do cliente.
2. Abra o CloneDrive, cole os dois valores e entre na conta Google pelo navegador.
3. Escolha a pasta local e inicie a sincronização. **Arquivos que já estiverem nessa pasta poderão ser enviados ao Drive.** Confira o conteúdo antes de continuar.

[Guia do usuário](docs/pt-BR/USER_GUIDE.md) · [Linha de comando](docs/pt-BR/CLI_REFERENCE.md) · [Privacidade](docs/pt-BR/PRIVACY.md) · [Como contribuir](docs/pt-BR/CONTRIBUTING.md)

Projeto independente, sem vínculo com o Google. Disponível sob as licenças [MIT](LICENSE-MIT) ou [Apache 2.0](LICENSE-APACHE).
