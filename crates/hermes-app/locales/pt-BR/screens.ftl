# hermes-app screens — pt-BR
# Nova instância, Descobrir, Ícone da instância, Contas e skins e as páginas de configurações globais.

## Nova instância
newinst-title = Nova instância
newinst-sources = Origem
newinst-source-custom = Personalizada
newinst-source-import = Importar arquivo
newinst-source-launcher = MultiMC / Prism
newinst-launcher-title = Instâncias do MultiMC / Prism Launcher
newinst-launcher-hint = Escolha a pasta do launcher (com prismlauncher.cfg ou multimc.cfg), a pasta de instâncias dele ou uma instância.
newinst-launcher-choose = Escolher pasta
newinst-launcher-dialog-title = Escolha a pasta do MultiMC / Prism Launcher
newinst-launcher-reading = Lendo instâncias…
newinst-launcher-none-found = O Prism Launcher não foi encontrado no lugar de costume. Escolha a pasta da sua instalação do MultiMC ou do Prism.
newinst-launcher-unknown-version = Versão desconhecida
newinst-launcher-count = { $picked } de { $count } selecionadas
newinst-launcher-all = Selecionar todas
newinst-launcher-none = Limpar seleção
newinst-launcher-import = { $count ->
    [one] Importar 1 instância
   *[other] Importar { $count } instâncias
}
newinst-footer-launcher = Cada instância é copiada (pasta do jogo, mods, mundos, jar mods); os arquivos do launcher original não são alterados.
newinst-source-modrinth = Modrinth
newinst-source-curseforge = CurseForge
newinst-source-technic = Technic
newinst-source-ftb = FTB
newinst-name = Nome
newinst-name-placeholder = Deixe vazio para usar o nome da versão
newinst-icon-change = Alterar
newinst-group = Grupo
newinst-group-none = Sem grupo
newinst-group-create = + Novo grupo…
newinst-group-new-placeholder = Nome do grupo (Enter cria, Esc cancela)
newinst-sandbox = Perfil de sandbox
newinst-sandbox-strict = Estrito
newinst-sandbox-balanced = Equilibrado (recomendado)
newinst-sandbox-off = Desligado (não recomendado)
newinst-game-version = Versão do jogo
newinst-filter-release = Releases
newinst-filter-snapshot = Snapshots
newinst-filter-beta = Beta
newinst-filter-alpha = Alpha
newinst-version-search = Buscar versão…
newinst-version-loading = Carregando versões…
newinst-version-empty = Nenhuma versão corresponde a estes filtros.
newinst-mod-loader = Mod loader
newinst-loader-none = Nenhum
newinst-loader-version = Versão do loader
newinst-loader-version-of = Versão do { $loader }
newinst-loader-vanilla-note = Jogo vanilla, sem loader
newinst-loader-loading = Carregando versões…
newinst-loader-version-none = Nenhuma versão disponível
newinst-loader-recommended = recomendada
newinst-loader-latest = mais recente
newinst-loader-unstable = instável
newinst-java = Java
newinst-java-auto = Java { $major } · automático
newinst-java-detecting = Detectando…
newinst-footer-shared = Os arquivos do jogo são baixados no primeiro lançamento. Bibliotecas e assets são compartilhados entre instâncias.
newinst-footer-import = Os arquivos são baixados com verificação de hash; mods bloqueados são listados para download manual.
newinst-create = Criar instância
newinst-job-create = Criar { $name }
newinst-import-drop = Solte um modpack aqui
newinst-import-formats = .mrpack (Modrinth), .zip do CurseForge ou exportação de instância do Prism/MultiMC
newinst-import-choose = Escolher arquivo…
newinst-import-dialog-title = Importar modpack
newinst-import-filter = Modpacks
newinst-import-reading = Lendo o modpack…
newinst-import-unsupported = Não foi possível ler esta exportação do Prism/MultiMC (nenhuma versão do Minecraft encontrada). Exporte a instância de novo, ou como .mrpack.
newinst-import-failed = Falha na importação
newinst-import-io = Não foi possível ler o arquivo.
newinst-import-internal = Erro interno ao importar. Tente novamente.
newinst-format-mrpack = Modpack do Modrinth
newinst-format-curseforge = Modpack do CurseForge
newinst-format-ftb = Modpack do FTB
newinst-format-prism = Exportação do Prism/MultiMC
newinst-plan-downloads = Arquivos a baixar
newinst-plan-overrides = Arquivos incluídos
newinst-plan-manual = Downloads manuais
newinst-plan-size = Tamanho do download
newinst-plan-manual-note = { $count ->
    [one] 1 arquivo precisa ser baixado manualmente (bloqueado pelo autor para launchers de terceiros). Clique nele para abrir a página e salve-o na pasta Downloads antes de criar a instância: o Hermes o encontra automaticamente.
   *[other] { $count } arquivos precisam ser baixados manualmente (bloqueados pelos autores para launchers de terceiros). Clique em cada um para abrir a página e salve-os na pasta Downloads antes de criar a instância: o Hermes os encontra automaticamente.
}

