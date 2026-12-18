# Política de privacidade

[English](../../PRIVACY.md) · [Documentação](README.md)

Vigente desde 15 de dezembro de 2026. O [CloneDrive](https://github.com/enthonyaraujo/clonedrive) é um aplicativo de código aberto para Linux, distribuído sob MIT ou Apache-2.0.

## Comunicação com o Google

O computador se comunica diretamente com os serviços de autenticação do Google (`accounts.google.com`, `oauth2.googleapis.com`) e com a API do Drive (`www.googleapis.com`) por HTTPS/TLS. O projeto não opera servidores intermediários para receber arquivos, nomes, metadados ou credenciais. O aplicativo não coleta telemetria, estatísticas de uso, identificadores de publicidade nem relatórios de falhas.

## Permissões solicitadas

Ao conectar uma conta por OAuth 2.0 com PKCE, você autoriza o uso dos seguintes escopos.

- `https://www.googleapis.com/auth/drive` permite pesquisar, enviar, baixar, exportar e sincronizar arquivos, gerenciar permissões, revisões e lixeira e ler conteúdo na unidade virtual FUSE3.
- `openid`, `email` e `profile` identificam a conta pelo identificador estável do Google (`sub`) e permitem mostrar o nome e o e-mail na interface e no terminal.

## Armazenamento no computador

Cada conta usa diretórios privados (`0700`) e arquivos de estado restritos ao usuário (`0600`). Os caminhos padrão são os seguintes.

- O chaveiro da sessão guarda tokens e segredos OAuth via Secret Service (`oo7`). Se o chaveiro estiver indisponível, o aplicativo recusa o armazenamento em texto simples.
- O banco `~/.local/state/clonedrive/accounts/<uuid>/state.sqlite` contém metadados e o estado da sincronização.
- O diretório `~/.cache/clonedrive/accounts/<uuid>/` contém o cache de conteúdo e miniaturas, sujeito aos limites configurados.
- Os diagnósticos locais, inclusive os enviados ao `systemd-journald`, filtram cabeçalhos de autorização, tokens, segredos e parâmetros sensíveis do OAuth até no nível `TRACE`.

## Uso limitado

O uso e a transferência de informações recebidas das APIs do Google seguem a [política de dados do usuário dos serviços de API do Google](https://developers.google.com/terms/api-services-user-data-policy), inclusive os requisitos de uso limitado. Os dados são usados apenas para gerenciar arquivos, sincronizar, disponibilizar conteúdos offline e montar a unidade virtual. O projeto não vende esses dados, não os repassa a terceiros e não os utiliza em publicidade ou treinamento de modelos de IA. Os mantenedores não recebem acesso ao seu Drive.

## Revogação e exclusão

Desconecte a conta no aplicativo com a opção de revogação marcada ou use `clonedrive-cli auth logout <ACCOUNT_ID>`. Você também pode revogar o acesso nas [permissões da sua Conta Google](https://myaccount.google.com/permissions).

A remoção de `~/.config/clonedrive`, `~/.local/state/clonedrive` e `~/.cache/clonedrive` apaga configurações, metadados e conteúdo em cache. Confira se há alterações pendentes antes de fazer a limpeza. Os arquivos já sincronizados nas pastas espelhadas e no Google Drive permanecem nesses locais.
