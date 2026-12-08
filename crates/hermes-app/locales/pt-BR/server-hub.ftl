# Central de servidores (opcional): início, diálogo de conexão, console RCON, páginas do painel.

hub-title = Central de servidores
hub-subtitle = Administre seus servidores por RCON ou pelo painel Pterodactyl/Pelican. Experimental.
hub-filter-placeholder = Filtrar conexões
hub-refresh = Atualizar
hub-add-connection = Adicionar conexão
hub-section-panels = Painéis
hub-section-rcon = RCON
hub-vault-note = Senhas RCON e chaves de API ficam no cofre criptografado do sistema operacional. Nada é sincronizado.
hub-shortcut-hint = { $keys } abre a Central
hub-connecting = Conectando...
hub-connected = Conectado
hub-connected-ms = Conectado · { $ms } ms
hub-server-count = { $count ->
    [one] · { $count } servidor
   *[other] · { $count } servidores
}
hub-update-key = Atualizar chave
hub-open-panel = Abrir o painel
hub-edit-connection = Editar conexão
hub-delete-connection = Excluir conexão
hub-col-server = Servidor
hub-col-status = Status
hub-col-players = Jogadores
hub-col-cpu = CPU
hub-col-memory = Memória
hub-col-name = Nome
hub-col-size = Tamanho
hub-col-modified = Modificado
hub-col-created = Criado
hub-col-address = Endereço
hub-col-port = Porta
hub-col-notes = Observação
hub-node-detail = Nó { $node } · { $address }
hub-console = Console
hub-open-console = Abrir console
hub-hide-server = Ocultar da Central
hub-state-online = Online
hub-state-starting = Iniciando
hub-state-stopping = Parando
hub-state-offline = Offline
hub-state-unknown = Desconhecido
hub-checking = Verificando...
hub-auth-failed = Senha incorreta
hub-no-response = Sem resposta
hub-not-checked = Não verificado
hub-scope-loopback = Este computador
hub-scope-local = Rede local
hub-scope-public = Internet · conexão sem criptografia
hub-scope-public-short = Internet · sem criptografia
hub-last-used = · Último uso { $when }
hub-ago-now = agora
hub-ago-minutes = há { $count } min
hub-ago-hours = há { $count } h
hub-ago-days = { $count ->
    [one] há { $count } dia
   *[other] há { $count } dias
}
hub-today-at = Hoje, { $time }
hub-uptime-minutes = { $minutes } min
hub-uptime-hours = { $hours } h { $minutes } min
hub-uptime-days = { $days } d { $hours } h
hub-rail-problems = { $count ->
    [one] { $count } conexão com problema
   *[other] { $count } conexões com problema
}
hub-palette-open = Abrir a Central de servidores
hub-palette-add = Adicionar conexão de servidor
hub-palette-connect = Conectar a { $name }
hub-error-missing-secret = A senha ou chave de API desta conexão não está no cofre. Edite a conexão e informe de novo.

# Estado vazio
hub-empty-title = Nenhuma conexão ainda
hub-empty-desc = Conecte um servidor que você administra. Escolha o tipo de acesso que seu servidor oferece.
hub-empty-rcon-title = Servidor com RCON
hub-empty-rcon-desc = Envia comandos diretamente ao servidor. Ideal para servidores próprios ou na sua rede local.
hub-empty-rcon-1 = Console com histórico e atalhos
hub-empty-rcon-2 = Lista de jogadores e ações rápidas
hub-empty-rcon-3 = Requer enable-rcon no server.properties
hub-empty-panel-title = Painel Pterodactyl ou Pelican
hub-empty-panel-desc = Usa a API de cliente do painel da sua hospedagem: console, arquivos, backups e mais.
hub-empty-panel-1 = Ligar, reiniciar e parar servidores
hub-empty-panel-2 = Gerenciar arquivos, backups e bancos
hub-empty-panel-3 = Requer uma chave de API de cliente
hub-add-rcon = Adicionar RCON
hub-add-panel = Adicionar painel
hub-help-rcon = Como habilitar o RCON no seu servidor
hub-help-key = Onde criar a chave de API
hub-help-rcon-short = Como habilitar o RCON

