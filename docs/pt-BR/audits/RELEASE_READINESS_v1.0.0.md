# Validação do CloneDrive 1.0.0 para lançamento (`T10.3`)

[Original em inglês](../../audits/RELEASE_READINESS_v1.0.0.md) · [Documentação em português](../README.md)

## Assinaturas e atestações da 1.0.0

A [execução de publicação](https://github.com/enthonyaraujo/clonedrive/actions/runs/50370946128) na revisão `c33749fb33ca` verificou a tag original `f70a95d3e197` e recompilou os três pacotes usando essa tag. O CI no Fedora, as verificações GPG, a assinatura interna do RPM e a validação da atestação dos 13 arquivos passaram. O fluxo foi executado com `publish=false` para preservar a tag e atualizar a release existente somente após verificar os downloads. O teste com chave descartável rejeitou um DEB alterado e um arquivo adicional inesperado. Consulte o [guia de verificação](../security/VERIFY_RELEASE.md).

## Versão 1.0.0 para Linux x86-64 — 18/12/2026

A validação mais recente abrange o RPM no Fedora 45, o DEB no Debian 12 e Ubuntu 24.04 e o pacote do pacman no Arch Linux. Em contêineres descartáveis, foram verificadas a instalação com dependências, a resolução das bibliotecas dos três binários, a versão e as sugestões da CLI, os arquivos de integração e a remoção com preservação de arquivos de teste. A instalação não valida uma sessão gráfica completa.

O [CI no Fedora](https://github.com/enthonyaraujo/clonedrive/actions/runs/50364205469) passou com o checkout SHA-256. A suíte local registrou 177 testes aprovados, zero falhas e um ignorado. As auditorias passaram com avisos de manutenção para `ttf-parser`, `zbus_names`, `zvariant` e `zvariant_derive`. Os pacotes iniciais tinham somas SHA-256 e ainda não tinham assinatura digital. O teste de 24 horas foi interrompido e a validação completa com uma conta Google real continua pendente.

### Histórico das avaliações anteriores

## Fedora 45 candidato 1.0.0-4 — 2026-12-18

**Publicação autorizada com validação incompleta.** A suíte automatizada passou. O teste de estabilidade de 24 horas foi interrompido a pedido do mantenedor. A verificação com uma conta Google real permanece pendente. A avaliação histórica abaixo antecede esta compilação.

O candidato foi construído em x86_64 a partir de mudanças locais através do `2861d69de35b`. O RPM não assinado é o `dist/1.0.0-4-fedora-20261218/clonedrive-1.0.0-4.fc45.x86_64.rpm`. Seu SHA-256 é `678a28c06c9a0604d1d4296d13b1aeff08855d8d72d4edd9edf5864d83b8f1fb`. O pacote de estação de trabalho instalado ficou inalterado.

| Critério | Provas para este candidato | Trabalho restante |
|---|---|---|
| REL-01 | 177 passou, 0 falhou, um longo teste ignorado. A auditoria de cobertura TS-01 através do TS-16, o oráculo de sincronização 10,000-case, a recuperação SQLite e as montagens reais FUSE passaram. O banho curto correu 8 rodadas, preservou 2 corridas, recuperou 16 operações de diário interrompidas e passou 16 verificações de integridade. | A corrida de 24 horas foi interrompida. |
| REL-02 | Testes de regressão cobrem sincronização sem interface gráfica, isolamento de conta, transferências, manipulação de conflitos, deleções guardadas, montagens e controles de desktop. O menu da bandeja recebeu um clique D-Bus e passou a pasta configurada com espaços para um xdg-open instrumentado. | Esta é a cobertura de regressão. A matriz de paridade completa não foi recertificada manualmente contra o Google. |
| REL-03 | Todos os 10 testes STRIDE passaram. O Cargo Audit não encontrou vulnerabilidades relatadas e marcou quatro dependências não mantidas (ttf-parser, zbus_names, zvariant, zvariant_derive). O Cargo Deny passou em consultas, licenças, proibições e fontes. Todos os três binários ELF empacotados combinaram os IDs de compilação de lançamento e passaram as verificações PIE, RELRO, BIND_NOW e NX. | Siga os quatro avisos de manutenção. |
| REL-04 | O 2 GiB upload e download aumentou RSS medido em 12 MiB e 0 MiB, respectivamente. Os testes sem entrada conectados tiveram repintas ociosas zero em Wayland (10 s) e Xwayland isolado (12 s). A visão sintética do arquivo 10,000 mediu 95.4 e 49.8 FPS no hospedeiro, respectivamente. Quatro corridas de transferência tiveram zero quadros extras após a conclusão. | O host X11 recebeu entrada durante as medições ociosas. As corridas desligadas gravaram 3 quadros extra Wayland e 2 X11 extra sobre 5 s. Estes controles não repetem toda a campanha histórica de referência. |
| REL-05 | OAuth, atualização token, salvaguardas de armazenamento secreto e testes de reinício passados com credenciais sintéticas. Gerou um CycloneDX 1.5 SBOM com 588 componentes e atualizou os avisos. | Verifique o login, uma transferência interrompida, reconciliação e logout contra uma conta Google descartável. Não foram utilizados dados do usuário para esta verificação. |
| REL-06 | Só para o Fedora. SHA-256, RPM digeste, todos os 43 requisitos de dependência do host, entradas de desktop e a unidade systemd passou. As verificações de atualização e execução isoladas são descritas abaixo. | O RPM não está assinado. Debian e Arch estavam fora do escopo solicitado. Suas evidências mais antigas não certificam este candidato para um lançamento multidistribuição. |

### Atualize e reinicie as evidências

- Em um recipiente descartável offline do Fedora 45, o RPM install, a atualização e remoção de 3-para-4 preservou dois arquivos sentinela. Uma substituição de gravação para systemd-update-helper viu exatamente uma marca de reinicialização na atualização e nenhuma na instalação ou remoção limpas. Este teste de scriptlet usou pacotes `--nodeps` e locais não assinados. As verificações de dependência do host foram realizadas separadamente.
- Os gatilhos de arquivos systemd do Fedora consomem a marca após a transação com a semântica try-restart. Uma unidade de usuário temporária com um perfil isolado e barramento de sessão executou o servidor RPM anterior. Depois de substituir o executável de teste e definir o marcador, um alvo try-restart mudou seu PID de 712137 para 712172. O novo processo possuía o nome teste D-Bus e combinou com o binário de revisão 4 extraído. Não foi realizada nenhuma operação global de enqueue ou reinício do serviço instalado.
- A regressão de transferência recuperou zero de dois trabalhos antes da correção. Após a correção, ambos completaram byte-for-byte usando o prefixo de download salvo e uma sessão de upload reutilizável, mesmo com um deslocamento local intencionalmente obsoleto. Um teste separado de atualização do esquema 5 preservou os estados pausados e cancelados e a sessão de espelho pendente. O esquema 6 não pode ser aberto pelo antigo daemon. Tarefas já marcadas canceladas por uma compilação antiga nunca são revividas automaticamente.
- FUSE desvincular testes inicialmente atingiu a proteção de exclusão de 20% em pequenos dispositivos. A desconexão normal agora usa um dispositivo maior. Um teste separado verifica o bloco durável para uma pequena movimentação. Os limiares de produção não sofreram alterações.

### Reprodução e imersão notável

Formatação, verificação de alvo bloqueado e Clippy rígido passou, juntamente com `cargo audit`, `cargo deny --locked check` e a compilação de lançamento bloqueado. A suíte foi executada em uma unidade de usuário transiente com acesso FUSE usando `cargo test --locked --workspace --no-fail-fast -- --test-threads=1 --nocapture`.

O `resilience_fault_injection_soak_24h` otimizado separado começou no 15:25:18 UTC-03 em 18 de dezembro com três contas sintéticas, uma quota de CPU 30% e um limite de memória de 1 GiB. A unidade de usuário temporária é `clonedrive-rc4-soak-20261218.service`. A corrida foi interrompida mediante solicitação sem um resultado final do passe.

---

## Avaliação anterior

**Data:** 2026-12-15
**Versão do alvo:** `1.0.0` (espaço de trabalho `Cargo.toml` embaçado; **NO git tag, NO git push, NO GitHub Release publicado aguardando autorização explícita do mantenedor**)
**Máquina Verificada:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, Podman sem raízes (`fedora:45`, `ubuntu:24.04`, `archlinux:base`)

---

## 1. Histórico dos critérios de lançamento (`REL-01`..`REL-06`)

| Critério | Obrigação | Artefatos de prova | Veredito |
|---|---|---|---|
| **`REL-01`** | Integridade dos dados (16 cenários + `proptest` + `storage_journal` + 24h de molho) | [`docs/audits/SOAK_TEST_REPORT.md`](SOAK_TEST_REPORT.md), `tests/resilience/`, `scripts/run-soak-24h.sh` — 16/16 `TS-01`..`TS-16` PASS, 10,000-case `proptest` PASS, 60s 3 conta embebe (`159` rodadas, `114` TOCTOU corridas, `477` recuperação de falhas, `0` perda de dados, `PRAGMA integrity_check = ok`), Valgrind `0` vazamentos definitivos. | **CONDITIONAL GO** *(Portões automáticos 100% PASS; mantenedor para executar 24h durante a noite `./scripts/run-soak-24h.sh` e sintético Google E2E antes de cortar tag final `v1.0.0` * |
| **`REL-02`** | Paridade funcional (`33/33` P0 + `24/24` P1 verificada, características simuladas zero) | [`docs/audits/FUNCTIONAL_PARITY.md`](FUNCTIONAL_PARITY.md), [`docs/audits/TRACEABILITY_MATRIX.md`](TRACEABILITY_MATRIX.md), [`CHANGELOG.md`](../CHANGELOG.md) — 33/33 P0 e 24/24 P1 implementados e verificado; Itens P3 (`FM-14`, `SYNC-13`, `SYNC-14`, `LNX-11`) e P2 (`AUTH-08`, `SYNC-04`, `LNX-07`, `LNX-10`) documentados de forma transparente. | **PASS (GO)** |
| **`REL-03`** | Segurança (24/24 STRIDE + `cargo-audit` + `cargo-deny` + ELF endurecimento) | [`docs/security/SECURITY_AUDIT_REPORT.md`](../security/SECURITY_AUDIT_REPORT.md), `tests/security/` — 24/24 Ameaças STRIDE PASS, 0 Achados críticos/altos, 0 EVEs em 625 caixas trancadas, `deny.toml` limpo (`ignore = []`), `PIE` + `Full RELRO` + `NX` + zero `unsafe`. | **PASS (GO)** |
| **`REL-04`** | Desempenho (`B-01`..`B-09`, `PERF-01`..`PERF-10`, comparação Rclone) | [`docs/audits/BENCHMARK_REPORT.md`](BENCHMARK_REPORT.md), `benchmarks/` — `clonedrived` `13.3 MiB` PSS / `0%` CPU vs `rclone mount` `75.8 MiB` PSS (`5.7×` inferior), GUI `0` repintas ociosas (Wayland e X11), `157.1 FPS` em itens 10k, Critério `-74.8%` / `-80.1%` otimizações; Wayland Mesa/EGL `99.6 MiB` Desvio PSS documentado honestamente. | **PASS (GO)** |
| **`REL-05`** | OAuth Governança, Jurídica e SBOM | [`PRIVACY.md`](../PRIVACY.md), [`SECURITY.md`](../SECURITY.md), [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md), [`docs/security/OAUTH_VERIFICATION_DOSSIER.md`](../security/OAUTH_VERIFICATION_DOSSIER.md), `scripts/generate-sbom.py` — Pessoal/Teste + BYOC de primeira classe, zero credos não verificados, CycloneDX 1.5 SBOM (573 componentes), `MIT OR Apache-2.0`. | **PASS (GO)** |
| **`REL-06`** | Distribuição nativa do Linux (RPM, DEB, AUR; raiz zero no tempo de execução) | `packaging/{rpm,deb,aur}/`, [`docs/INSTALLATION.md`](../INSTALLATION.md), [`docs/architecture/ADR_PACKAGING_FLATPAK.md`](../architecture/ADR_PACKAGING_FLATPAK.md) — Limpar instalação, atualização, verificação de tempo de execução não-root e desinstalação limpa (preservando dados sincronizados pelo usuário) verificados no `fedora:45`, `ubuntu:24.04` e `archlinux:base`. | **PASS (GO)** |

---

## 2. Limites de escopo nas notas de lançamento

Todos os itens não-públicos API ou fora do escopo são transparentes em `CHANGELOG.md` com zero tocos simulados:
- `FM-14` ( integração privada do Google Photos — não disponível via Drive API v3)
- `SYNC-04` (Serverless push webhooks — mitigado através de sondagens adaptativas + gatilhos wake/reconectar)
- `SYNC-13` / `SYNC-14` (Cabeças de cliente de desktop privados e APIs de mutação de bloqueio empresarial)
- `LNX-07` (Sub-pacotes de emblema de gerenciador de arquivos dissociados opcionais — diferido para v1.1)
- `LNX-10` / `LNX-11` (AppImage ressalvas e Flatpak FUSE3/bubblewrap exclusion ADR)
- `AUTH-08` (Certificações OAuth em pacotes opcionais estritamente fixadas na futura revisão do Google e classificação CASA)

---

## 3. Autorização do mantenedor para publicar a versão `v1.0.0`

O mantenedor autorizou a publicação da versão 1.0.0 ao `enthonyaraujo/clonedrive` em 18 de dezembro.
