# Dossiê de verificação e avaliação de segurança do Google OAuth (`AUTH-08` / `REL-05`)

[Original em inglês](../../security/OAUTH_VERIFICATION_DOSSIER.md) · [Documentação em português](../README.md)

**Projeto:** CloneDrive (Native Linux Google Drive Client em Rust)
**Etapa:** 10 — Empacotamento, Conformidade OAuth e versão v1.0.0 (`T10.2`)
**Data:** 2026-12-15
**Estado da Política:** **BYOC e Modo pessoal fornecido apenas pelo usuário — IDs ou Segredos de Cliente OAuth em conjunto zero**

---

## 1. Política de Distribuição Pública OAuth (v1.0.0)

O CloneDrive adota um modelo de governança OAuth de zero-servidor de propriedade pura:

1. **Modos de primeira classe (modo BYOC e pessoal) — Credenciais de Pacote Zero:**
   - **BYOC (Traga Suas Próprias Credenciais):** Cada usuário ou organização final cria seu próprio Google Cloud Console Desktop OAuth Client ID e Client Secret e fornece-os diretamente no `clonedrive-gui` ou `clonedrive-cli`. As credenciais são armazenadas criptografadas exclusivamente no Freedesktop Secret Service (`oo7`).
   - **Modo pessoal / de teste:** Usuários mantendo seu projeto pessoal do Google Cloud em status `Testing` (até 100 usuários de teste); A expiração de 7 dias com ficha de atualização foi revelada de forma transparente em GUI, CLI e [`docs/security/OAUTH_BYOC_GUIDE.md`](OAUTH_BYOC_GUIDE.md)) não requer nenhuma verificação do aplicativo do Google OAuth ou avaliação CASA.
2. **Credenciais de Pacote Zero:**
   - CloneDrive faz **NOT** incorporar IDs de clientes compartilhados do OAuth ou segredos em binários de código fonte ou lançamento (`AGENTS.md` §3.4).

---

## 2. Sem Invariante de Nível CASA Pré- Assumido

O escopo `https://www.googleapis.com/auth/drive` do Google Drive é classificado pelo Google como um **Âmbito de aplicativo restrito**. Se um cliente 100% do lado do cliente, zero-backend open-source cliente de desktop requer um **Avaliação de segurança de aplicativos em nuvem (CASA)** — e, em caso afirmativo, qual o nível (título 1, nível 2 ou nível 3) aplicável — é determinado **exclusivamente pelo Google Trust e Segurança** durante a revisão formal da verificação do OAuth.

- **Estado de Classificação Oficial Atual:** * Não aplicável — O CloneDrive fornece apenas BYOC / Modo Pessoal.*
- **Regra obrigatória:** A documentação e as notas de lançamento do CloneDrive NUNCA DEVE reivindicar a certificação CASA ou pré-assumir uma camada CASA específica antes da confirmação por escrito do Google.

---

## 3. Dossiê de Verificação Técnica (Pronto para envio opcional do Google)

### 3.1. Identidade da Aplicativo e Fluxo de Dados do Cliente Puro

```mermaid
flowchart LR
    U["Linux Desktop User\n(Non-Root Session)"] -->|"Loopback 127.0.0.1 PKCE S256"| D["clonedrived\n(Local Rust Daemon)"]
    D <-->|"HTTPS TLS 1.3 (rustls)\nDirect — Zero Proxy"| G["Google OAuth 2.0 &\nGoogle Drive API v3"]
    D <-->|"Session D-Bus\nEncrypted at Rest"| K["Freedesktop Secret Service\n(gnome-keyring / kwallet)"]
    D <-->|"Local 0700/0600"| S["Local SQLite WAL &\nBounded Cache"]
```

- **Servidores de infraestrutura:** **Nenhuma (`0`)**. Nenhum servidor operado pelo desenvolvedor recebe códigos OAuth, atualizar tokens, acessar tokens ou dados do Drive do usuário.
- **Segurança da aplicativo instalada:** Usa RFC 8252 loopback redirecionar estritamente no `127.0.0.1:<ephemeral>` (ouvinte de uso único, tempo limite 180s), PKCE `S256` (>= 48-byte CSPRNG verificador), e verificação constante de 256 bits CSRF `state`.

### 3.2. Justificação de âmbito restrito

| Âmbito de aplicativo OAuth solicitado | Classificação | Justificação Funcional Estrita |
|---|---|---|
| `https://www.googleapis.com/auth/drive` | Restrito | Necessário para a paridade completa do cliente desktop: navegação My Drive e unidades compartilhadas, sincronização bidirecional da pasta (`changes.list`, uploads/downloads reutilizáveis), permissões/revisions inspetor, gerenciamento de lixeira e streaming de unidade virtual FUSE3 sem privilégios. `drive.file` é insuficiente porque os usuários de desktop devem acessar e sincronizar arquivos de unidade existentes criados fora do CloneDrive. |
| `openid`, `email`, `profile` | Não sensível | É necessário ancorar cada conta vinculada permanentemente na reivindicação imutável do `sub` da Google (prevenindo a divisão de dados no renome de email) e exibir a identidade da conta em UI/CLI multi-conta. |

### 3.3. Pacote de evidência de segurança e conformidade

| Requisitos de verificação | Artefacto de concreto no repositório | Situação |
|---|---|---|
| Política de Privacidade e Google Limited Use Divulgação | [`PRIVACY.md`](../PRIVACY.md) | **Completar** |
| Política de divulgação de vulnerabilidade | [`SECURITY.md`](../SECURITY.md) | **Completar** |
| Modelo de ameaça STRIDE (24/24 ameaças) | [`docs/security/THREAT_MODEL.md`](THREAT_MODEL.md) | **Completar** |
| Auditoria de segurança formal e relatório de endurecimento do ELF | [`docs/security/SECURITY_AUDIT_REPORT.md`](SECURITY_AUDIT_REPORT.md) (`0` Crítico/Alto) | **Completar** |
| SCA de cadeia de abastecimento (`cargo-audit`, `cargo-deny`) | `.github/workflows/ci.yml`, `deny.toml` (`0` CVEs, `ignore = []`) | **Completar** |
| Projeto de Lei de Materiais de Software (SBOM) | CycloneDX 1.5 JSON (`scripts/generate-sbom.py`, `.github/workflows/release.yml`) | **Completar** |
| Atribuição de Licença de Terceiros | [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md), `LICENSE-MIT`, `LICENSE-APACHE` | **Completar** |
| Documentação de Configuração pessoal / BYOC | [`docs/security/OAUTH_BYOC_GUIDE.md`](OAUTH_BYOC_GUIDE.md) | **Completar** |

### 3.4. Lista de Verificação de Submissão do Mantenedor (Apenas se as Credenciais Ajuntadas forem Perseguidas Mais Tarde)

- [ ] Register official domain e host publicou `PRIVACY.md` em uma URL HTTPS verificada correspondente ao Google Cloud OAuth Consent Screen.
- [ ] Salvar vídeo de demonstração do YouTube mostrando OAuth tela de consentimento, loopback PKCE login, navegação de arquivos, sincronização e FUSE3 montagem no `clonedrive-gui`.
- [ ] Enviar pedido de verificação OAuth no Console Google Cloud anexando este dossiê e diagrama de fluxo de dados do lado do cliente puro.
- [ ] Grave a resposta de classificação CASA escrita da Google neste arquivo e complete qualquer avaliação necessária antes de permitir qualquer `client_id` empacotado.
