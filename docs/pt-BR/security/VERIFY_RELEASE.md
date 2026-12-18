# Como verificar um download do CloneDrive

[English](../../security/VERIFY_RELEASE.md) · [Instalação](../INSTALLATION.md)

Baixe o pacote, a assinatura de mesmo nome com extensão `.sig` e o [certificado público](../../../packaging/clonedrive-release.asc) na [página da versão](https://github.com/enthonyaraujo/clonedrive/releases/latest). Guarde os três arquivos na mesma pasta. Se alguma verificação falhar, interrompa a instalação.

## Confirmar a identidade da chave

A impressão digital completa da chave principal é **`3A52 D2A8 8D64 C21D 418D 4782 44DB 74F5 3461 310F`**. A subchave usada para assinar os pacotes é `3EE1 3E7D B032 21BD 4233 C5F8 064C 4649 5726 EEC1`. Confira a impressão digital principal com uma cópia de confiança. Obter a chave e o pacote da mesma fonte não comprova, por si só, a identidade do publicador.

Na pasta de downloads, execute o exemplo no Bash. Substitua o valor de `package` pelo [nome do pacote da sua distribuição](../INSTALLATION.md).

```bash
(
  set -eu
  package=clonedrive_1.0.0-1_amd64.deb
  export GNUPGHOME
  GNUPGHOME=$(mktemp -d)
  trap 'gpgconf --kill gpg-agent; rm -rf -- "$GNUPGHOME"' EXIT
  gpg --batch --import clonedrive-release.asc
  test "$(gpg --with-colons --list-keys | awk -F: '$1=="fpr"{print $10}')" = \
    $'3A52D2A88D64C21D418D478244DB74F53461310F\n3EE13E7DB03221BD4233C5F8064C46495726EEC1'
  gpg --verify "$package.sig" "$package"
)
```

O chaveiro temporário não recebe atribuições pessoais de confiança. Por isso, o GPG pode informar que a confiança é desconhecida mesmo quando a assinatura é válida. Se a assinatura for inválida, faltar uma chave ou a impressão digital divergir, pare. Para conferir a lista de hashes, execute `gpg --verify SHA256SUMS.sig SHA256SUMS` dentro dos parênteses acima, antes do fechamento. Depois, com o pacote na mesma pasta, use `sha256sum --check --ignore-missing SHA256SUMS`.

## Verificações por distribuição

- **Fedora** — O RPM também contém uma assinatura interna. Após conferir a impressão digital, use `sudo rpmkeys --import clonedrive-release.asc` se quiser confiar nessa chave para pacotes RPM em todo o sistema. Execute `rpmkeys --checksig --verbose ./clonedrive-1.0.0-4.fc45.x86_64.rpm` e confira o resultado da assinatura.
- **Debian e Ubuntu** — Verifique o arquivo `.sig` antes de instalar o DEB. O APT não confere essa assinatura separada ao instalar um arquivo local.
- **Arch Linux** — Mantenha o arquivo `.pkg.tar.zst.sig` ao lado do pacote. Depois de conferir a impressão digital, se quiser autorizar a chave no pacman para todo o sistema, execute `sudo pacman-key --add clonedrive-release.asc` e `sudo pacman-key --lsign-key 3A52D2A88D64C21D418D478244DB74F53461310F`. Mantenha a verificação de assinaturas ativada.

## Confirmar a origem no GitHub

Com uma versão recente da CLI do GitHub, informe o nome do pacote e execute o comando abaixo. Ele verifica o repositório, o fluxo de publicação e a branch. Para usar a atestação baixada, acrescente `--bundle provenance.sigstore.json`.

```bash
package=clonedrive_1.0.0-1_amd64.deb
gh attestation verify "$package" --repo enthonyaraujo/clonedrive \
  --signer-workflow enthonyaraujo/clonedrive/.github/workflows/release.yml \
  --source-ref refs/heads/main
```

A recompilação assinada da 1.0.0 usa a tag original em `f70a95d3e197`. A atestação identifica a revisão posterior do fluxo na `main` que realizou a compilação. Os pacotes anteriores sem assinatura têm hashes diferentes. Baixe o pacote e os arquivos de verificação atualizados juntos.

## Publicação e manutenção da chave

Em **Actions → Signed Linux release → Run workflow**, selecione `main` e informe a versão do `Cargo.toml` sem o prefixo `v`. Por padrão, o fluxo publica uma nova versão depois dos testes, da assinatura e das verificações. Desmarque **Publish** para gerar o conjunto verificado sem alterar as releases. Os dois modos geram atestações públicas no GitHub. O fluxo normal impede a substituição de tags existentes.

Somente a etapa de assinatura recebe a subchave protegida e a senha exclusiva do ambiente `release-signing`. Mantenha cópias de segurança protegidas e separadas da chave de certificação, da senha e do certificado de revogação. Revise com atenção as mudanças na `main` e nos scripts de publicação. Renove ou substitua a subchave antes do vencimento em dezembro de 2029. Atualize em conjunto as impressões digitais, o certificado público, os dois segredos do ambiente e os guias nos dois idiomas. Em caso de comprometimento, suspenda a assinatura, revogue a chave afetada e publique a revogação antes de distribuir novos pacotes.