## Descobrir
discover-type-modpacks = Modpacks
discover-refresh = Pesquisar novamente
discover-type-mods = Mods
discover-type-resourcepacks = Resource packs
discover-type-shaders = Shaders
discover-type-datapacks = Data packs
discover-search-placeholder = Buscar no { $platform }
discover-sort = Ordenar:
discover-sort-relevance = Relevância
discover-sort-downloads = Downloads
discover-sort-follows = Seguidores
discover-sort-newest = Mais novos
discover-sort-updated = Atualizados recentemente
discover-results = { $count ->
    [one] 1 resultado compatível
   *[other] { $count } resultados compatíveis
}
discover-context-title = Instalando em
discover-context-meta = { $loader } · { $version } · filtros travados
discover-context-clear = Trocar instância
discover-context-world = Mundo: { $world }
discover-toast-datapack-library = { $count ->
    [0] { $name } salvo nos data packs baixados de { $instance }. Adicione-o aos mundos pela aba Mundos.
    [one] { $name } + 1 dependência salvos nos data packs baixados de { $instance }: { $list }. Adicione-os aos mundos pela aba Mundos.
   *[other] { $name } + { $count } dependências salvos nos data packs baixados de { $instance }: { $list }. Adicione-os aos mundos pela aba Mundos.
}
discover-filter-version = Versão do jogo
discover-filter-loader = Loader
discover-filter-any = Qualquer
discover-filter-categories = Categorias
discover-filter-environment = Ambiente
discover-env-client = Cliente
discover-hide-installed = Ocultar já instalados
discover-show-more = Mostrar mais
discover-show-less = Mostrar menos
discover-by = por { $author }
discover-tag-microphone = Pede microfone
discover-install = Instalar
discover-retry = Tentar de novo
discover-installed = Instalado
discover-queued = Na fila…
discover-downloading = Baixando… { $percent }%
discover-install-unsupported = A instalação a partir desta plataforma ainda não é suportada.
discover-install-failed = Falha na instalação
discover-no-instances = Crie uma instância primeiro
discover-job-install = Instalar { $name }
discover-job-files = { $count ->
    [one] 1 arquivo (com dependências)
   *[other] { $count } arquivos (com dependências)
}
discover-job-installing = { $count ->
    [0] Instalando { $name }
    [one] Instalando { $name } + 1 dependência: { $list }
   *[other] Instalando { $name } + { $count } dependências: { $list }
}
discover-toast-installed = { $count ->
    [0] { $name } instalado em { $instance }
    [one] { $name } + 1 dependência instalados em { $instance }: { $list }
   *[other] { $name } + { $count } dependências instalados em { $instance }: { $list }
}
discover-toast-deps-unavailable = { $count ->
    [one] { $name } requer { $list }, que não tem versão para esta versão do jogo e loader, então não foi instalado. { $name } pode não funcionar.
   *[other] { $name } requer { $list }, que não têm versão para esta versão do jogo e loader, então não foram instalados. { $name } pode não funcionar.
}
discover-toast-incompatible = { $name } está marcado como incompatível com { $list }, que está instalado nesta instância.
discover-toast-optional = Complementos opcionais para { $name } (não instalados): { $list }
discover-error-no-compatible = Nenhuma versão de { $project } é compatível com esta instância.
discover-error-no-hash = { $project } não tem arquivo com hash publicado; não foi instalado.
discover-error-unsupported = Este tipo de conteúdo não pode ser instalado em uma instância.
discover-error-bad-file = O nome de arquivo "{ $file }" não é seguro; não foi instalado.
discover-curseforge-disabled = O CurseForge precisa de uma chave de API. Defina HERMES_CURSEFORGE_API_KEY e reinicie o Hermes para buscar no CurseForge.
discover-curseforge-no-key = CurseForge desativado (sem chave de API)
discover-empty = Nada encontrado. Tente outras palavras ou menos filtros.
discover-load-more = Carregar mais
discover-loading = Carregando…
discover-ago-today = hoje
discover-ago-days = { $count ->
    [one] 1 dia
   *[other] { $count } dias
}
discover-ago-weeks = { $count ->
    [one] 1 semana
   *[other] { $count } semanas
}
discover-ago-months = { $count ->
    [one] 1 mês
   *[other] { $count } meses
}
discover-downloads = downloads
discover-detail-unavailable = Os detalhes do projeto ainda não estão disponíveis para esta plataforma.
discover-link-page = Página do projeto
discover-link-source = Código-fonte
discover-link-issues = Problemas
discover-link-wiki = Wiki
discover-versions = Versões
discover-versions-empty = Nenhuma versão compatível.
discover-channel-release = Release
discover-channel-beta = Beta
discover-channel-alpha = Alpha