# Diálogo de conexão
hub-form-add-title = Adicionar conexão
hub-form-edit-title = Editar conexão
hub-form-subtitle = Escolha como o Hermes fala com o servidor.
hub-form-name = Nome
hub-form-name-placeholder = Meu servidor
hub-form-host = Host
hub-form-host-hint = IP ou domínio do servidor
hub-form-port = Porta
hub-form-port-hint = Padrão { $port }
hub-form-password = Senha RCON
hub-form-password-hint = Valor de rcon.password no server.properties (com enable-rcon=true).
hub-form-secret-unchanged = Sem alteração (guardada no cofre)
hub-form-vault-password = A senha fica no cofre do sistema, nunca em arquivos de configuração.
hub-form-url = URL do painel
hub-form-url-hint = O endereço que você abre no navegador. Somente HTTPS.
hub-form-flavor = Painel
hub-form-key = Chave de API de cliente
hub-form-key-hint = No painel, abra Conta → Chaves de API e crie uma chave. Ela começa com ptlc_. Chaves de aplicação (ptla_) não são aceitas.
hub-form-key-link = Abrir Chaves de API no painel
hub-form-panel-name = Nome (opcional)
hub-form-panel-name-placeholder = Nome da hospedagem
hub-form-panel-ok = Conectado como { $account } · { $count ->
    [one] { $count } servidor encontrado
   *[other] { $count } servidores encontrados
}
hub-form-show-in-hub = Mostrar na Central
hub-form-test = Testar conexão
hub-form-testing = Testando...
hub-form-test-ok = Autenticado · { $ms } ms
hub-rcon-warning-title = O RCON não é criptografado
hub-rcon-warning-public = Este endereço está fora da sua rede local. Senha e comandos trafegam em texto puro e podem ser interceptados. Prefira uma VPN ou túnel SSH.
hub-rcon-warning-name = O Hermes verifica para onde este nome aponta ao conectar. Se estiver na internet, senha e comandos trafegam em texto puro; prefira uma VPN ou túnel SSH.
hub-learn-more = Saiba mais

# Confirmações
hub-delete-connection-title = Excluir “{ $name }”?
hub-delete-connection-text = A conexão e sua senha ou chave de API são removidas do Hermes. Nada muda no servidor.
hub-public-rcon-title = Enviar a senha RCON pela internet?
hub-public-rcon-text = { $address } está fora da sua rede local. O RCON não tem criptografia: a senha e todos os comandos trafegam em texto puro.
hub-public-rcon-1 = Qualquer um no caminho (Wi-Fi, provedor) pode lê-los.
hub-public-rcon-2 = Prefira uma VPN ou túnel SSH. O Hermes pergunta só uma vez para este endereço.
hub-public-rcon-accept = Conectar mesmo assim
hub-public-rcon-continue = Revisar e conectar
hub-awaiting-confirmation = Aguardando confirmação
hub-stop-rcon-title = Parar o servidor?
hub-stop-rcon-text = Envia “stop”: o servidor salva o mundo e desliga. Os jogadores são desconectados; só com RCON, o Hermes não consegue ligá-lo de novo.
hub-stop-server = Parar servidor
hub-stop-title = Parar o { $name }?
hub-stop-text = O servidor salva o mundo e desliga. Os jogadores são desconectados.
hub-restart-title = Reiniciar o { $name }?
hub-restart-text = O servidor salva o mundo, desliga e liga de novo. Os jogadores são desconectados por um momento.
hub-kill-title = Forçar a parada do { $name }?
hub-kill-text = O processo é encerrado na hora, sem salvar o mundo. Os jogadores são desconectados e tudo desde o último salvamento pode ser perdido.
hub-kill-players = { $count ->
    [one] { $count } jogador online
   *[other] { $count } jogadores online
}
hub-kill-tip = Prefira Parar: ele salva o mundo antes de desligar.
hub-stop-normally = Parar normalmente
hub-kill-confirm = Forçar parada
hub-delete-files-title = { $count ->
    [one] Excluir { $count } item?
   *[other] Excluir { $count } itens?
}
hub-delete-files-text = Arquivos excluídos no painel não vão para a lixeira e não podem ser recuperados.
hub-delete-files-confirm = { $count ->
    [one] Excluir { $count } item
   *[other] Excluir { $count } itens
}
hub-delete-backup-first = Criar um backup antes de excluir
hub-restore-title = Restaurar “{ $name }”?
hub-restore-text = Restaurar substitui os arquivos atuais e para o servidor durante a operação. Faça um backup novo antes se tiver dúvida.
hub-restore-truncate = Apagar todos os arquivos atuais antes de restaurar
hub-delete-backup-title = Excluir o backup “{ $name }”?
hub-delete-backup-text = O backup é apagado do nó e não pode ser recuperado.
hub-unsaved-title = Descartar alterações não salvas?
hub-unsaved-text = O arquivo tem alterações que não foram salvas no servidor.
hub-unsaved-discard = Descartar alterações
hub-remove-credentials-title = Remover todas as credenciais salvas?
hub-remove-credentials-text = Senhas RCON e chaves de API são apagadas do cofre. As conexões continuam e pedem de novo.
hub-remove-credentials-confirm = Remover credenciais
hub-prompt-rename = Renomear ou mover
hub-prompt-rename-label = Novo nome (ou um caminho como plugins/antigo/arquivo.yml)
hub-prompt-move = Mover
hub-prompt-move-label = Pasta de destino
hub-prompt-name = Nome
hub-prompt-backup-name = Nome do backup
hub-prompt-ok = Confirmar

