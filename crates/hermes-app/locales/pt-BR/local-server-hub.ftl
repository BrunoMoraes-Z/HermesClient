# Central de servidores: servidores locais (seção da Central, assistente, página do servidor, console, configurações, estados).

stage-server-download = Baixando o servidor
stage-server-extract = Extraindo os arquivos do servidor

tray-stop-server = Parar servidor { $name }
tray-tooltip-server = Servidor rodando: { $name }

# Abas
local-tab-properties = Propriedades
local-tab-worlds = Mundos
local-tab-plugins = Plugins
local-tab-mods = Mods
local-tab-plugins-mods = Plugins e mods

# Estados e chips
local-state-online-for = Online · há { $time }
local-state-starting-pct = Iniciando · { $percent }%
local-state-crashed = Travou · código { $code }
local-state-port-in-use = Não iniciou · porta em uso
local-state-eula = Aguardando EULA
local-state-stopped = Parado
local-state-installing = Instalando
local-chip-local = Servidor local
local-chip-imported = Servidor local · importado
local-chip-build = { $kind } { $game } · build { $build }
local-chip-snapshot = { $kind } { $game } (snapshot)
local-chip-java = Java { $major } ({ $mode })
local-java-auto = auto
local-java-managed = Hermes
local-java-custom = personalizado
local-badge-experimental = Experimental
local-not-found = Este servidor não existe mais.

# Cabeçalho e menus
local-power-kill = Forçar
local-open-folder = Abrir pasta
local-change-icon = Alterar ícone…
local-change-icon-tip = Alterar ícone · server-icon.png
local-menu-create-instance = Criar instância para jogar
local-menu-export-mrpack = Exportar .mrpack
local-menu-export-zip = Exportar .zip
local-delete = Excluir servidor…
local-kill-text = O processo Java é encerrado na hora: os mundos não são salvos e os jogadores são desconectados.
local-restart-text = O servidor salva os mundos, para e inicia de novo. Os jogadores são desconectados.
local-stop-text = O servidor salva os mundos e para. Os jogadores são desconectados.
local-kill-tip = Prefira Parar: ele salva os mundos antes.
local-instance-created = Criando uma instância com a mesma versão e loader…

# Console
local-command-placeholder = Digite um comando sem a barra…
local-console-start-first = Inicie o servidor para enviar comandos
local-console-not-running = O servidor não está rodando: o comando não foi enviado.
local-live = Ao vivo
local-live-pid = Ao vivo · processo local (PID { $pid })
local-live-stopped = Não está rodando
local-open-logs = Abrir a pasta de logs
local-stat-cpu = CPU (processo)
local-stat-cpu-of = de { $limit } % ({ $threads } threads) · pico { $peak } %
local-stat-mem-of = de { $limit } (-Xmx)
local-stat-tps = TPS
local-stat-tps-desc = média 1 min · alvo 20
local-stat-tps-wait = Medindo…
local-stat-tps-unsupported = { $kind } não informa TPS
local-stat-players = Jogadores
local-stat-auto-restart = Reinício automático se travar: { $state }
local-on = ligado
local-off = desligado

# Mensagens do Hermes no console
local-log-starting = Iniciando: { $command }
local-log-appcontainer = Isolado em um AppContainer: só jogadores em outras máquinas conseguem entrar.
local-log-port-in-use = Não iniciou: a porta { $port } está em uso
local-log-eula = Parado: eula.txt contém eula=false · nada foi alterado
local-log-ready = Pronto em { $seconds } s
local-log-exited = Processo terminou com código { $code } após { $seconds } s
local-log-auto-restart = Reiniciando automaticamente (tentativa { $attempt })
local-log-auto-restart-paused = Reinício automático pausado (3 tentativas em 10 min)
local-log-stopping = Parando (salvando os mundos)…
local-log-killed = Processo encerrado pelo Hermes
local-log-plugin-disabled = Plugin { $name } desativado