## Ícone da instância
icon-picker-title = Ícone da instância
icon-picker-preview = Pré-visualização
icon-picker-tab-all = Todos
icon-picker-tab-default = Padrão
icon-picker-tab-packs = Modpacks
icon-picker-tab-mine = Meus ícones
icon-picker-search = Buscar ícone
icon-picker-section-packs = Ícones de modpacks
icon-picker-section-default = Padrão do Hermes
icon-picker-section-mine = Meus ícones
icon-picker-packs-note = Salvos automaticamente ao instalar
icon-picker-manage = Abrir pasta
icon-picker-mine-empty = Nenhum ícone personalizado ainda. Solte uma imagem ou escolha um arquivo.
icon-picker-drop = Arraste uma imagem aqui
icon-picker-formats = PNG, JPG, WebP ou GIF (até { $mb } MB). Recorte quadrado, salvo em { $size }×{ $size }.
icon-picker-choose = Escolher arquivo…
icon-picker-importing = Importando…
icon-picker-dialog-title = Escolher um ícone
icon-picker-filter = Imagens
icon-picker-restore = Restaurar ícone do modpack
icon-picker-apply = Aplicar
icon-builtin-grass = Grama
icon-builtin-forest = Floresta
icon-builtin-stone = Pedra
icon-builtin-ore = Minério
icon-builtin-tnt = TNT
icon-builtin-gear = Engrenagem
icon-builtin-swords = Espadas
icon-builtin-castle = Castelo

