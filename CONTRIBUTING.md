# Contributing to clonedrive

[Português (Brasil)](docs/pt-BR/CONTRIBUTING.md)

Thank you for contributing! Please review [AGENTS.md](AGENTS.md) and [docs/architecture/ARCHITECTURE.md](docs/architecture/ARCHITECTURE.md) before opening a pull request.

## Engineering Rules

1. **Language:** Source code, comments, identifiers, Conventional Commits, and technical documentation in `docs/` must be written in **English**. User-facing UI/CLI strings must be localized in both `en` and `pt-BR`.
2. **Safety:** Workspace crates enforce `#![forbid(unsafe_code)]`. Never log secrets or tokens, and never bypass XDG `0700` directory permissions or SQLite durability invariants.
3. **Architecture Boundaries:** `crates/desktop` (`clonedrive-gui`) must depend **only** on `clonedrive-core` and `clonedrive-ipc`. Never link `drive-api`, `sync-engine`, `transfer-engine`, `filesystem`, or `rusqlite` into the GUI binary.
4. **Honest Implementation:** Never stub unimplemented capabilities and present them as working.

## Mandatory Local Checks

Before submitting changes, run:

```bash
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo audit
cargo deny --locked check
```

## Licensing

Contributions are accepted under the dual `MIT OR Apache-2.0` license. See [LICENSE](LICENSE).