# Travou (frame 58)
local-crash-title = O servidor travou e não voltou
local-crash-text = Código de saída { $code }.
local-crash-paused = Código de saída { $code }. O reinício automático tentou { $attempts } vezes e foi pausado para não ficar em loop.
local-cause-detected = detectado no log
local-cause-plugin = Provável causa: plugin { $name }
local-cause-plugin-desc = Ele falhou ao carregar. Plugins feitos para outros tipos de servidor costumam não funcionar no { $kind }.
local-cause-mods = Provável causa: um mod não carregou
local-cause-mods-desc = Falta uma dependência de algum mod ou ele não combina com esta versão do { $kind }. Veja a aba Mods.
local-cause-memory = Provável causa: falta de memória
local-cause-memory-desc = O Java ficou sem memória (-Xmx). Dê mais memória ao servidor em Configurações.
local-cause-memory-action = Dar mais memória
local-cause-java = Provável causa: Java antigo
local-cause-java-desc = O servidor precisa de um Java mais novo. Escolha "Automático" em Configurações → Java.
local-cause-port = Provável causa: porta em uso
local-cause-port-desc = Outro programa já usa a porta do servidor.
local-cause-eula = Provável causa: EULA não aceita
local-cause-eula-desc = O eula.txt contém eula=false.
local-cause-world = Provável causa: mundo travado ou danificado
local-cause-world-desc = Outro servidor pode estar usando o mesmo mundo, ou o level.dat está danificado. Restaure um backup em Mundos.
local-start-without = Iniciar sem { $name }
local-crash-tail = Últimas linhas antes de parar
local-full-log = Ver log completo
local-copy-report = Copiar relatório
local-crash-state = Estado
local-crash-no-process = Sem processo Java em execução
local-crash-attempts = Tentativas
local-crash-attempts-of = { $count } de { $max }
local-crash-mem = Memória no fim
local-crash-mem-of = de { $limit } · { $note }
local-crash-mem-ok = não foi falta de memória
local-crash-mem-oom = falta de memória
local-crash-other = Outras saídas
local-crash-open-settings = Abrir configurações
local-crash-open-plugins = Abrir pasta de plugins
local-crash-open-reports = Abrir relatórios de travamento

# Porta em uso (frame 59)
local-port-title = A porta { $port } já está em uso
local-port-used-by = Usada por { $name } (servidor local do Hermes · PID { $pid })
local-port-used-by-other = Usada por outro programa neste PC
local-port-use = Usar a porta { $port }
local-port-none-free = Nenhuma porta livre encontrada
local-port-use-desc = Próxima livre. Muda server-port; amigos entram em localhost:{ $port }.
local-port-stop-other = Parar { $name }
local-port-stop-other-unknown = Parar o outro servidor
local-port-stop-other-desc = Desconecta { $count } jogadores e libera a { $port }.
local-port-custom = Escolher outra porta
local-port-custom-desc = Digite uma porta entre 1024 e 65535.
local-port-placeholder = Porta (1024–65535)
local-port-remember = Lembrar: sempre escolher uma porta livre para este servidor
local-not-now = Agora não
local-port-stop-and-start = Parar o outro servidor
local-port-use-and-start = Usar { $port } e iniciar
local-recommended = Recomendado

# EULA (frames 42, 60)
local-eula-title = Este servidor ainda não tem a EULA aceita
local-eula-text = O Minecraft se recusa a iniciar enquanto o eula.txt disser eula=false. O Hermes não muda isso sem você.
local-eula-read = Ler a EULA do Minecraft
local-eula-accept = Li e aceito a EULA do Minecraft
local-eula-writes = · o Hermes grava eula=true no eula.txt
local-eula-accept-start = Aceitar e iniciar
local-eula-check-first = Marque a caixa para continuar

# Central (frames 36, 57)
local-section = Servidores locais
local-section-here = · neste PC
local-port-conflicts = { $count ->
    [one] 1 porta em conflito
   *[other] { $count } portas em conflito
}
local-col-ram = RAM
local-col-port = Porta
local-view-log = Ver log
local-new = Novo servidor local
local-empty-title = Rode um servidor neste PC
local-empty-desc = Para jogar com amigos na mesma rede ou testar plugins e mods. Leva cerca de 2 minutos.
local-create = Criar servidor local
local-import-existing = Importar pasta existente
local-empty-1 = Vanilla, Paper, Fabric, NeoForge e mais
local-empty-1-desc = Escolha por plugins ou mods; explicamos cada tipo.
local-empty-2 = Java, EULA e atualizações por conta do Hermes
local-empty-2-desc = Baixamos o Java certo e só gravamos o eula.txt se você aceitar.
local-empty-3 = Configure sem editar arquivos
local-empty-3-desc = server.properties em formulário, MOTD com cores, mundos e backups.