## Contas e skins
accounts-title = Contas
accounts-active = ATIVA
accounts-empty = Nenhuma conta ainda.
accounts-unavailable = Não foi possível abrir o registro de contas. Verifique os logs.
accounts-select = Selecione uma conta.
accounts-add-microsoft = Adicionar conta Microsoft
accounts-add-offline = Criar conta offline
accounts-microsoft-unavailable-hint = O login Microsoft não está configurado nesta versão.
accounts-remove = Remover conta
accounts-remove-title = Remover { $name }?
accounts-remove-body = A conta e seus tokens salvos são removidos deste computador. Você pode entrar de novo a qualquer momento.
accounts-status-offline = Offline · UUID local
accounts-status-verified = Microsoft · jogo verificado
accounts-status-renews = { $hours ->
    [one] Microsoft · renova em 1 h
   *[other] Microsoft · renova em { $hours } h
}
accounts-status-relogin = Entre novamente
accounts-status-no-game = Jogo não adquirido
accounts-variant-classic = Clássico · 4px
accounts-variant-slim = Slim · 3px
accounts-second-layer = 2ª camada
accounts-front = Frente
accounts-back = Costas
accounts-cape = Capa
accounts-library = Biblioteca de skins
accounts-library-empty = Sua biblioteca está vazia. Envie uma skin PNG (64×64).
accounts-upload = Adicionar skin à biblioteca
accounts-open-folder = Abrir pasta de skins
accounts-import-url = Importar skin por URL
accounts-import-url-title = Importar skin por URL
accounts-import-url-desc = Cole o link direto de um arquivo PNG de skin (64×64 ou 64×32). A skin é baixada, validada e adicionada à biblioteca.
accounts-import-url-field = Endereço do PNG
accounts-import-url-hint = No NameMC e sites parecidos: clique com o botão direito na imagem da skin → Copiar endereço da imagem.
accounts-import-url-name = Nome na biblioteca
accounts-import-url-name-hint = Sugerido a partir do link. Se o nome já existir, um número é adicionado.
accounts-import-url-action = Importar
accounts-import-url-busy = Baixando…
accounts-import-url-retry = Tentar de novo
accounts-import-url-open-browser = Abrir no navegador
accounts-import-url-downloading = Baixando de { $host }…
accounts-import-url-limit = Tempo limite: { $seconds } s. Você pode cancelar a qualquer momento.
accounts-import-url-blocked-title = O site recusou o download
accounts-import-url-page-title = Isso é uma página, não uma imagem
accounts-import-url-failed-title = Não foi possível importar a skin
accounts-skin-dialog-title = Escolher uma skin
accounts-skin-filter = Skins PNG
accounts-move-up = Mover para cima
accounts-move-down = Mover para baixo
accounts-reorder-hint = Arraste para reordenar · Alt+↑/↓
accounts-skin-remove = { $count ->
    [one] Remover skin
   *[other] Remover { $count } skins
}
accounts-skin-remove-title = { $count ->
    [one] Remover “{ $name }”?
   *[other] Remover { $count } skins?
}
accounts-skin-remove-body = { $count ->
    [one] O arquivo vai para a lixeira do launcher. Contas que já usam essa skin continuam com ela.
   *[other] Os arquivos vão para a lixeira do launcher. Contas que já usam essas skins continuam com elas.
}
accounts-skin-remove-confirm = Remover
accounts-skin-remove-failed = { $count ->
    [one] Não foi possível remover 1 skin. Verifique os logs.
   *[other] Não foi possível remover { $count } skins. Verifique os logs.
}
accounts-skin-selection-hint = Use Ctrl+clique ou Shift+clique para selecionar várias skins; Delete remove as selecionadas.
accounts-capes = Capas
accounts-cape-none = Nenhuma
accounts-offline-skin-note = Contas offline não podem trocar a skin nos servidores do Minecraft.
accounts-discard = Descartar
accounts-apply = Aplicar na conta
accounts-applying = Aplicando…
accounts-login-title = Adicionar conta Microsoft
accounts-login-subtitle = Login oficial da Microsoft · o Hermes nunca vê sua senha
accounts-login-browser-title = Aguardando o navegador…
accounts-login-browser-body = Conclua o login na página da Microsoft que abriu no seu navegador.
accounts-login-xbox-title = Autenticando com Xbox Live…
accounts-login-xbox-body = Você concluiu o login no navegador. Obtendo token XSTS para Minecraft.
accounts-login-minecraft-title = Entrando no Minecraft…
accounts-login-minecraft-body = Trocando o token do Xbox e verificando a posse do jogo.
accounts-login-profile-title = Lendo seu perfil…
accounts-login-profile-body = Obtendo nome do jogador, UUID e skins.
accounts-login-reopen = Abrir navegador novamente
accounts-login-copy = Copiar link
accounts-login-other-device = ou entre por outro dispositivo
accounts-login-device = Acesse { $site } e digite o código:
accounts-login-expires = O código expira em { $time }
accounts-login-note = Tokens ficam cifrados no cofre de credenciais. O jogo recebe apenas o token de sessão.
accounts-login-retry = Tentar novamente
accounts-login-help = Saiba mais
accounts-offline-title = Criar conta offline
accounts-offline-policy = Contas offline jogam no modo um jogador e em servidores offline. Exigem uma conta Microsoft que possua o Minecraft neste computador.
accounts-offline-placeholder = Nome do jogador
accounts-offline-rule = 3 a 16 caracteres: letras, números e _
accounts-offline-uuid = UUID offline: { $uuid }
accounts-offline-create = Criar conta

