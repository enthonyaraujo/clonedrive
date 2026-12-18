# Guia do usuário do CloneDrive para Linux

[English](../USER_GUIDE.md) · [Documentação](README.md)

Depois de [instalar o CloneDrive](INSTALLATION.md), conecte sua conta e escolha o que deve ficar no computador. Uma pasta sincronizada mantém cópias locais. A unidade virtual baixa o conteúdo à medida que você abre os arquivos.

## 1. Execução em segundo plano

O serviço `clonedrived` cuida da autenticação, das transferências, da sincronização e da unidade virtual. Fechar a janela do `clonedrive-gui` mantém essas tarefas em andamento. Tanto a janela quanto a [linha de comando](CLI_REFERENCE.md) usam o D-Bus da sua sessão. Execute os três programas com seu usuário, sem `sudo`.

Em um perfil novo, o serviço passa a iniciar com a sessão quando você vincula a primeira pasta ativa. Perfis anteriores mantêm a preferência salva. Para mudar isso, abra **Contas e ajustes → Linux**. O CloneDrive usa o serviço de usuário do systemd ou a inicialização automática do XDG.

```bash
clonedrive-cli autostart enable
clonedrive-cli autostart status --json
```

Se compilou o programa e instalou os binários nos caminhos definidos nas unidades, você também pode registrar os serviços manualmente na raiz do projeto.

```bash
install -Dm644 packaging/systemd/clonedrived.service ~/.config/systemd/user/clonedrived.service
install -Dm644 packaging/dbus/org.clonedrive.Daemon1.service ~/.local/share/dbus-1/services/org.clonedrive.Daemon1.service
systemctl --user daemon-reload
systemctl --user enable --now clonedrived.service
```

## 2. Conectar ou remover uma conta

1. Abra o CloneDrive. Se o serviço estiver indisponível, execute `systemctl --user start clonedrived.service` e clique em **Reconectar**. Para testar uma compilação local, execute `target/release/clonedrived` na mesma sessão gráfica.
2. No formulário inicial, abra **Onde encontro essas credenciais?**. Siga o [guia de configuração do Google](security/OAUTH_BYOC_GUIDE.md). Cole o ID e a chave secreta do mesmo cliente para computador. Se for o caso, marque **Meu projeto está em teste**.
3. Selecione **Continuar no navegador**. Digite a senha do Google apenas no navegador. Depois de autorizar o acesso, clique em **Escolher pastas** para iniciar a configuração ou em **Meu Drive** para explorar os arquivos.
4. Para adicionar outra conta, abra **Contas e ajustes → Contas** (`Ctrl+9`). Cada conta tem seu próprio banco e cache em diretórios privados (`0700`). As credenciais ficam no chaveiro do Linux. Se ele estiver bloqueado, desbloqueie-o e tente de novo.

Em projetos externos em teste, o Google expira o token de renovação após sete dias. Quando o CloneDrive solicitar, autorize novamente a conta. Os arquivos e as configurações de sincronização permanecem no computador.

Para desconectar, abra **Contas e ajustes → Contas** e escolha **Desconectar/remover**. Confira o e-mail. A opção de revogar o acesso no Google vem marcada. A exclusão do banco e do cache locais é opcional e vem desmarcada. Pressione Esc para cancelar ou confirme a remoção e aguarde a resposta. A sincronização dessa conta para e os arquivos das pastas sincronizadas e do Drive são preservados. Ao remover a última conta, o formulário inicial volta a aparecer.

## 3. Arquivos e transferências

Em **Visão geral**, o indicador verde mostra a conexão com o serviço. Confira em **Gerenciar pastas** se alguma pasta está pausada. Em **Transferências**, filtre os itens por estado, ajuste a largura de banda e acompanhe o tempo restante quando houver informações de tamanho e velocidade. As ações em lote aparecem quando há vários itens compatíveis.

A barra lateral mostra o armazenamento da conta selecionada. Passe o ponteiro sobre os números para ver o uso do Drive e da lixeira. Em janelas pequenas, use o ícone de armazenamento no rodapé da barra. Para mudar o idioma ou o tema, abra **Aparência** (`Ctrl+,`).

- Para enviar um arquivo, abra a pasta de destino em **Meu Drive** e escolha **Novo → Enviar**. Selecione o arquivo no gerenciador do Linux e confirme. Se cancelar, nada será enviado. Se mudar de conta, unidade, pasta ou visualização, repita a seleção no destino correto. Se o seletor do portal XDG estiver indisponível, informe o caminho completo do arquivo.
- Use **Novo → Nova pasta** para criar uma pasta. Navegue também por drives compartilhados, itens compartilhados, recentes, favoritos e lixeira. Para pesquisar, pressione `Ctrl+F`, digite e confirme com Enter. O filtro permite pesquisar só nos dados locais.
- Na lista, clique no cabeçalho de uma coluna para ordenar e clique novamente para inverter a ordem. A seta ao lado de **Nome** mostra mais opções. Na grade, use o menu de ordenação.
- Selecione um item para ver as ações disponíveis. **Detalhes** mostra propriedades, versões e compartilhamento. Em **Mais opções**, você pode renomear, mover, copiar, favoritar ou enviar itens para a lixeira. Use o X para limpar a seleção.
- Documentos nativos do Google Workspace podem ser abertos no navegador. A exportação por `files.export` tem limite de 10 MiB. Quando há um link de exportação, o cliente tenta usá-lo e verifica se recebeu um arquivo válido. Em caso de falha, abra o original no navegador.
- A exclusão comum move os itens para a lixeira do Drive. Esvaziá-la exige confirmação e exclui os itens permanentemente.

