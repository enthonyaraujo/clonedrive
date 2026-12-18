# Como conectar sua conta do Google

[English](../../security/OAUTH_BYOC_GUIDE.md) · [Documentação](../README.md)

Você precisa do **ID do cliente** e da **chave secreta** de um aplicativo para computador criado no Google Cloud. Eles devem pertencer ao mesmo cliente. A senha da conta Google só é solicitada pelo Google no navegador.

## Criar as credenciais

1. No [Google Cloud Console](https://console.cloud.google.com/), crie ou selecione um projeto.
2. Abra **APIs e serviços → Biblioteca**, procure **Google Drive API** e clique em **Ativar**.
3. Em **Google Auth Platform**, preencha os dados da marca e defina o público. Use **Externo** para uma conta pessoal. Organizações Google Workspace podem escolher **Interno** para contas do próprio domínio.
4. Se o projeto externo estiver em **Teste**, adicione seu e-mail à lista de usuários de teste. O Google permite até 100 usuários nessa lista. Com o escopo do Drive, o token de renovação expira em sete dias. Quando o CloneDrive avisar, entre novamente. Os arquivos e as pastas vinculadas são preservados.
5. Em **Acesso a dados**, adicione os escopos `https://www.googleapis.com/auth/drive`, `openid`, `email` e `profile`. Consulte a [política de privacidade](../PRIVACY.md) para saber como são usados.
6. Acesse **Clientes → Criar cliente** e selecione **Aplicativo para computador**. Copie o ID, que termina em `.apps.googleusercontent.com`, e a chave secreta. Guarde ambos em local seguro.

Esse modo de configuração é chamado de BYOC. Cada usuário ou organização fornece as próprias credenciais e usa a cota do seu projeto. O CloneDrive não distribui um cliente OAuth compartilhado. Projetos pessoais mantidos em teste dispensam a verificação pública do aplicativo e a avaliação CASA. Para distribuição pública, confira os [requisitos de verificação](OAUTH_VERIFICATION_DOSSIER.md).

## Entrar pelo aplicativo

Na primeira abertura, preencha o formulário de conexão. Para adicionar outra conta, use **Contas e ajustes** (`Ctrl+9`). Marque **Meu projeto está em teste** apenas se for o caso. Cole os dois valores e selecione **Continuar no navegador**. Confira a conta e as permissões antes de autorizar.

Se o Google recusar o acesso, confira o tipo de cliente, a API ativada e a lista de usuários de teste. Em 15/12/2026, o endpoint do Google recusou a troca do código e a renovação sem `client_secret` com HTTP 400, mesmo para o cliente de computador. Se o chaveiro estiver bloqueado, desbloqueie-o antes de repetir.

## Entrar pelo terminal

No Bash, substitua o ID abaixo pelo seu. Digite a chave quando o terminal solicitar. O comando `read -s` oculta a entrada e evita gravá-la no histórico de comandos. Em projetos de teste, use `--mode personal`.

```bash
read -rs -p 'Chave secreta do cliente: ' CLONEDRIVE_BYOC_SECRET
echo
export CLONEDRIVE_BYOC_SECRET
clonedrive-cli auth login --mode byoc \
  --client-id "SEU_ID.apps.googleusercontent.com" \
  --client-secret-env CLONEDRIVE_BYOC_SECRET
unset CLONEDRIVE_BYOC_SECRET
```

Também é possível usar `--client-secret-stdin`. Nunca inclua a chave diretamente nos argumentos do programa.

## Como a autorização é protegida

O cliente se comunica diretamente com o Google por HTTPS usando `rustls`. A autorização usa PKCE com `S256`, um verificador aleatório de 48 bytes e um valor `state` de 256 bits comparado em tempo constante. O retorno do navegador é recebido apenas em `127.0.0.1`, em uma porta temporária. O serviço encerra o recebimento após o retorno, erro, divergência de estado ou 180 segundos. Se o prazo acabar, reinicie a conexão.

O serviço recusa redirecionamentos da API e endereços externos sem HTTPS. O chaveiro do Linux armazena os segredos via Secret Service (`oo7`). Se estiver indisponível, a conexão falha sem salvar tokens em texto simples. Os registros ocultam credenciais, códigos e parâmetros sensíveis mesmo no nível `TRACE`.
