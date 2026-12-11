# hermes-app — pt-BR

app-title = Hermes Client

## Navigation
nav-library = Biblioteca
nav-discover = Descobrir
nav-skins = Skins
nav-settings = Configurações
topbar-search = Buscar ou executar comando…
rail-version = v{ $version }
rail-version-tip = Hermes Client { $version } — Sobre e atualizações
rail-update-available = Atualização disponível: { $version }

## Common actions
action-play = Jogar
action-stop = Parar
action-cancel = Cancelar

## Units and time
hours-short = { $hours } h
duration-hours-minutes = { $hours } h { $minutes } min
time-never = Nunca jogado
time-today = Hoje
time-yesterday = Ontem
time-days-ago = { $count ->
    [one] há { $count } dia
   *[other] há { $count } dias
}
time-weeks-ago = { $count ->
    [one] há { $count } semana
   *[other] há { $count } semanas
}
time-months-ago = { $count ->
    [one] há { $count } mês
   *[other] há { $count } meses
}
time-years-ago = { $count ->
    [one] há { $count } ano
   *[other] há { $count } anos
}

## Library
library-subtitle = { $instances ->
    [one] { $instances } instância
   *[other] { $instances } instâncias
} em { $groups ->
    [one] { $groups } grupo
   *[other] { $groups } grupos
} · { $hours } h jogadas · { $size }
library-instance-count = { $count ->
    [one] { $count } instância
   *[other] { $count } instâncias
}
library-import = Importar
library-new-instance = Nova instância
library-filter-placeholder = Filtrar instâncias
library-filter-all = Todas
library-group-by = Agrupar:
library-group-groups = Grupos
library-group-loader = Loader
library-group-version = Versão do Minecraft
library-group-none = Nenhum
library-sort-name = Nome
library-sort-play-time = Tempo de jogo
library-sort-created = Adicionadas recentemente
library-sort-version = Versão do Minecraft
library-sort-ascending = Ordem crescente (clique para inverter)
library-sort-descending = Ordem decrescente (clique para inverter)
library-section-version = Minecraft { $version }
library-sort-by = Ordenar:
library-sort-last-played = Último jogo
library-no-results = Nenhuma instância corresponde ao filtro.

## Instance status
status-running = Em execução
status-update-available = v{ $version } disponível
status-installing = Instalando { $percent }%
status-alerts = { $count ->
    [one] { $count } alerta
   *[other] { $count } alertas
}
sandbox-ok = Sandbox ativo, o scanner não encontrou nada
sandbox-alert = O scanner encontrou arquivos suspeitos

## Sandbox profiles
sandbox-profile-strict = Estrito
sandbox-profile-balanced = Equilibrado
sandbox-profile-off = Desligado

## Instance page
instance-not-found = Instância não encontrada
instance-change-icon = Trocar ícone
instance-sandbox-chip = Sandbox: { $profile }
instance-sandbox-chip-overrides = Sandbox: { $profile } +{ $count }
instance-stat-play-time = Tempo jogado
instance-stat-last-session = Última sessão
instance-stat-sessions = Sessões
instance-tab-content = Conteúdo
instance-tab-worlds = Mundos
instance-tab-servers = Servidores
instance-tab-controls = Controles
instance-tab-logs = Logs
instance-tab-settings = Configurações

## Content tab
content-kind-mods = Mods
content-kind-resource-packs = Resource packs
content-kind-shaders = Shaders
content-add-file = Adicionar arquivo
content-browse = Buscar conteúdo
content-running-hint = O jogo está aberto. Você ainda pode adicionar conteúdo: mods novos são carregados na próxima vez que o jogo iniciar, e resource packs e shaders podem ser ativados nas opções do jogo. Arquivos em uso pelo jogo só podem ser removidos ou atualizados depois que ele fechar.
content-filter-placeholder = { $count ->
    [one] Filtrar { $count } mod
   *[other] Filtrar { $count } mods
}
content-filter-all = Todos
content-filter-updates = Atualizações · { $count }
content-filter-disabled = Desabilitados · { $count }
content-filter-alerts = Alertas · { $count }
content-check-updates = Verificar atualizações
content-update-all = Atualizar tudo
content-col-active = Ativo
content-col-name = Nome
content-col-version = Versão
content-col-source = Origem
content-col-status = Status
content-source-local = Local
content-local-file = Arquivo local
content-status-verified = Hash verificado
content-status-update = Atualizar
content-status-disabled = Desabilitado
content-status-unverified = Não verificado
content-no-results = Nenhum mod corresponde ao filtro.
batch-selected = { $count ->
    [one] { $count } selecionado
   *[other] { $count } selecionados
}
batch-update = Atualizar
batch-disable = Desabilitar
batch-change-version = Trocar versão
batch-remove = Remover
batch-esc-hint = Esc para limpar

