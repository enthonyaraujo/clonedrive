# Política de segurança

[English](../../SECURITY.md) · [Documentação](README.md)

A série `1.0.x` recebe atualizações de segurança. Se usa uma versão de pré-lançamento anterior à 1.0.0, atualize para a série atual.

## Como comunicar uma vulnerabilidade

**Envie um [relato privado pelo GitHub](https://github.com/enthonyaraujo/clonedrive/security/advisories/new).** Evite divulgar a falha em uma issue pública. Inclua o componente afetado, os passos para reproduzir o problema ou uma prova de conceito, o impacto possível e eventuais medidas de mitigação. Remova dados pessoais e credenciais dos exemplos.

A meta é confirmar o recebimento em até 72 horas e fazer a triagem e a avaliação de gravidade em até sete dias. A equipe trabalhará com você para verificar a correção e publicar um aviso de segurança junto com a versão corrigida.

## Controles de segurança

O [modelo de ameaças](security/THREAT_MODEL.md) e a [auditoria](security/SECURITY_AUDIT_REPORT.md) descrevem os 24 cenários STRIDE e as medidas de proteção.

- Os componentes Rust do projeto usam `#![forbid(unsafe_code)]`. O cliente HTTPS usa `reqwest` e `rustls` com TLS 1.2 ou superior, valida certificados e recusa redirecionamentos automáticos. O arquivo `deny.toml` proíbe `openssl-sys`.
- Tokens e segredos usam `secrecy::SecretString` e `zeroize`. O serviço de segredos do Linux é o único meio de persistência. O cliente não expõe tokens em mensagens D-Bus nem em registros, inclusive no nível `TRACE`.
- O programa roda sem privilégios de administrador. Diretórios privados usam `0700` e arquivos de configuração e banco usam `0600`. A montagem FUSE é restrita ao proprietário. O cliente usa `O_NOFOLLOW`, valida nomes remotos e restringe os endereços HTTPS abertos no navegador.
- O diário `storage_journal` usa quatro fases, com `fsync`, substituição atômica e SQLite WAL. As verificações de `headRevisionId` e `revisions.list` protegem edições concorrentes. Exclusões sincronizadas vão para a lixeira. Lotes acima de 50 arquivos ou 20% da pasta exigem confirmação.
- O projeto mantém `Cargo.lock`, executa `cargo audit` e `cargo deny` no CI e distribui o inventário CycloneDX 1.5 e o arquivo `SHA256SUMS` com os pacotes.