## Configurações — Java e memória
settings-java-subtitle = Padrões herdados por todas as instâncias. Cada instância pode sobrescrevê-los.
settings-java-installs = Instalações do Java
settings-java-installs-desc = { $count ->
    [one] 1 instalação detectada. As instâncias escolhem a mais compatível automaticamente.
   *[other] { $count } instalações detectadas. As instâncias escolhem a mais compatível automaticamente.
}
settings-java-detecting = Detectando instalações do Java…
settings-java-none = Nenhuma instalação do Java encontrada. O Hermes baixa o runtime certo quando você jogar.
settings-java-detect = Detectar novamente
settings-java-managed-tag = Gerenciado pelo Hermes
settings-java-managed = Runtimes gerenciados
settings-java-managed-desc = Baixados pelo Hermes na pasta de dados.
settings-java-download = Baixar Java
settings-java-download-desc = Instala um runtime na pasta de dados do Hermes. Para obrigar uma instância a usá-lo, escolha-o nas configurações de Java dela.
settings-java-download-button = Baixar e instalar
settings-java-download-again = Baixar de novo (atualizar)
settings-java-downloading = Baixando o Java…
settings-java-download-installed = Já instalado. Baixar de novo substitui pela build mais recente.
settings-java-dist-mojang = O runtime que o próprio Minecraft usa. Recomendado para a maioria dos jogadores.
settings-java-dist-temurin = Build do OpenJDK da Eclipse Adoptium, um padrão da comunidade para jogar com mods.
settings-java-dist-zulu = Build do OpenJDK da Azul, com suporte longo para versões antigas.
settings-java-memory = Memória
settings-java-ram = Memória do sistema: { $ram }
settings-java-ram-unknown = Memória do sistema desconhecida
settings-java-min = Mínima (-Xms)
settings-java-min-desc = Heap reservado ao iniciar.
settings-java-max = Máxima (-Xmx)
settings-java-max-desc = Limite superior do heap da JVM.
settings-java-recommended = Recomendado para este computador: { $min } – { $max }
settings-java-apply-recommended = Aplicar recomendação
settings-java-gc = Coletor de lixo
settings-java-gc-desc = Presets testados por versão do Java. Flags inválidas são bloqueadas antes do lançamento.
settings-java-gc-g1 = G1GC
settings-java-gc-g1-desc = Padrão, estável
settings-java-gc-zgc = ZGC Geracional
settings-java-gc-zgc-desc = Java 21+, pausas mínimas
settings-java-gc-shenandoah = Shenandoah
settings-java-gc-shenandoah-desc = Baixa latência
settings-java-gc-custom = Personalizado
settings-java-gc-custom-desc = Somente flags manuais
settings-java-args = Argumentos extras da JVM
settings-java-args-desc = Adicionados após o preset, separados por espaço. Salvos ao pressionar Enter ou sair do campo.
settings-java-args-placeholder = -XX:+UseStringDeduplication