## Command palette and tasks
palette-placeholder = Buscar instâncias, telas e ações
palette-new-instance = Nova instância
palette-open-instance = Abrir { $name }
palette-change-theme = Tema: { $name }
palette-kind-screen = Tela
palette-kind-instance = Instância
palette-kind-action = Ação
palette-empty = Nada encontrado.
palette-footer = Enter para executar · Esc para fechar
tasks-title = Tarefas
tasks-done = Concluído

## New instance
new-instance-title = Nova instância
new-instance-body = O assistente de criação (versão, loader, perfil de sandbox) chega na próxima fase.

## Placeholders
under-construction-title = Em construção
under-construction-body = Esta tela faz parte do protótipo e será implementada nas próximas fases.

## Settings
settings-appearance = Aparência
settings-java = Java e memória
settings-sandbox = Sandbox padrão
settings-downloads = Downloads e armazenamento
settings-shortcuts = Atalhos
settings-advanced = Avançado
settings-about = Sobre e atualizações
appearance-subtitle = Temas são arquivos TOML em themes/ — você pode criar e compartilhar os seus.
appearance-accent = Cor de destaque
appearance-accent-desc = Substitui o destaque do tema atual.
appearance-accent-reset = Padrão do tema
appearance-language = Idioma
appearance-language-desc = Idioma da interface. "Sistema" segue o sistema operacional.
language-system = Sistema
appearance-follow-system = Seguir tema do sistema
appearance-follow-system-desc = Alterna entre Hermes e Claro conforme o sistema operacional.
appearance-density = Densidade
appearance-density-desc = Altura de linhas e espaçamentos em listas.
appearance-density-compact = Compacta
appearance-density-comfortable = Confortável
appearance-reduce-motion = Reduzir animações
appearance-reduce-motion-desc = Respeita a preferência de acessibilidade do sistema.

## Built-in theme names
theme-name-hermes = Hermes
theme-name-light = Claro
theme-name-dracula = Dracula
theme-name-onedark = One Dark Pro
theme-name-darcula = Darcula
theme-name-classic = Clássico

## Window caption buttons
window-minimize = Minimizar
window-maximize = Maximizar
window-restore = Restaurar
window-close = Fechar

## Common actions (services layer)
action-undo = Desfazer
action-play-offline = Jogar offline
action-edit = Editar
action-duplicate = Duplicar
action-move-to-group = Mover para grupo
action-open-folder = Abrir pasta
action-delete = Excluir
action-stop-instance = Parar instância
action-preparing = Preparando…
action-join-server = Entrar no servidor
action-open-world = Abrir mundo
action-quick-join = Entrar em um servidor ou mundo
breadcrumb-accounts = Contas e skins
palette-play-instance = Jogar { $name }
instance-copy-name = { $name } (cópia)

## Errors and notifications
error-title-generic = Algo deu errado
error-internal = Ocorreu um erro interno. Copie os detalhes e relate se continuar acontecendo.
toast-instance-duplicated = “{ $name }” criada.
toast-instance-deleted = “{ $name }” foi para a lixeira.
toast-content-removed = { $count ->
    [one] { $count } arquivo foi para a lixeira.
   *[other] { $count } arquivos foram para a lixeira.
}
toast-updates-found = { $count ->
    [0] Tudo atualizado.
    [one] { $count } atualização disponível.
   *[other] { $count } atualizações disponíveis.
}

