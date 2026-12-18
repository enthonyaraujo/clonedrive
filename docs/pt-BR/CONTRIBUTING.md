# Como contribuir com o CloneDrive

[English](../../CONTRIBUTING.md) · [Documentação](README.md)

Antes de abrir uma solicitação de alteração, leia as [diretrizes de engenharia](ENGINEERING.md) e a [arquitetura](architecture/ARCHITECTURE.md).

1. Escreva o código, os comentários e os identificadores em inglês. Mantenha a documentação principal em inglês e atualize a versão em português. Forneça os textos da interface e da linha de comando em `en` e `pt-BR`.
2. Preserve `#![forbid(unsafe_code)]`, as permissões `0700` dos diretórios XDG e as garantias de durabilidade do SQLite. Nunca registre segredos ou tokens.
3. Entre os componentes do projeto, `crates/desktop` só pode depender de `clonedrive-core` e `clonedrive-ipc`. Mantenha `drive-api`, `sync-engine`, `transfer-engine`, `filesystem` e `rusqlite` fora do binário da interface.
4. Descreva o que foi implementado e indique recursos incompletos e limitações.

## Verificações antes do envio

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo audit
cargo deny --locked check
```

As contribuições seguem a licença dupla [MIT](../../LICENSE-MIT) ou [Apache-2.0](../../LICENSE-APACHE).