Novos perfis permitem até oito transferências simultâneas, respeitando os limites globais e por conta. Arquivos de pelo menos 16 MiB com SHA-256 fornecido pelo Drive podem usar até oito partes em paralelo. O serviço ajusta a carga conforme rede, disco, limites de banda e recursos do sistema. Os arquivos pequenos têm prioridade até que um item mais antigo da mesma fila espere 30 segundos. Se o destino local mudar ou a verificação de integridade falhar, confira o erro e suas edições antes de tentar de novo.

## 4. Sincronização e conflitos

Em **Escolher pastas**, confira a conta e o caminho sugerido, por exemplo `~/CloneDrive`. **Arquivos que já estiverem nessa pasta poderão ser enviados ao Drive.** Revise o conteúdo antes de continuar. Escolha pastas independentes para cada conta. Não é possível vincular uma pasta duas vezes ou colocar uma dentro de outra.

No espelhamento completo, arquivos comuns são sincronizados nos dois sentidos com **Meu Drive**. Na sincronização seletiva, escolha quais subpastas baixar. Os documentos nativos do Google permanecem acessíveis na interface. Em **Opções avançadas**, informe IDs personalizados ou regras de exclusão. O arquivo `.clonedriveignore` aceita padrões semelhantes aos do `.gitignore`. Clique uma vez em **Iniciar sincronização**.

Ao iniciar, o serviço examina a pasta e acompanha as alterações locais. Por padrão, consulta o Drive a cada 30 segundos. Depois de três ciclos sem atividade, o intervalo sobe para um minuto. Falhas temporárias, suspensão ou falta de rede podem atrasar a atualização. O serviço tenta novamente e reconcilia alterações feitas enquanto esteve parado.

Em **Sincronização**, adicione pastas ou use o botão da linha correspondente para pausar ou retomar uma pasta. Em **Mais opções**, edite as regras ou desvincule a pasta para encerrar a sincronização futura. Retirar uma pasta da seleção não exclui o original da nuvem.

Se duas versões mudarem, o serviço verifica a revisão antes do envio (`headRevisionId`) e o histórico depois dele (`revisions.list`). Revise as cópias antes de escolher entre manter ambas, a local ou a remota. Lotes que excluem mais de 50 arquivos ou mais de 20% da pasta ficam bloqueados até a sua confirmação.

## 5. Uso offline

Em **Meu Drive → Detalhes → Propriedades**, marque o item para uso offline. Você também pode executar `clonedrive-cli offline pin <file_id>`. Fixar uma pasta inclui seu conteúdo. Aguarde o download antes de desconectar a rede.

Em **Contas e ajustes → Armazenamento**, confira o espaço usado e atualize os itens fixados. Para ajustar o limite do cache e o espaço livre mínimo, use `clonedrive-cli config set` com `cache.max_cache_bytes` ou `cache.min_free_space_bytes`. A limpeza prioriza os itens usados há mais tempo e protege os fixados, abertos ou com alterações pendentes.

## 6. Unidade virtual

Em **Contas e ajustes → Armazenamento**, monte ou desmonte a unidade FUSE3. Os comandos equivalentes são `clonedrive-cli mount mount` e `clonedrive-cli mount unmount`. A montagem em `~/Google Drive/<conta>/` fica acessível apenas ao seu usuário.

O serviço lê os trechos necessários e antecipa de 1 a 32 MiB conforme o padrão de uso. Atalhos `.gdoc`, `.gsheet` e `.gslides` abrem o navegador depois da validação do endereço HTTPS. Alterações locais são armazenadas temporariamente e enviadas após uma breve pausa. O serviço preserva arquivos abertos durante exclusões e reconhece salvamentos por substituição atômica.

Ao reiniciar, o serviço verifica montagens antigas com erro `ENOTCONN` no diretório gerenciado. Antes da suspensão, grava o estado do banco. Ao retornar, consulta as mudanças do Drive.

## 7. Alertas e diagnóstico

O Linux pode avisar sobre conflitos, exclusões bloqueadas, necessidade de entrar novamente e pouco espaço em disco. Quando o ambiente gráfico oferece suporte a ícones de bandeja, o menu permite pausar as tarefas e abrir a pasta sincronizada. No GNOME sem AppIndicator, use o menu de aplicativos ou as notificações.

Execute `clonedrive-cli doctor` ou `clonedrive-cli --json doctor` mesmo se o serviço estiver parado. O diagnóstico verifica permissões, configuração, banco, diário de gravações, limites do `inotify`, FUSE e chaveiro.