## Jobs
job-launch = Preparando { $name }
job-cancelled = Cancelado.
job-check-updates = Verificando atualizações · { $name }
job-update-content = Atualizando { $name }
stage-preparing = Preparando
stage-resolving-version = Resolvendo versão
stage-downloading-libraries = Baixando bibliotecas
stage-downloading-assets = Baixando assets
stage-downloading-client = Baixando o jogo
stage-installing-loader = Instalando o mod loader
stage-installing-java = Instalando o Java
stage-extracting-natives = Extraindo nativos
stage-verifying-files = Verificando arquivos
stage-scanning-content = Verificando conteúdo
stage-downloading-content = Baixando conteúdo
stage-launching = Iniciando
tasks-active = { $count ->
    [0] Nada em andamento
    [one] { $count } ativa
   *[other] { $count } ativas
}
tasks-empty = Nenhuma tarefa ainda.
tasks-clear-finished = Limpar concluídas
tasks-queued = Aguardando
tasks-retrying = Tentando de novo (tentativa { $attempt })
tasks-paused = Pausada
tasks-cancelled = Cancelada
tasks-failed = Falha: { $title }

## Library (real data)
library-ungrouped = Sem grupo
library-loading = Carregando…
library-broken = { $count ->
    [one] { $count } instância não pôde ser lida (instance.toml inválido).
   *[other] { $count } instâncias não puderam ser lidas (instance.toml inválido).
}
library-empty-title = Sua biblioteca está vazia
library-empty-body = Crie uma instância, importe um arquivo de modpack ou explore modpacks.
library-explore-modpacks = Explorar modpacks

## Instance page (real data)
instance-locked-running = A instância está em execução: conteúdo, controles e servidores ficam somente leitura até ela fechar.
instance-read-only = Somente leitura
content-loading = Carregando conteúdo…
content-empty = Nada aqui ainda. Adicione arquivos ou busque conteúdo.
content-status-pending = Pendente
batch-enable = Habilitar

## Servers tab
action-change = Alterar
action-save = Salvar
servers-title = Lista de servidores
servers-synced = Sincronizado com servers.dat do jogo
servers-refresh = Atualizar status
servers-add = Adicionar servidor
servers-import = Importar
servers-import-tip = Adiciona os servidores de um arquivo servers.dat (a lista que o jogo salva quando você adiciona um servidor no Multijogador)
servers-import-dialog = Importar servidores de um servers.dat
servers-import-filter = Lista de servidores do Minecraft
servers-import-empty = Esse arquivo não tem servidores.
servers-import-done = { $added ->
    [0] Nenhum servidor novo: { $duplicates } já estão nesta lista.
    [one] 1 servidor importado{ $duplicates ->
        [0] .
       *[other] ; { $duplicates } já estão nesta lista.
    }
   *[other] { $added } servidores importados{ $duplicates ->
        [0] .
       *[other] ; { $duplicates } já estão nesta lista.
    }
}
servers-edit = Editar servidor
servers-empty = Nenhum servidor ainda. Adicione um para entrar direto pelo launcher.
servers-join = Entrar
servers-offline = Offline
servers-pinging = Verificando…
servers-auto-join-tag = Entrada automática
servers-version-protocol = Java { $version } · protocolo { $protocol }
servers-field-name = Nome
servers-field-address = Endereço
servers-address-hint = Porta opcional (padrão 25565). SRV records são resolvidos.
servers-field-textures = Pacotes de recursos do servidor
servers-textures-prompt = Perguntar
servers-textures-enabled = Permitir
servers-textures-disabled = Bloquear
servers-auto-join = Entrar automaticamente ao jogar
servers-auto-join-desc = Usa Quick Play (1.20+) ou --server em versões antigas
servers-policy-list = Política de rede do sandbox: “Somente servidores desta lista”. Endereços fora da lista são bloqueados durante a sessão.
servers-policy-all = Política de rede do sandbox: rede liberada. Servidores fora desta lista podem ser acessados.
servers-policy-blocked = Política de rede do sandbox: sem rede. Só o modo um jogador funciona.