# Seletor de ícone (frames 37–38)
local-icon-title = Ícone do servidor
local-icon-subtitle = { $name } · servidor local
local-icon-subtitle-new = Novo servidor local
local-icon-tab-default = Padrão
local-icon-section-default = Padrão do Hermes
local-icon-default-note = Mesmo estilo dos ícones de instância
local-icon-open-folder = Abrir pasta
local-icon-in-list = Na lista de multiplayer
local-icon-motd-sample = Bem-vindos!
local-icon-formats = PNG ou JPG, até 4 MB. Recortado em quadrado.
local-icon-write = Gravar também como server-icon.png
local-icon-write-desc = Servidor local: salvo em 64×64 na pasta do servidor. É o ícone que os jogadores veem na lista de multiplayer (vale após reiniciar).
local-icon-grass = Grama
local-icon-stone = Pedra
local-icon-ore = Minério
local-icon-tnt = TNT
local-icon-gear = Engrenagem
local-icon-swords = Espadas
local-icon-castle = Castelo
local-icon-forest = Floresta
local-icon-nether = Nether
local-icon-end = The End
local-icon-ice = Gelo
local-icon-desert = Deserto
local-icon-shield = Escudo
local-icon-crown = Coroa
local-icon-heart = Coração
local-icon-server = Servidor

# Configurações (frame 55)
local-settings-general = Geral
local-settings-name = Nome
local-settings-name-desc = Só no Hermes
local-settings-icon = Ícone
local-settings-icon-note = Mostrado na Central e na lista de multiplayer
local-settings-folder = Pasta
local-settings-version = Versão
local-settings-build = build { $build } · instalada em { $date }
local-settings-installed = instalada em { $date }
local-settings-version-note = Builds novas do mesmo Minecraft são seguras. Trocar de versão atualiza o mundo sem volta: faça um backup antes.
local-settings-java = Java e memória
local-settings-java-mode = Java
local-settings-java-mode-desc = Automático escolhe a versão exigida
local-java-auto-long = Automático (detectado ou baixado)
local-java-managed-long = Gerenciado pelo Hermes
local-java-custom-long = Caminho personalizado
local-settings-java-path = Executável do Java
local-settings-memory = Memória máxima
local-settings-memory-desc = -Xmx · seu PC tem { $total } GB
local-settings-memory-desc-unknown = -Xmx
local-settings-jvm = Argumentos JVM
local-settings-jvm-desc = Adicionados antes de -jar
local-jvm-valid = Válido · { $count } argumentos
local-jvm-removed = { $count } argumentos inseguros serão ignorados
local-jvm-aikar = Usar flags recomendadas (Aikar)
local-settings-behavior = Comportamento
local-settings-auto-restart = Reiniciar se travar
local-settings-auto-restart-desc = Até 3 tentativas em 10 min; depois para e avisa.
local-settings-on-close = Ao fechar o Hermes
local-settings-on-close-desc = O servidor é um processo filho do Hermes: continua rodando em segundo plano (bandeja) até você sair do Hermes.
local-on-close-keep = Continuar rodando em segundo plano
local-on-close-stop = Parar o servidor
local-settings-stop-warning = Avisar jogadores antes de parar
local-settings-stop-warning-desc = Envia /say com contagem regressiva.
local-settings-free-port = Escolher porta livre automaticamente
local-settings-free-port-desc = Se a porta estiver ocupada ao iniciar, usa a próxima livre.
local-settings-advanced = Avançado
local-settings-isolation = Isolamento
local-settings-isolation-desc = Job Object: fecha junto com o Hermes e limita a memória. AppContainer também afasta o servidor dos seus arquivos.
local-isolation-job = Job Object (recomendado)
local-isolation-appcontainer = AppContainer (só jogadores remotos)
local-isolation-warning = Com AppContainer, o Windows bloqueia conexões deste PC: só jogadores em outras máquinas conseguem entrar, e o Java precisa de uma regra no Firewall do Windows.
local-settings-next-start = Vale a partir do próximo início.
local-settings-danger = Zona de perigo
local-settings-export = Exportar servidor
local-settings-export-desc = Gera um .zip com mundos, plugins e configurações (sem o Java).
local-export-zip = Exportar .zip
local-delete-title-short = Excluir servidor
local-settings-delete-desc = Para o servidor e move a pasta inteira para a Lixeira.

