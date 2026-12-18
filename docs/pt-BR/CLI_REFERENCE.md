# Referência da linha de comando do CloneDrive

[English](../CLI_REFERENCE.md) · [Documentação](README.md)

O `clonedrive-cli` controla o serviço `clonedrived` pelo D-Bus da sessão. Também permite configurar o aplicativo, abrir documentos do Workspace, gerar sugestões para o shell e executar diagnósticos sem o serviço ativo. Substitua os valores entre `<` e `>` pelos identificadores correspondentes antes de executar os exemplos.

## Opções globais

| Opção | Função |
|---|---|
| `--json` | Gera saída JSON para automação. |
| `--lang <en\|pt-BR>` | Define o idioma da saída. |
| `--account <UUID>` | Seleciona a conta que receberá o comando. |
| `--bus-name <NAME>` | Define o nome do serviço D-Bus. O padrão é `org.clonedrive.Daemon1`. |

## Códigos de saída

- `0` indica sucesso. O diagnóstico pode incluir avisos.
- `1` indica falha na operação, serviço inacessível, entrada inválida, endereço recusado ou falha crítica no diagnóstico.
- `2` indica uso incorreto dos argumentos.

## 1. Controle do serviço

```bash
clonedrive-cli ping
clonedrive-cli status --json
clonedrive-cli version --json
clonedrive-cli pause
clonedrive-cli resume
clonedrive-cli reload
```

## 2. Autenticação e Contas (`auth`)

```bash
# Listar e consultar contas vinculadas
clonedrive-cli auth list --json
clonedrive-cli auth status <ACCOUNT_ID> --json

# Autenticar com o cliente OAuth para computador. Escolha apenas um dos modos abaixo.
read -rs -p 'Chave secreta: ' CLONEDRIVE_BYOC_SECRET
echo
export CLONEDRIVE_BYOC_SECRET
clonedrive-cli auth login --mode byoc --client-id <CLIENT_ID> --client-secret-env CLONEDRIVE_BYOC_SECRET
unset CLONEDRIVE_BYOC_SECRET
clonedrive-cli auth login --mode personal --client-id <CLIENT_ID> --client-secret-stdin

# Sair e revogar o acesso
clonedrive-cli auth logout <ACCOUNT_ID>
```

> Nunca passe os segredos do cliente OAuth como argumentos na linha de comando — use `--client-secret-env` ou `--client-secret-stdin` para que os segredos nunca apareçam no `/proc/<pid>/cmdline`.

## 3. Gerenciador de arquivos em nuvem (`ls`, `search`, `mkdir`, `mv`, `cp`, `trash`, `restore`, `info`, `export`, `quota`, `upload`, `download`)

```bash
clonedrive-cli ls --view my-drive --json
clonedrive-cli ls --view shared-drives --json
clonedrive-cli search "quarterly" --local-only --json
clonedrive-cli mkdir "Reports" --parent root
clonedrive-cli mv --to <DEST_FOLDER_ID> <FILE_ID_1> <FILE_ID_2>
clonedrive-cli cp --to <DEST_FOLDER_ID> <FILE_ID>
clonedrive-cli trash <FILE_ID_1> <FILE_ID_2>
clonedrive-cli restore <FILE_ID_1>
clonedrive-cli info <FILE_ID> --refresh --json
clonedrive-cli export <WORKSPACE_FILE_ID> --mime application/pdf --out ./spec.pdf
clonedrive-cli quota --refresh --json
clonedrive-cli upload --parent root ./archive.tar.zst
clonedrive-cli download --out ./downloads <FILE_ID>
# Arquivos sinalizados como perigosos exigem consentimento a cada operação (T-I05).
clonedrive-cli download --out ./sample.bin --acknowledge-abuse <FILE_ID>
```

## 4. Transferências Persistentes (`transfers`)

```bash
clonedrive-cli transfers list --json
clonedrive-cli transfers pause <JOB_ID>
clonedrive-cli transfers resume <JOB_ID>
clonedrive-cli transfers cancel <JOB_ID>
clonedrive-cli transfers limit --upload-kib-s 2048 --download-kib-s 0
clonedrive-cli transfers upload ./big.iso --parent root
clonedrive-cli transfers download <FILE_ID> --out ./big.iso
```

## 5. Sincronização Bidirecional, Conflitos e proteção contra exclusões em massa (`sync`)

```bash
clonedrive-cli sync status --json
clonedrive-cli sync now
clonedrive-cli sync pause --root <ROOT_ID>
clonedrive-cli sync resume --root <ROOT_ID>
clonedrive-cli sync roots list --json
clonedrive-cli sync roots add --local ~/DriveSync --remote-folder root --mode mirror
clonedrive-cli sync roots selective --root <ROOT_ID> --include Work --exclude Archive
clonedrive-cli sync conflicts list --json
clonedrive-cli sync conflicts resolve <CONFLICT_ID> --strategy keep-both
# Confirme apenas após revisar todas as exclusões do lote (T-D01).
clonedrive-cli sync confirm-delete <GATE_ID> --i-understand-permanent-propagation
```

## 6. Arquivos offline e cache (`offline`)

```bash
clonedrive-cli offline pin <FILE_OR_FOLDER_ID> --json
clonedrive-cli offline unpin <FILE_OR_FOLDER_ID> --json
clonedrive-cli offline list --json
clonedrive-cli offline cache-stats --json
clonedrive-cli offline refresh --json
clonedrive-cli offline evict --json
```

## 7. Unidade virtual sem privilégios de administrador (`fuse` / alias `mount`)

```bash
clonedrive-cli mount status --json
clonedrive-cli mount mount --mountpoint "$HOME/Google Drive/work"
clonedrive-cli mount mount --read-only
clonedrive-cli mount unmount
```

## 8. Configuração, integração com o Linux e diagnóstico

Os comandos abaixo funcionam mesmo com o serviço parado.

```bash
# Configuração local em config.toml, com gravações atômicas e permissão 0600
clonedrive-cli config path --json
clonedrive-cli config show --json
clonedrive-cli config set theme dark
clonedrive-cli config set desktop.tray_enabled true
clonedrive-cli config set cache.max_cache_bytes 10737418240

# Inicialização automática com systemd ou XDG
clonedrive-cli autostart status --json
clonedrive-cli autostart enable
clonedrive-cli autostart disable

# Abrir atalhos do Google Workspace com validação do endereço
clonedrive-cli open-stub ~/Google\ Drive/main/My\ Drive/Roadmap.gdoc
clonedrive-cli open-stub --dry-run --json ./Roadmap.gdoc

# Sugestões de comandos para o shell
clonedrive-cli completions bash > ~/.local/share/bash-completion/completions/clonedrive-cli
clonedrive-cli completions zsh  > ~/.zfunc/_clonedrive-cli
clonedrive-cli completions fish > ~/.config/fish/completions/clonedrive-cli.fish

# Diagnóstico local com ocultação de segredos
clonedrive-cli doctor
clonedrive-cli --json doctor
```