# Console RCON
hub-disconnect = Desconectar
hub-connect = Conectar
hub-disconnected = Desconectado
hub-connection-failed = Falha na conexão
hub-session = Sessão { $time }
hub-back-to-hub = Voltar para a Central
hub-quick-players = Jogadores
hub-quick-say = Dizer...
hub-quick-whitelist = Whitelist
hub-quick-weather = Clima
hub-quick-time = Horário
hub-quick-save = Salvar mundo
hub-hint-complete = completar
hub-hint-send = enviar
hub-hint-history = histórico ({ $count })
hub-hint-history-short = histórico
hub-hint-search = buscar no histórico
hub-hint-clear = limpar
hub-hint-colors = Cores § renderizadas
hub-completions-title = Tab completa · ↑↓ escolhe
hub-rcon-no-output = (sem resposta)
hub-players = Jogadores
hub-players-recent = Vistos recentemente
hub-offline = offline
hub-player-offline = Offline · { $when }
hub-player-message = Mensagem
hub-player-kick = Expulsar
hub-player-ban = Banir
hub-players-auto = Atualizado automaticamente
hub-players-note = Atualizado pelo comando list a cada 30 s. As ações preenchem comandos, visíveis no console.
hub-fail-timeout-title = O servidor não respondeu
hub-fail-refused-title = O servidor recusou a conexão
hub-fail-auth-title = Senha RCON incorreta
hub-fail-secret-title = A senha está faltando
hub-fail-other-title = Não foi possível conectar
hub-what-to-check = O que verificar
hub-check-running = O servidor está ligado?
hub-check-running-desc = Abra o painel da hospedagem ou o terminal da VPS e confira se o processo está rodando.
hub-check-rcon = RCON habilitado
hub-check-rcon-desc = No server.properties: enable-rcon=true, rcon.port={ $port } e uma rcon.password definida. Reinicie depois de mudar.
hub-check-firewall = Firewall libera a porta { $port }/TCP
hub-check-firewall-desc = Na VPS (ufw, iptables) e no provedor. Libere só para o seu IP, se possível.
hub-check-port = A porta { $port } é a do RCON
hub-check-port-desc = rcon.port no server.properties, não a porta do jogo (25565).
hub-check-password = Confira a senha
hub-check-password-desc = Edite a conexão e cole a rcon.password do server.properties.
hub-technical-details = Detalhes técnicos
hub-copy = Copiar
hub-retry = Tentar novamente
hub-auto-retry = Nova tentativa automática em { $seconds } s
hub-disable = Desativar

# Página do servidor
hub-tab-console = Console
hub-tab-files = Arquivos
hub-tab-backups = Backups
hub-tab-databases = Bancos de dados
hub-tab-schedules = Agendamentos
hub-tab-network = Rede
hub-tab-startup = Inicialização
hub-tab-settings = Configurações
hub-power-start = Iniciar
hub-power-restart = Reiniciar
hub-power-stop = Parar
hub-power-kill = Forçar
hub-power-sent = Ação de energia enviada: { $signal }
hub-since = · há { $time }
hub-open-in-flavor = Abrir no { $panel }
hub-log-filter = Filtrar log
hub-command-placeholder = Digite um comando sem a barra...
hub-waiting-console = Aguardando console
hub-live-websocket = Ao vivo · WebSocket
hub-reconnecting = Reconectando (tentativa { $attempt })...
hub-console-closed = Console fechado
hub-console-not-live = O console ao vivo não está conectado.
hub-console-after-connect = O console fica disponível após conectar
hub-pause = Pausar
hub-resume = Continuar
hub-copy-log = Copiar log
hub-save-log = Salvar log
hub-clear-log = Limpar
hub-chip-node = Nó: { $node }
hub-chip-address = Endereço do servidor: { $address }
hub-connecting-to = Conectando ao { $name }
hub-connecting-desc = Isso costuma levar poucos segundos.
hub-step-panel = Painel encontrado
hub-step-key = Chave de API aceita
hub-step-console = Abrindo o console ao vivo
hub-step-resources = Carregando recursos
hub-step-resources-desc = CPU, memória, disco e rede
hub-stat-cpu = CPU
hub-stat-memory = Memória
hub-stat-network = Rede
hub-stat-disk = Disco
hub-stat-uptime = Tempo ligado
hub-stat-cpu-of = de { $limit } % ({ $cores } vCPU) · pico { $peak } %
hub-stat-cpu-peak = pico { $peak } %
hub-stat-of = de { $limit } · { $percent } %
hub-stat-disk-of = de { $limit } · { $percent } % usado
hub-stat-unlimited = sem limite
hub-stat-net = ↓ { $rx } entrada · ↑ { $tx } saída
hub-stat-players = { $players } jogadores
hub-fail-key-title = O painel recusou a chave de API
hub-fail-panel-title = Não foi possível abrir este servidor
hub-backup-restored = Backup restaurado.