## Controls tab
key-action-forward = Andar para frente
key-action-left = Andar para a esquerda
key-action-back = Andar para trás
key-action-right = Andar para a direita
key-action-jump = Pular
key-action-sneak = Agachar
key-action-sprint = Correr
key-action-attack = Atacar/Destruir
key-action-use = Usar item/Colocar bloco
key-action-pickItem = Escolher bloco
key-action-spectatorHotbar = Ações de espectador
key-action-drop = Soltar item
key-action-inventory = Abrir/fechar inventário
key-action-swapHands = Trocar item de mão
key-action-swapOffhand = Trocar item de mão
key-action-hotbar-1 = Espaço 1 da barra
key-action-hotbar-2 = Espaço 2 da barra
key-action-hotbar-3 = Espaço 3 da barra
key-action-hotbar-4 = Espaço 4 da barra
key-action-hotbar-5 = Espaço 5 da barra
key-action-hotbar-6 = Espaço 6 da barra
key-action-hotbar-7 = Espaço 7 da barra
key-action-hotbar-8 = Espaço 8 da barra
key-action-hotbar-9 = Espaço 9 da barra
key-action-repeatRecipeOrTrade = Repetir última receita ou troca
key-action-chat = Abrir chat
key-action-playerlist = Listar jogadores
key-action-command = Abrir comando
key-action-socialInteractions = Interações sociais
key-action-otherPlayers = Outros jogadores
key-action-friends = Amigos
key-action-quickActions = Ações rápidas
key-action-streamStartStop = Iniciar/parar transmissão
key-action-streamPauseUnpause = Pausar/retomar transmissão
key-action-streamCommercial = Exibir comerciais
key-action-streamToggleMic = Falar/silenciar
key-action-toggleGui = Alternar HUD
key-action-debug-overlay = Tela de depuração
key-action-debug-modifier = Modificador de depuração
key-action-debug-reloadChunk = Recarregar chunks
key-action-debug-showHitboxes = Mostrar hitboxes
key-action-debug-showChunkBorders = Mostrar bordas de chunk
key-action-debug-copyLocation = Copiar localização
key-action-debug-crash = Travar o jogo
key-action-saveToolbarActivator = Salvar barra de atalhos
key-action-loadToolbarActivator = Carregar barra de atalhos
key-action-fog = Alternar neblina
key-action-screenshot = Capturar tela
key-action-togglePerspective = Alternar perspectiva
key-action-smoothCamera = Alternar câmera cinematográfica
key-action-fullscreen = Alternar tela cheia
key-action-spectatorOutlines = Destacar jogadores (espectadores)
key-action-advancements = Progressos
key-action-toggleSpectatorShaderEffects = Alternar efeitos de shader do espectador
key-unbound = Sem tecla
key-mouse-left = Clique esquerdo
key-mouse-right = Clique direito
key-mouse-middle = Clique do meio
key-mouse-button = Mouse { $n }
key-space = Espaço
key-left-shift = Shift Esq.
key-right-shift = Shift Dir.
key-left-control = Ctrl Esq.
key-right-control = Ctrl Dir.
key-left-alt = Alt Esq.
key-right-alt = Alt Dir.
controls-categories = Categorias
controls-category-mods = Mods
controls-search-placeholder = Buscar ação ou tecla
controls-format-named = options.txt · formato 1.13+
controls-format-legacy = options.txt · formato antigo (LWJGL 2)
controls-restore-defaults = Restaurar padrões
controls-default = Padrão
controls-default-is = Padrão: { $key }
controls-press-key = Pressione uma tecla…
controls-capture-hint = Esc cancela · Backspace limpa
controls-empty = Nenhum atalho aqui.
controls-footer = Alterações são gravadas no options.txt quando o jogo está fechado. Linhas desconhecidas e keybinds de mods são preservadas.
controls-conflict = Conflito: “{ $key }” é usada por { $actions }.{ $count ->
    [one] {""}
   *[other] {" "}({ $count } conflitos)
}
controls-pending = { $count ->
    [one] { $count } alteração pendente: aplicada quando o jogo fechar.
   *[other] { $count } alterações pendentes: aplicadas quando o jogo fechar.
}