## Configurações — Sandbox padrão
settings-sandbox-subtitle = Proteção aplicada a novas instâncias. Cada instância pode mudar seu perfil e substituir permissões individuais.
settings-sandbox-profile = Perfil padrão para novas instâncias e modpacks
settings-sandbox-profile-desc = Usado ao criar uma instância, importar um arquivo ou instalar um modpack (Modrinth, CurseForge, Technic, FTB, MultiMC/Prism), a menos que você escolha outro perfil ali. Instâncias existentes e duplicadas mantêm o próprio perfil.
settings-sandbox-strict = Estrito
settings-sandbox-strict-desc = Sem rede fora da lista de servidores, sem links ou área de transferência, sem pacotes de servidor. Mods não podem carregar bibliotecas nativas extraídas durante o jogo (alguns mods de chat de voz ou de banco de dados precisam do Equilibrado).
settings-sandbox-balanced = Equilibrado
settings-sandbox-balanced-desc = Rede liberada; links, área de transferência e pacotes de servidor pedem confirmação. Recomendado.
settings-sandbox-off = Desligado
settings-sandbox-off-desc = O jogo roda com as mesmas permissões que você. Não recomendado.
settings-sandbox-off-warning = Com o sandbox desligado, um mod malicioso pode ler seus arquivos e dados do navegador.
settings-sandbox-permissions = Permissões
settings-sandbox-permissions-desc = O que o perfil padrão permite. Cada instância pode substituir permissões individuais em Configurações → Sandbox, por exemplo liberar o microfone para chat de voz.
settings-sandbox-perm-network = Rede
settings-sandbox-perm-network-desc = Conexões que o jogo pode abrir.
settings-sandbox-perm-loopback = Servidores neste PC
settings-sandbox-perm-loopback-desc = localhost, o endereço de rede deste PC, Docker e WSL.
settings-sandbox-perm-microphone = Microfone
settings-sandbox-perm-microphone-desc = Necessário para mods de chat de voz. Libere por instância.
settings-sandbox-perm-packs = Pacotes de recursos de servidores
settings-sandbox-perm-packs-desc = Baixados pelo jogo ao entrar em servidores.
settings-sandbox-perm-clipboard = Área de transferência
settings-sandbox-perm-clipboard-desc = Mediada pelo Hermes.
settings-sandbox-perm-links = Abrir links e arquivos
settings-sandbox-perm-links-desc = O jogo pede ao Hermes; você confirma antes de abrir.
settings-sandbox-perm-processes = Processos filhos
settings-sandbox-perm-processes-desc = Mods não podem iniciar outros programas.
settings-sandbox-allow = Permitido
settings-sandbox-ask = Perguntar
settings-sandbox-deny = Bloqueado
settings-sandbox-network-all = Liberada
settings-sandbox-network-list = Somente lista de servidores
settings-sandbox-network-blocked = Bloqueada

## Configurações — Downloads e armazenamento
settings-downloads-subtitle = Downloads paralelos, onde o Hermes guarda seus dados e o cache.
settings-downloads-network = Downloads
settings-downloads-parallel = Downloads paralelos
settings-downloads-parallel-desc = Total de arquivos baixados ao mesmo tempo.
settings-downloads-per-host = Por servidor
settings-downloads-per-host-desc = Downloads simultâneos do mesmo host.
settings-downloads-folders = Pastas
settings-downloads-data = Pasta de dados
settings-downloads-config = Configuração
settings-downloads-cache-dir = Cache
settings-downloads-open = Abrir
settings-downloads-cache = Cache
settings-downloads-cache-desc = Imagens, respostas de API e modpacks baixados. Pode ser limpo com segurança.
settings-downloads-cache-size = Tamanho do cache: { $size }
settings-downloads-measuring = medindo…
settings-downloads-clear = Limpar cache
settings-downloads-clearing = Limpando…
settings-mock-note = Modo de demonstração: nada é gravado em disco.


## Configurações — Atalhos
settings-shortcuts-subtitle = Atalhos de teclado disponíveis em todo o Hermes. Clique em um atalho para alterá-lo.
settings-shortcuts-global = Globais
settings-shortcuts-global-desc = Cada ação pode ter vários atalhos; o primeiro aparece nos menus e dicas.
settings-shortcuts-fixed = Fixos
settings-shortcuts-fixed-desc = Teclas usadas para navegar e fechar diálogos. Não podem ser alteradas.
settings-shortcut-filter = Filtrar a lista atual
settings-shortcut-refresh = Atualizar (Descobrir: pesquisar novamente)
settings-shortcuts-not-set = Não definido
settings-shortcuts-press = Pressione as teclas…
settings-shortcuts-capture-hint = Esc cancela · Backspace remove este atalho
settings-shortcuts-use-esc = Usar Esc
settings-shortcuts-add = Adicionar atalho alternativo
settings-shortcuts-change = Alterar atalho
settings-shortcuts-remove = Remover atalho
settings-shortcuts-reset = Restaurar padrão
settings-shortcuts-reset-all = Restaurar todos
settings-shortcuts-conflict = { $chord } já é usado por “{ $action }”. Mover para “{ $target }”?
settings-shortcuts-replace = Substituir
settings-shortcuts-cancel = Cancelar
settings-shortcuts-rules = Atalhos precisam de { $os ->
        [mac] ⌃, ⌥ ou ⌘
       *[other] Ctrl ou Alt
    } (as teclas F1–F24 funcionam sozinhas). Esc sozinho só pode ser adicionado a Voltar e só age quando não há diálogo, menu ou seleção para fechar.