# Arquivos
hub-files-filter = Filtrar nesta pasta
hub-files-summary = { $count ->
    [one] { $count } item
   *[other] { $count } itens
} · { $size }
hub-new-file = Novo arquivo
hub-new-folder = Nova pasta
hub-upload = Enviar
hub-files-up = Voltar para { $path }
hub-files-empty = Esta pasta está vazia.
hub-files-drop-hint = Arraste arquivos para cá para enviar · até { $limit } por arquivo
hub-selected = { $count ->
    [one] { $count } selecionado
   *[other] { $count } selecionados
}
hub-move = Mover...
hub-compress = Compactar
hub-decompress = Descompactar aqui
hub-download = Baixar
hub-rename = Renomear
hub-open = Abrir
hub-edit = Editar
hub-clear-selection = Limpar seleção
hub-file-too-large = Este arquivo é grande demais para editar aqui (limite { $limit }). Baixe-o.
hub-file-binary = Este arquivo não é texto e não pode ser editado aqui.
hub-file-saved = { $name } salvo.
hub-download-files-only = Pastas não podem ser baixadas direto: compacte-as antes.
hub-upload-folders-skipped = { $count ->
    [one] { $count } pasta foi ignorada: envie os arquivos dela ou um zip.
   *[other] { $count } pastas foram ignoradas: envie os arquivos delas ou um zip.
}
hub-job-upload = Enviando { $name }
hub-job-download = Baixando { $name }
hub-job-backup-download = Baixando o backup { $name }
hub-job-backup-delete = Backup e depois excluir { $count } itens
hub-editor-close = Voltar aos arquivos
hub-unsaved-count = { $count ->
    [one] { $count } alteração não salva
   *[other] { $count } alterações não salvas
}
hub-discard = Descartar
hub-save-restart = Salvar e reiniciar
hub-editor-position = Ln { $line }, Col { $col }

# Backups
hub-backups-desc = { $used } de { $limit } vagas usadas · { $running } em andamento · arquivos listados em .pteroignore não entram no backup.
hub-backup-create = Criar backup
hub-backup-running-note = Pode fechar o Hermes: o backup continua no servidor
hub-backup-locked-note = Bloqueado · não pode ser excluído · sha1 { $hash }
hub-backup-creating = Criando
hub-backup-done = Concluído
hub-backup-failed = Falhou
hub-backup-restore = Restaurar
hub-backup-lock = Bloquear
hub-backup-unlock = Desbloquear
hub-backups-empty = Nenhum backup ainda.
hub-backups-restore-note = Restaurar substitui os arquivos atuais e para o servidor durante a operação. Faça um backup novo antes se tiver dúvida.
hub-backup-restore-started = Restauração iniciada no servidor.

# Bancos de dados
hub-databases-desc = { $used } de { $limit } usados · MySQL/MariaDB hospedado pelo painel. Use para LuckPerms, CoreProtect e similares.
hub-databases-empty = Este servidor não tem bancos de dados.
hub-db-from-any = conexões de qualquer endereço (%)
hub-db-from = conexões de { $from }
hub-db-manage = Gerenciar no painel
hub-db-address = Endereço
hub-db-user = Usuário
hub-db-password = Senha
hub-db-password-panel = Veja ou gire a senha no painel
hub-db-password-note = O Hermes nunca busca nem guarda senhas de banco.