# Excluir (frame 56)
local-delete-title = Excluir “{ $name }”?
local-delete-will-stop = O servidor será parado antes.
local-delete-to-trash = A pasta inteira vai para a Lixeira: mundos, plugins, configurações.
local-delete-backups-kept = Dá para restaurar pela Lixeira.
local-delete-export-first = Exportar um .zip antes de excluir
local-delete-type-name = Digite o nome do servidor para confirmar
local-delete-name-hint = Falta pouco: digite exatamente “{ $name }”.
local-delete-name-ok = Nome confirmado.
local-delete-confirm = Excluir servidor
local-delete-after-stop = Parando o servidor antes: exclua de novo quando ele tiver parado.

# Tarefas
local-job-install = Instalando o servidor { $name }
local-job-export = Exportando { $name }

# Assistente (frames 39–43)
local-wizard-title = Novo servidor local
local-wizard-subtitle = Roda neste PC, iniciado e gerenciado pelo Hermes
local-wizard-subtitle-kind = { $kind } · roda neste PC, iniciado e gerenciado pelo Hermes
local-step-type = Tipo
local-step-version = Versão
local-step-basics = Básico
local-step-eula = EULA
local-step-install = Instalar
local-wizard-which-type = Que tipo de servidor?
local-wizard-type-note = Plugins = extensões do lado do servidor (jogadores entram com o Minecraft normal). Mods = jogadores precisam do mesmo modpack.
local-type-paper-desc = Rápido e estável, roda plugins Bukkit/Spigot/Paper. Ideal para jogar com amigos. 1.8 → atual.
local-type-purpur-desc = Baseado no Paper, com centenas de opções extras de jogabilidade. Mesmos plugins.
local-type-folia-desc = Multithread por regiões, para muitos jogadores. A maioria dos plugins NÃO funciona.
local-type-vanilla-desc = Servidor oficial da Mojang, sem mods nem plugins. Releases e snapshots, 1.5.2 → atual.
local-type-fabric-desc = Leve e atualizado rápido. Mods Fabric (Modrinth/CurseForge). 1.14 → atual.
local-type-neoforge-desc = Sucessor do Forge para versões modernas. Mods NeoForge. 1.20.1 → atual.
local-type-forge-desc = O carregador clássico, com o maior acervo de modpacks antigos. 1.5.2 → atual.
local-type-hybrid = Híbrido
local-type-hybrid-desc = Plugins e mods juntos; menos estável.
local-type-import = Importar pasta
local-type-import-desc = Já tem um servidor? Aponte a pasta; o Hermes detecta o tipo, a versão e o server.properties.
local-badge-vanilla = Sem mods/plugins
local-badge-few-plugins = Poucos plugins
local-badge-any = Qualquer tipo
local-hybrid-pick = Servidor híbrido:
local-wizard-type-hint = Na dúvida, escolha Paper. Setas ← → ↑ ↓ escolhem o tipo.
local-wizard-version-search = Buscar versão (ex.: 1.20)
local-version-show-snapshots = Mostrar snapshots
local-version-snapshots = Snapshots
local-version-older = Antigas
local-version-newest = Mais recente
local-version-popular = Popular p/ modpacks
local-version-snapshot = snapshot
local-version-note = Versões oferecidas para { $kind }. Snapshots só no Vanilla.
local-version-note-vanilla = Vanilla: todas as releases com jar de servidor, e os snapshots.
local-build-title = Build do { $kind }
local-build-stable-tab = Estáveis
local-build-all-tab = Todas
local-build-recommended = Estável · recomendada
local-build-stable = Estável
local-build-experimental = Experimental
local-build-none = Este tipo tem uma única build por versão.
local-java-n = Java { $major }
local-java-auto-desc = Usa um instalado neste PC, ou o Hermes baixa o Temurin.
local-plugins-compat = Compatível com plugins Bukkit, Spigot e Paper feitos para { $game }.
local-mods-compat = Mods para { $game } (os jogadores precisam dos mesmos mods).
local-change-type = Trocar tipo
local-wizard-version-hint = A versão dos jogadores precisa ser igual à do servidor ({ $game }).
local-wizard-name-placeholder = Meu servidor
local-folder-note = Criada agora, na pasta de servidores do Hermes.
local-port-taken-note = { $port } já é usada por “{ $name }”. O Hermes escolheu { $chosen }, a próxima livre.
local-memory-note = Recomendado para { $kind } com até { $players } jogadores: { $lo }–{ $hi } GB. Seu PC tem { $total } GB; deixe memória para o jogo também.
local-memory-note-unknown = Recomendado para { $kind } com até { $players } jogadores: { $lo }–{ $hi } GB.
local-icon-becomes = Vira o server-icon.png (64×64)
local-wizard-max-players = Jogadores máx.
local-wizard-difficulty = Dificuldade
local-difficulty-peaceful = Pacífico
local-difficulty-easy = Fácil
local-difficulty-normal = Normal
local-difficulty-hard = Difícil
local-wizard-gamemode = Modo de jogo
local-gamemode-survival = Sobrevivência
local-gamemode-creative = Criativo
local-gamemode-adventure = Aventura
local-wizard-start-after = Iniciar depois de criar
local-wizard-whitelist = Só jogadores da whitelist
local-wizard-later = Tudo isso pode ser mudado depois em Propriedades.
local-wizard-eula-title = Aceite a EULA do Minecraft
local-wizard-eula-text = A Mojang exige isso para rodar servidores 1.7.10 ou mais novos. O Hermes nunca aceita por você.
local-eula-name = Contrato de Licença de Usuário Final do Minecraft
local-eula-open = Ler no navegador
local-eula-required-hint = Obrigatório para continuar · Espaço marca/desmarca
local-eula-if-accept = Se você aceitar
local-eula-if-accept-desc = O Hermes grava eula=true no eula.txt da pasta do servidor, com a data do aceite.
local-eula-if-not = Se não aceitar
local-eula-if-not-desc = Nada é gravado e o servidor não é criado. Você pode voltar a este passo depois.
local-eula-old-note = Servidores 1.5.2 a 1.7.9 não pedem EULA; para eles este passo não aparece.
local-eula-to-create = Aceite a EULA para criar
local-wizard-create = Criar servidor
local-wizard-next = Próximo
local-wizard-back = Voltar
local-import-choose = Escolher pasta…
local-import-title = Escolha a pasta do servidor
local-install-title = Instalando { $name }
local-install-count = { $done } de { $total } concluídas
local-install-download = Baixar { $kind } { $game } · build { $build }
local-install-download-vanilla = Baixar { $kind } { $game }
local-install-download-done = Build { $build } · hash verificado
local-install-java = Instalar Java
local-install-java-done = Java { $major } · compartilhado com suas instâncias
local-install-eula = Gravar eula.txt
local-install-eula-done = eula=true · aceito por você
local-install-eula-skipped = Não é necessário nesta versão
local-install-apply = Aplicar server.properties e server-icon.png
local-install-apply-desc = porta { $port } · { $players } jogadores
local-install-first-start = Primeira inicialização: gerando o mundo
local-install-spawn = Iniciando o Java…
local-install-ready = Pronto para jogar
local-install-address = Endereço: { $address }
local-install-first-start-failed = A primeira inicialização falhou: veja a saída.
local-install-cancelled = Instalação cancelada. A pasta continua; exclua pelo menu do servidor.
local-friends-title = Como seus amigos entram
local-friends-this-pc = Neste PC
local-friends-lan = Mesma rede (Wi-Fi)
local-friends-internet = Pela internet é preciso abrir a porta no roteador ou usar uma VPN.
local-friends-sandbox = Pelo Hermes neste PC: as instâncias precisam da permissão “Servidores neste PC” (permitida no Equilibrado, bloqueada no Estrito).
local-install-output = Saída do servidor
local-wizard-install-hint = Pode fechar: a instalação continua no painel de tarefas e o servidor aparece na Central.
local-install-cancel = Cancelar instalação
local-install-background = Continuar em segundo plano
local-install-open = Abrir console

# Paleta
local-palette-new = Novo servidor local
local-palette-start = Iniciar servidor { $name }
local-palette-stop = Parar servidor { $name }
local-palette-open = Abrir servidor { $name }