## Logs tab
logs-filter-placeholder = Filtrar log
logs-current-session = Sessão atual · { $time }
logs-last-session = Última sessão · { $time }
logs-no-session = Nenhuma sessão ainda
logs-live = Sessão ao vivo
logs-history = Sessões anteriores
logs-refresh-history = Atualizar lista
logs-follow = Acompanhar o fim
logs-copy = Copiar linhas visíveis
logs-open-folder = Abrir pasta de logs
logs-empty = Inicie o jogo para ver a saída aqui, ou escolha uma sessão anterior.
logs-compressed = Este log está compactado (.log.gz). Abra a pasta de logs para lê-lo.
logs-simulated = Sessão simulada: o pipeline de lançamento ainda não está conectado, nenhum processo do jogo foi iniciado.
logs-running-pid = Em execução · PID { $pid }
logs-not-running = Parado
logs-line-count = { $count ->
    [one] { $count } linha
   *[other] { $count } linhas
}
logs-sandbox-events = { $count ->
    [one] { $count } evento do sandbox nesta sessão
   *[other] { $count } eventos do sandbox nesta sessão
}

## Instance settings
settings-override-global = Sobrescrever global
inst-settings-general = Geral
inst-settings-java = Java e memória
inst-settings-sandbox = Sandbox e rede
inst-settings-read-only = Esta instância foi criada por uma versão mais nova do Hermes: as configurações são somente leitura.
inst-settings-general-desc = Nome, grupo, ícone e notas da instância.
inst-settings-name = Nome
inst-settings-group = Grupo
inst-settings-notes = Notas
inst-settings-created = Criada em { $date }
java-install-title = Instalação do Java
java-managed-title = Automático (Java { $major } gerenciado pelo Hermes)
java-managed-desc = Baixa e atualiza o runtime certo quando necessário.
java-recommended = Recomendado
java-detect = Detectar novamente
java-detecting = Detectando…
java-browse = Procurar executável…
memory-title = Memória
memory-min = Mínima (-Xms)
memory-max = Máxima (-Xmx)
memory-apply-recommendation = Aplicar recomendação
gc-title = Coletor de lixo e desempenho
gc-desc = Presets testados por versão do Java. Flags inválidas para a JVM selecionada são bloqueadas antes do lançamento.
gc-g1 = G1GC
gc-g1-desc = Padrão, estável
gc-zgc = ZGC Geracional
gc-zgc-desc = Java 21+, pausas mínimas
gc-shenandoah = Shenandoah
gc-shenandoah-desc = Baixa latência
gc-custom = Personalizado
gc-custom-desc = Somente flags manuais
args-title = Argumentos personalizados
args-desc = Adicionados após o preset. Um argumento por linha ou separados por espaço.
args-global = Argumentos globais (aplicados antes): { $args }
args-line-error = Linha { $line }: { $message }
args-check = Verificar com o Java selecionado
env-title = Variáveis de ambiente
env-add = Adicionar variável
sandbox-status-on = Esta instância roda isolada
sandbox-status-off = Esta instância roda sem isolamento
sandbox-tech-windows = Windows AppContainer + Job Object
sandbox-tech-unix = bubblewrap / Landlock (Linux) · App Sandbox (macOS)
advisory-title = Vulnerabilidade conhecida no Minecraft { $version }: Minecraft2Shell
advisory-body = Fontes manipuladas em pacotes de recursos podem executar código nativo. Mantenha os pacotes de servidores desativados; o sandbox contém o restante.
advisory-action = Desativar pacotes de servidores
toast-server-packs-disabled = Pacotes de recursos de servidores desativados nesta instância.
sandbox-profile-title = Perfil de isolamento
sandbox-profile-desc = Define os padrões abaixo. Você pode ajustar permissões individuais.
sandbox-profile-strict-desc = Sem rede fora da lista, sem links/clipboard, sem pacotes de servidor, nenhuma pasta extra, e mods não podem carregar bibliotecas nativas que eles mesmos extraem.
sandbox-profile-balanced-desc = Rede liberada para servidores; links e clipboard pedem confirmação. Recomendado.
sandbox-profile-off-desc = O jogo roda com as mesmas permissões que você. Não recomendado.
sandbox-off-confirm = Sem o sandbox, mods podem ler seus arquivos, navegadores e credenciais. Desligar mesmo assim?
sandbox-off-ok = Desligar
perm-title = Permissões
perm-desc = Cada permissão segue o perfil, a menos que você a substitua para esta instância. Aplicadas pelo sistema operacional; mudanças valem no próximo início.
perm-files = Arquivos
perm-files-desc = Somente a pasta da instância (leitura e escrita). mods/, Java, bibliotecas e assets em somente leitura.
perm-network = Rede
perm-network-desc = Servidores da lista + serviços Mojang/Microsoft. A lista estrita no Windows requer o serviço auxiliar.
perm-loopback = Servidores neste PC
perm-loopback-desc = Entrar em servidores rodando neste computador: localhost, o próprio endereço de rede e Docker ou WSL. Também deixa o jogo acessar outros serviços locais, por isso o Estrito bloqueia.
perm-gpu = GPU e áudio
perm-gpu-desc = Acesso ao driver gráfico e saída de áudio.
perm-microphone = Microfone
perm-microphone-desc = Necessário para mods de chat de voz (Simple Voice Chat, Plasmo Voice).
perm-server-packs = Pacotes de recursos de servidores
perm-server-packs-desc = Baixados pelo jogo ao entrar em servidores. Fontes e shaders são analisados entre sessões.
perm-clipboard = Área de transferência
perm-clipboard-desc = Mediada pelo Hermes: leitura pede confirmação.
perm-links = Abrir links e arquivos
perm-links-desc = O jogo pede ao Hermes; você confirma antes de abrir.
perm-children = Processos filhos
perm-children-desc = Mods, pacotes de recursos ou exploits não podem iniciar outros programas. Sempre segue o perfil: é a principal barreira contra malware.
perm-allow = Permitido
perm-ask = Perguntar
perm-deny = Bloqueado
perm-isolated = Isolado
perm-net-all = Liberada
perm-net-list = Restrita
perm-net-blocked = Bloqueada
perm-profile-default = Perfil { $profile }: { $value }
perm-source-profile = Do perfil: { $profile }
perm-source-override = Substituída nesta instância
perm-source-locked = Fixa no perfil, não pode ser substituída
perm-reset = Usar padrão do perfil
perm-reset-all = Restaurar tudo
perm-microphone-windows-note = O Windows aplica a própria configuração de privacidade do microfone a todos os apps da área de trabalho, então “Bloqueado” ainda não impede o jogo de usar o microfone.
perm-microphone-strict-note = O Estrito bloqueia bibliotecas nativas extraídas por mods. Se o chat de voz não iniciar, use o Equilibrado.
perm-network-list-windows-note = “Restrita” precisa do serviço auxiliar, ainda indisponível: no Windows o jogo roda com a rede bloqueada.
perm-loopback-network-note = Só vale enquanto a rede estiver “Liberada”.
perm-off-note = O sandbox está desligado: as substituições são mantidas, mas só valem quando a instância roda isolada.
mounts-title = Pastas extras
mounts-desc = Mapeadas para dentro da instância. Úteis para compartilhar screenshots ou schematics.
mounts-add = Adicionar pasta
mount-read-only = Somente leitura
mount-write-only = Somente escrita
mount-read-write = Leitura e escrita
scanner-title = Verificação antes de jogar
scanner-desc = Analisa jars e pacotes de recursos novos ou alterados: hash nas plataformas, assinaturas conhecidas e conteúdo suspeito.
scanner-block = Bloquear lançamento se houver detecção crítica
scanner-quarantine = Colocar arquivos suspeitos em quarentena
java-install-desc = O Minecraft { $version } exige Java { $major }. { $count ->
    [0] Nenhuma instalação detectada.
    [one] { $count } instalação detectada.
   *[other] { $count } instalações detectadas.
}
memory-desc = Heap da JVM (-Xms / -Xmx). Memória do sistema: { $ram }.
memory-recommendation = Recomendado para { $mods } mods: { $min }–{ $max } GB. Valores acima de 12 GB tendem a aumentar as pausas do GC.