# Agendamentos
hub-schedules-desc = Executados pelo painel mesmo com o Hermes fechado. Horários seguem o fuso do nó.
hub-manage-in-panel = Gerenciar no painel
hub-schedules-empty = Nenhum agendamento.
hub-schedule-paused = Pausado
hub-schedule-next = Próxima: { $when }
hub-schedule-last = Última execução: { $when }
hub-schedule-never = Nunca executado
hub-schedule-only-online = Só executar se o servidor estiver online
hub-schedule-tasks = Tarefas · { $count }
hub-cron-daily = Todo dia às { $time }
hub-cron-minutes = A cada { $count } minutos
hub-cron-hourly = A cada hora
hub-cron-minute = Minuto
hub-cron-hour = Hora
hub-cron-day = Dia
hub-cron-month = Mês
hub-cron-weekday = Dia da semana
hub-task-command = Enviar comando
hub-task-power = Ação de energia
hub-task-backup = Criar backup
hub-task-immediately = Imediatamente
hub-task-after = Após { $seconds } s

# Rede
hub-network-title = Portas
hub-network-desc = { $used } de { $limit } alocações usadas. A porta principal é a que os jogadores usam para entrar.
hub-alloc-no-alias = sem apelido
hub-alloc-primary = Principal
hub-alloc-rcon-warning = RCON — não exponha sem firewall
hub-srv-note = Para usar um domínio sem porta ({ $domain }), crie um registro SRV _minecraft._tcp apontando para a porta { $port }.
hub-copy-srv = Copiar registro SRV

# Inicialização
hub-startup-command = Comando de inicialização
hub-startup-command-desc = Montado pelo painel a partir do egg e das variáveis abaixo.
hub-startup-image = Imagem Docker
hub-startup-image-desc = Ambiente Java do contêiner.
hub-startup-variables = Variáveis
hub-startup-variables-desc = Salvas automaticamente ao sair do campo. Mudanças valem no próximo início.
hub-var-readonly = Somente leitura
hub-var-readonly-desc = Somente leitura — { $desc }
hub-var-saved = Salvo
hub-restart-to-apply = Reinicie para aplicar
hub-restart-to-apply-desc = Você alterou { $vars }. O servidor aplica no próximo início; faça um backup antes.
hub-restart-now = Reiniciar agora

# Aba Configurações
hub-settings-local = Nesta Central
hub-settings-local-desc = Preferências locais, não enviadas ao painel.
hub-settings-alias = Nome local
hub-settings-alias-desc = Só o Hermes mostra este nome; o painel mantém o dele.
hub-settings-hide = Ocultar da Central
hub-settings-hide-desc = O servidor continua no painel.
hub-sftp = Acesso SFTP
hub-sftp-desc = Use a senha da sua conta do painel.
hub-sftp-open = Abrir no cliente SFTP
hub-info = Informações
hub-info-desc = Para o suporte da hospedagem.
hub-info-node = Nó
hub-info-id = ID do servidor
hub-info-identifier = ID curto

# Configurações → Recursos experimentais
settings-experimental = Recursos experimentais
settings-experimental-subtitle = Recursos opcionais, desligados por padrão. Podem mudar entre versões.
settings-experimental-note = Recursos experimentais podem ser removidos. Envie feedback pela página Sobre.
settings-shortcut-server-hub = Central de servidores
hub-experimental = Experimental
hub-feature-desc = Administre servidores Minecraft por RCON e pelo painel Pterodactyl ou Pelican: console, jogadores, arquivos, backups e energia. Um ícone aparece na barra lateral, entre Biblioteca e Descobrir.
hub-enabled = Ativado
hub-disabled = Desativado
hub-pref-confirm = Avisar antes de comandos destrutivos
hub-pref-confirm-desc = Confirma parar, excluir arquivos e restaurar backups. Forçar a parada sempre pergunta.
hub-pref-background = Atualizar status em segundo plano
hub-pref-background-desc = Consulta painéis a cada 60 s enquanto a Central está aberta. Nunca com o jogo em execução.
hub-pref-vault = Credenciais no cofre do sistema
hub-pref-vault-desc = Senhas RCON e chaves de API são guardadas criptografadas pelo sistema operacional, nunca em arquivos de configuração ou logs. Desativar o recurso não apaga as credenciais.
hub-pref-vault-windows = Gerenciador de Credenciais (DPAPI)
hub-pref-remove-credentials = Remover credenciais ({ $count })
hub-key-rejected = Chave de API recusada (401)
hub-form-vault-key = Chave salva no cofre do sistema
hub-alloc-connect-rcon = Conectar por RCON
hub-fail-timeout-desc = Tentamos { $address } e não houve resposta. Normalmente isso é firewall ou RCON desligado — a senha nem chegou a ser testada.
hub-latest-backup = Backup mais recente: { $when }