settings-shortcuts-reserved-text = { $chord } digita texto nos campos. Adicione Ctrl ou Alt.
settings-shortcuts-reserved-navigation = { $chord } move o foco ou edita texto. Adicione Ctrl ou Alt.
settings-shortcuts-reserved-editing = { $chord } é usado para copiar, colar e desfazer em campos de texto.
settings-shortcuts-reserved-system = { $chord } é usado pelo sistema operacional.
settings-shortcuts-reserved-escape = Esc sozinho fecha diálogos. Só pode ser adicionado a Voltar.
settings-shortcut-palette = Paleta de comandos
settings-shortcut-new-instance = Nova instância
settings-shortcut-settings = Configurações
settings-shortcut-back = Voltar
settings-shortcut-forward = Avançar
settings-shortcut-escape = Fechar diálogo / limpar seleção
settings-shortcut-tab = Mover o foco para o próximo controle
settings-shortcut-activate = Ativar o controle focado

## Configurações — Avançado
settings-advanced-subtitle = Diagnóstico para solução de problemas.
settings-advanced-diagnostics = Diagnóstico
settings-advanced-log-level = Nível de log
settings-advanced-log-level-desc = O padrão usa a variável de ambiente RUST_LOG ({ $default }). As mudanças valem na hora.
settings-advanced-log-default = Padrão
settings-advanced-log-error = Erro
settings-advanced-log-warn = Aviso
settings-advanced-log-info = Info
settings-advanced-log-debug = Debug
settings-advanced-log-trace = Trace
settings-advanced-logs = Pasta de logs
settings-advanced-logs-desc = { $path }
settings-advanced-open-logs = Abrir pasta de logs

## Configurações — Sobre
settings-about-version = Versão { $version }
settings-about-license = Licença
settings-about-license-desc = Software livre sob a Apache License 2.0.
settings-about-third-party = Componentes de terceiros
settings-about-third-party-desc = GPUI Kit (Apache-2.0), ícones Lucide (ISC), fontes Inter e JetBrains Mono (SIL OFL 1.1) e outras crates Rust permissivas.
settings-about-links = Links
settings-about-link-license = Apache License 2.0
settings-about-link-lucide = Licença dos ícones Lucide
settings-about-link-inter = Licença da fonte Inter
settings-about-link-gpui = GPUI Kit
settings-about-trademark = Marcas registradas
settings-about-trademark-body = NÃO É UM PRODUTO OFICIAL DO MINECRAFT. NÃO É APROVADO NEM ASSOCIADO À MOJANG OU À MICROSOFT. Minecraft é uma marca registrada da Mojang AB.
settings-about-name-notice = O nome e o logotipo "Hermes Client" não são cobertos pela licença do software.

# CurseForge: arquivos cujos autores bloquearam downloads por terceiros
discover-manual-open-page = Abrir página de download

# Nova instância: arquivos bloqueados na prévia da importação, criação de grupo; estado de instalação
newinst-plan-manual-found = { $found } de { $count } encontrados
newinst-plan-manual-all-found = { $count ->
    [one] O arquivo bloqueado foi encontrado: ele é copiado para a instância quando ela for criada.
   *[other] Todos os { $count } arquivos bloqueados foram encontrados: eles são copiados para a instância quando ela for criada.
}
newinst-manual-status-found = Encontrado
newinst-manual-status-missing = Aguardando download
newinst-manual-download = Baixar
newinst-manual-watching = Observando sua pasta Downloads
newinst-group-create-tip = Criar grupo
library-installing-cancel = Instalando: Jogar fica disponível quando terminar. Clique para cancelar.
instance-play-installing-tip = Esta instância ainda está sendo instalada. Jogar fica disponível quando terminar.
instance-cancel-install = Cancelar instalação
job-install-java = Instalando o Java { $major } ({ $vendor })