## Launch
launch-no-account = Adicione uma conta (Contas e skins) antes de jogar, ou use “Jogar offline”.
launch-loopback-failed = O Windows não deixou o Hermes permitir que esta instância acesse servidores neste PC (erro { $code }), então localhost e o endereço deste PC não vão conectar. Um administrador pode permitir com: CheckNetIsolation LoopbackExempt -a -n={ $container }
game-link-title = Abrir um link do jogo?
game-link-prompt = { $instance } quer abrir este site no seu navegador:
game-link-warning = Só abra se você confia neste site. O Hermes não verifica o conteúdo da página.
game-link-opened = { $url } foi aberto no navegador.
game-link-declined = { $url } não foi aberto (recusado).
game-link-ignored = Pedido do jogo para abrir { $target } ignorado: responda primeiro à pergunta aberta ou espere um minuto (no máximo 3 pedidos por minuto).
game-link-folder-opened = { $path } foi aberto no explorador de arquivos.

## Logs console: selection and copy
logs-copied = Copiado
logs-jump-latest = Ir para o fim
logs-menu-copy = Copiar
logs-menu-copy-all = Copiar tudo
logs-menu-select-all = Selecionar tudo
logs-selected-count = { $count } linhas selecionadas

## Account switcher (rail avatar) and command palette
switcher-title = Contas
switcher-empty = Nenhuma conta ainda
switcher-microsoft = Conta Microsoft
switcher-offline = Perfil offline
switcher-add-microsoft = Adicionar conta Microsoft
switcher-create-offline = Criar perfil offline
switcher-manage = Gerenciar contas…
switcher-switched = Jogando agora como { $name }
palette-switch-account = Trocar de conta: { $name }
palette-kind-account = Conta
palette-kind-active = Ativa
palette-manage-accounts = Gerenciar contas

## Play offline / create offline profile dialog
offline-play-title = Jogar offline
offline-play-desc = Escolha o nome de jogador desta sessão offline de { $instance }. Sessões offline não entram em servidores em modo online.
offline-create-title = Criar perfil offline
offline-create-desc = Perfis offline jogam sem login. Eles ficam salvos com as suas contas e podem ser trocados pelo menu de contas.
offline-name-label = Nome de jogador
offline-name-placeholder = ex.: Steve
offline-name-rule = 3 a 16 caracteres: letras, números e _
offline-name-length = Use de 3 a 16 caracteres.
offline-name-characters = Só são permitidos letras (A–Z), números e _.
offline-name-ok = Nome válido
offline-uuid = UUID offline
offline-profiles = Perfis offline
offline-profile-active = Ativo
offline-save-profile = Salvar como perfil offline
offline-create-action = Criar perfil

# Library groups (header menu, inline rename, delete)
library-new-group = Novo grupo
library-group-rename = Renomear grupo
library-group-delete = Excluir grupo…
library-collapse-all = Recolher todos
library-expand-all = Expandir todos
library-group-name-placeholder = Nome do grupo
library-group-edit-hint = Enter para salvar · Esc para cancelar
library-group-name-empty = Digite um nome.
library-group-name-too-long = O nome pode ter no máximo { $max } caracteres.
library-group-name-invalid = O nome não pode conter tabulações nem quebras de linha.
library-group-name-duplicate = Já existe um grupo com esse nome.
library-group-delete-title = Excluir “{ $name }”?
library-group-delete-body = { $count ->
    [0] O grupo está vazio. Nenhuma instância é afetada.
    [one] A instância dele não é excluída: ela vai para “Sem grupo”.
   *[other] As { $count } instâncias dele não são excluídas: elas vão para “Sem grupo”.
}
library-group-delete-action = Excluir grupo
toast-group-deleted = { $count ->
    [0] Grupo “{ $name }” excluído.
    [one] Grupo “{ $name }” excluído. 1 instância foi para “Sem grupo”.
   *[other] Grupo “{ $name }” excluído. { $count } instâncias foram para “Sem grupo”.
}
toast-group-busy = Não é possível excluir “{ $name }” agora: “{ $instance }” está sendo instalada ou atualizada. Tente de novo quando terminar.
palette-rename-group = Renomear grupo: { $name }
palette-delete-group = Excluir grupo: { $name }
