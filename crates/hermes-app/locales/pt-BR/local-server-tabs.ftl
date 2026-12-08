# Abas do servidor local: Propriedades, editor de MOTD, Mundos e data packs, Plugins/Mods, Arquivos.

local-close = Fechar

## Propriedades

local-props-search = Buscar propriedade
local-props-adv-filter = Filtrar chaves
local-props-new-key = nova-chave
local-props-new-value = valor
local-props-section-general = Geral
local-props-section-world = Mundo
local-props-section-network = Rede
local-props-section-advanced = Avançado
local-props-file-note = Chaves desconhecidas (de plugins ou versões novas) e comentários são preservados ao salvar.
local-props-open-file = Abrir arquivo
local-props-restart-title = { $count ->
    [one] Reinicie para aplicar 1 alteração salva
   *[other] Reinicie para aplicar { $count } alterações salvas
}
local-props-restart-detail = { $keys } { $count ->
    [one] é lida
   *[other] são lidas
} só quando o servidor inicia. { $players ->
    [0] Ninguém está online.
    [one] 1 jogador online será desconectado.
   *[other] { $players } jogadores online serão desconectados.
}
local-props-later = Depois
local-props-restart-now = Reiniciar agora
local-props-count = { $count ->
    [one] 1 propriedade
   *[other] { $count } propriedades
}
local-props-no-match = Nada corresponde à busca.
local-props-live = aplica na hora
local-props-offline-title = Qualquer pessoa entra com qualquer nome
local-props-offline-body = Sem verificar a conta Microsoft, alguém pode entrar como você (administrador) e skins não carregam. Use só atrás de um proxy Velocity/BungeeCord ou numa rede local de confiança.
local-props-rcon-title = Usar este RCON na Central?
local-props-rcon-body = Cria a conexão "{ $name } (RCON)" com localhost:{ $port } e a mesma senha, para acessar de outro PC ou de ferramentas.
local-props-rcon-add = Adicionar conexão RCON
local-props-off = Desligado
local-props-unsaved = não salvo
local-props-generate = Gerar
local-props-unit-blocks = blocos
local-props-server-ip-empty = vazio — todas
local-props-seed-random = Aleatória
local-props-errors = { $count ->
    [one] 1 erro em { $section } › { $key }
   *[other] { $count } erros, o primeiro em { $section } › { $key }
}
local-props-after-restart = valem após reiniciar
local-props-unsaved-count = { $count ->
    [one] 1 alteração não salva
   *[other] { $count } alterações não salvas
}
local-props-save = Salvar
local-props-discard = Descartar
local-props-filter-all = Todas
local-props-filter-modified = Modificadas { $count }
local-props-filter-unknown = Desconhecidas { $count }
local-props-add-key = Adicionar chave
local-props-add = Adicionar
local-props-col-key = Chave
local-props-col-value = Valor
local-props-col-default = Padrão
local-props-adv-desc = Tudo do server.properties que não está nas outras seções. Valores brutos, validados pelo tipo.
local-props-unknown-kept = desconhecida · mantida
local-props-modified = modificada
local-props-revert = Reverter

local-props-key-motd = Mensagem do dia (MOTD)
local-props-key-max-players = Jogadores máximos
local-props-key-gamemode = Modo de jogo padrão
local-props-key-difficulty = Dificuldade
local-props-key-hardcore = Hardcore
local-props-key-pvp = PvP
local-props-key-online-mode = Modo online (verificar contas)
local-props-key-white-list = Whitelist
local-props-key-level-name = Mundo ativo
local-props-key-level-seed = Semente
local-props-key-level-type = Tipo de mundo
local-props-key-generate-structures = Gerar estruturas
local-props-key-spawn-protection = Proteção do spawn
local-props-key-view-distance = Distância de visão
local-props-key-simulation-distance = Distância de simulação
local-props-key-server-port = Porta
local-props-key-server-ip = IP de escuta
local-props-key-enable-rcon = RCON
local-props-key-rcon-port = Porta RCON
local-props-key-rcon-password = Senha RCON
local-props-key-enable-query = Query (GameSpy4)

local-props-gamemode-survival = Sobrevivência
local-props-gamemode-creative = Criativo
local-props-gamemode-adventure = Aventura
local-props-gamemode-spectator = Espectador
local-props-difficulty-peaceful = Pacífico
local-props-difficulty-easy = Fácil
local-props-difficulty-normal = Normal
local-props-difficulty-hard = Difícil
local-props-level-type-minecraft-normal = Normal (minecraft:normal)
local-props-level-type-minecraft-flat = Plano (minecraft:flat)
local-props-level-type-minecraft-large-biomes = Biomas grandes (minecraft:large_biomes)
local-props-level-type-minecraft-amplified = Amplificado (minecraft:amplified)
local-props-level-type-minecraft-single-biome-surface = Bioma único (minecraft:single_biome_surface)
local-props-level-type-default = Normal (default)
local-props-level-type-flat = Plano (flat)
local-props-level-type-amplified = Amplificado (amplified)

## Editor de MOTD

local-motd-edit = Editar MOTD…
local-motd-title = Editar MOTD
local-motd-visual = Visual
local-motd-code = Código §
local-motd-limit = Máximo de 2 linhas · Enter vai para a linha 2
local-motd-bold = Negrito
local-motd-italic = Itálico
local-motd-underline = Sublinhado
local-motd-strikethrough = Tachado
local-motd-obfuscated = Embaralhado
local-motd-preview = Pré-visualização · lista de multiplayer
local-motd-preview-note = ícone, jogadores e ping reais do servidor
local-motd-raw = Código com §
local-motd-copy = Copiar
local-motd-raw-note = Ao salvar, o Hermes grava § como § no server.properties, que funciona em qualquer versão. No modo Código § você digita os códigos direto.
local-motd-selection = Seleção: { $styles }
local-motd-default = Restaurar padrão
local-motd-apply = Aplicar
local-motd-color-0 = preto
local-motd-color-1 = azul-escuro
local-motd-color-2 = verde-escuro
local-motd-color-3 = ciano-escuro
local-motd-color-4 = vermelho-escuro
local-motd-color-5 = roxo
local-motd-color-6 = dourado
local-motd-color-7 = cinza
local-motd-color-8 = cinza-escuro
local-motd-color-9 = azul
local-motd-color-a = verde
local-motd-color-b = ciano
local-motd-color-c = vermelho
local-motd-color-d = rosa
local-motd-color-e = amarelo
local-motd-color-f = branco

## Mundos

local-worlds-count = { $count ->
    [one] 1 mundo
   *[other] { $count } mundos
}
local-worlds-import = Importar…
local-worlds-import-zip = .zip de mundo…
local-worlds-import-folder = Pasta de mundo…
local-worlds-import-dialog = Importar um mundo
local-worlds-zip-filter = Arquivo zip
local-worlds-create = Criar mundo
local-worlds-empty = Nenhum mundo ainda. O servidor cria um na primeira inicialização.
local-worlds-drop = Arraste um .zip ou uma pasta de mundo para importar. O Hermes valida level.dat antes.
local-worlds-select-hint = Selecione um mundo para ver data packs e backups. A lista ativa vem do level.dat do mundo.
local-worlds-active = Ativo
local-worlds-active-lower = ativo
local-worlds-imported-tag = importado
local-worlds-pending-tag = ainda não gerado
local-worlds-pending-detail = Gerado pelo servidor quando ele iniciar com este mundo ativo
local-worlds-pending-seed = Semente { $seed } · gerado ao ativar
local-worlds-no-packs = sem data packs
local-worlds-packs = { $count ->
    [one] 1 data pack
   *[other] { $count } data packs
}
local-worlds-overworld = Overworld
local-worlds-all-dims = Overworld, Nether e End
local-worlds-no-backup = sem backup
local-worlds-backups = { $count ->
    [one] 1 backup
   *[other] { $count } backups
}
local-worlds-never-played = Nunca iniciado aqui
local-worlds-played-now = Jogado agora
local-worlds-played-ago = Último jogo { $when }
local-worlds-make-active = Tornar ativo
local-worlds-activated = O mundo ativo mudou. Ele carrega na próxima inicialização.
local-worlds-backup-now = Fazer backup agora
local-worlds-restore = Restaurar backup…
local-worlds-restore-short = Restaurar
local-worlds-rename = Renomear
local-worlds-rename-hint = Nome da pasta: letras, números, hífens. Vira o level-name quando ativo.
local-worlds-export = Exportar .zip
local-worlds-export-dialog = Exportar o mundo para…
local-worlds-export-done = Exportado { $file }
local-worlds-delete = Excluir mundo…
local-worlds-discard = Descartar
local-worlds-delete-ok = Excluir mundo
local-worlds-delete-title = Excluir "{ $name }"?
local-worlds-delete-body = A pasta vai para a lixeira e pode ser recuperada por lá.
local-worlds-delete-body-nobackup = A pasta vai para a lixeira e pode ser recuperada por lá. Este mundo não tem nenhum backup.
local-worlds-discard-body = Este mundo nunca foi gerado: só as configurações dele são esquecidas.
local-worlds-delete-backup = Fazer um backup antes de excluir ({ $size })
local-worlds-deleted = Mundo movido para a lixeira
local-worlds-job-backup = Fazendo backup de { $name }
local-worlds-backup-done = Backup criado
local-worlds-job-export = Exportando { $name }
local-worlds-imported = { $name } importado
local-worlds-restored = Backup restaurado como { $name }
local-worlds-created = Mundo { $name } criado
local-worlds-backups-title = Backups
local-worlds-backups-of = Backups de "{ $name }"
local-worlds-folder-link = Pasta
local-worlds-no-backups = Nenhum backup ainda.
local-worlds-last-backup = último { $when }
local-worlds-view = Ver
local-worlds-restore-note = Um backup é restaurado como um mundo novo (nada é sobrescrito); restaurar exige o servidor parado. Torne-o ativo para jogar.
local-worlds-switch-title = Trocar o mundo ativo?
local-worlds-switch-body = O servidor para (os jogadores são avisados), "{ $name }" vira o mundo ativo e o servidor inicia de novo. { $players ->
    [0] Ninguém está online.
    [one] 1 jogador está online.
   *[other] { $players } jogadores estão online.
}
local-worlds-switch-ok = Parar, trocar e iniciar
local-worlds-new-name = Mundo novo
local-worlds-name = Nome
local-worlds-folder = Pasta
local-worlds-folder-hint = Vira o level-name quando ativado.
local-worlds-folder-invalid = Use outro nome de pasta (já usado ou não permitido).
local-worlds-seed = Semente
local-worlds-seed-random = Aleatória
local-worlds-seed-roll = Sortear
local-worlds-seed-hint = Texto ou número. Vazio = aleatória.
local-worlds-type = Tipo de mundo
local-worlds-type-normal = Normal
local-worlds-type-normal-desc = Padrão do jogo
local-worlds-type-flat = Plano
local-worlds-type-flat-desc = Chão liso, bom p/ criativo
local-worlds-type-amplified = Amplificado
local-worlds-type-amplified-desc = Montanhas extremas; pesado
local-worlds-type-large-biomes = Biomas grandes
local-worlds-type-large-biomes-desc = Biomas 4× maiores
local-worlds-structures = Gerar estruturas
local-worlds-structures-desc = Vilas, templos, fortalezas
local-worlds-activate-now = Tornar ativo agora
local-worlds-activate-running = Reinicia o servidor ({ $players ->
    [one] 1 jogador online
   *[other] { $players } jogadores online
}) e gera o mundo na inicialização
local-worlds-activate-stopped = Gerado na próxima inicialização. Desligado: fica guardado para depois.
local-worlds-features = Recursos experimentais
local-worlds-features-hint = Escolhidos uma vez, quando o mundo é gerado. Só os recursos que esta versão tem são aplicados.
local-worlds-gen-time = Gerar leva ~30 s a 2 min
local-worlds-create-ok = Criar
local-worlds-create-restart = Criar e reiniciar

## Data packs

local-dp-title = Data packs
local-dp-active-count = { $on } de { $count } ativos
local-dp-add = Adicionar
local-dp-from-disk = Do disco…
local-dp-from-library = Da biblioteca do servidor ({ $count })
local-dp-from-library-plain = Da biblioteca do servidor
local-dp-search = Buscar data packs (MC { $version })
local-dp-disk-dialog = Adicionar data packs
local-dp-pending-running = { $count ->
    [one] 1 mudança pendente · servidor ligado
   *[other] { $count } mudanças pendentes · servidor ligado
}
local-dp-pending-stopped = { $count ->
    [one] 1 mudança pendente
   *[other] { $count } mudanças pendentes
}
local-dp-pending-body = Data packs só mudam ao reiniciar ou por comando. "Aplicar agora" envia /datapack enable ou disable para { $count ->
    [one] o pack
   *[other] os { $count } packs
} (depois de /reload para packs novos).
local-dp-apply-now = Aplicar agora
local-dp-restart = Reiniciar
local-dp-undo = Desfazer
local-dp-applied = Mudanças de data packs enviadas ao servidor
local-dp-builtin = embutido
local-dp-vanilla-desc = Conteúdo padrão do Minecraft
local-dp-active = ativo
local-dp-will-enable = ativa ao aplicar
local-dp-will-disable = desativa ao aplicar
local-dp-remove = Remover
local-dp-note = Data packs de geração (ex.: Terralith) só mudam chunks ainda não gerados. Remover um data pack em uso pode apagar itens ou blocos dele; faça backup antes.
local-dp-pending-world = Este mundo é gerado ao ativar; adicione data packs depois da primeira inicialização.
local-dp-unsupported-title = Indisponível no Minecraft { $version }
local-dp-unsupported-body = Data packs existem a partir da 1.13. Para usar, troque a versão do servidor em Configurações (o mundo é convertido; faça backup antes).
local-dp-library-title = Da biblioteca do servidor
local-worlds-library-filter = Filtrar
local-dp-library-empty = Nenhum data pack baixado neste PC ainda.
local-dp-in-world = já no mundo
local-dp-in-world-off = já no mundo · desativado
local-dp-add-to-worlds = Adicionar aos mundos
local-dp-running-note = Com o servidor ligado, entram desativados; ative e use "Aplicar agora".
local-dp-search-more = Buscar mais…
local-dp-add-n = Adicionar { $packs } a { $worlds ->
    [one] 1 mundo
   *[other] { $worlds } mundos
}
local-dp-added = { $count ->
    [one] 1 data pack adicionado
   *[other] { $count } data packs adicionados
}
local-dp-job-install = { $count ->
    [one] Instalando um data pack
   *[other] Instalando { $count } data packs
}
local-dp-search-title = Buscar data packs

## Plugins / Mods

local-content-filter-plugins = Filtrar plugins
local-content-filter-mods = Filtrar mods
local-content-installed = Instalados { $count }
local-content-search-plugins = Buscar plugins
local-content-search-mods = Buscar mods
local-content-add-jar = Adicionar .jar…
local-content-add-dialog = Adicionar jars
local-content-check = Verificar atualizações
local-content-checking = Verificando…
local-content-update-n = Atualizar { $count }
local-content-update-to = Atualizar · { $version }
local-content-restart-title = { $count ->
    [one] 1 mudança vale só depois de reiniciar
   *[other] { $count } mudanças valem só depois de reiniciar
}
local-content-restart-body = { $names }. O { $kind } não recarrega jars com o servidor ligado.
local-content-col-plugin = Plugin
local-content-col-mod = Mod
local-content-col-source = Fonte
local-content-col-side = Lado
local-content-col-compat = Compatibilidade
local-content-col-enabled = Ativo
local-content-empty = Nada instalado ainda.
local-content-footer = Desativar renomeia para .jar.disabled · Remover move para a lixeira do launcher
local-content-disabled = desativado
local-content-removing = removido ao reiniciar
local-content-failed = falhou ao carregar
local-content-remove = Remover
local-content-manual-source = Manual
local-content-made-for = Feito para { $version }
local-content-needs = Requer { $version }+
local-content-not-folia = Não suporta Folia
local-content-client-only = Mod só de cliente
local-content-no-info = Sem informação
local-content-damaged = Jar ilegível
local-content-side-all = Todos os lados
local-content-side-both = Servidor + jogadores
local-content-side-server = Só servidor
local-content-side-client = Só jogadores
local-content-client-title = { $count ->
    [one] { $names } é só de cliente e foi desativado
   *[other] { $names } são só de cliente e foram desativados
}
local-content-client-body = Mods de cliente travam ou são ignorados no servidor. O Hermes detectou pelo metadata e desligou.
local-content-job-install = Instalando { $name }
local-content-job-update = Atualizando { $name }
local-content-manual = { $name } só pode ser baixado pela página dele: ela abriu no navegador.

local-search-plugins = Buscar plugins
local-search-mods = Buscar mods
local-search-datapacks = Buscar data packs
local-search-sources = Fontes
local-search-configure = precisa de chave
local-search-compat = Compatibilidade
local-search-only = Só { $target }
local-search-compat-hint = Desligado: mostra também resultados feitos para outras versões.
local-search-empty = Nenhum resultado.
local-search-count = { $count ->
    [one] 1 resultado
   *[other] { $count } resultados
}
local-search-for = para "{ $query }" em { $sources }
local-search-dest = Instalar baixa para { $dest } e verifica o hash
local-search-by = por { $author }
local-search-install = Instalar
local-search-install-anyway = Instalar mesmo assim
local-search-installing = Instalando…
local-search-installed = Instalado

## Arquivos

local-files-filter = Filtrar nesta pasta
local-files-copy-path = Copiar caminho
local-files-summary = { $count ->
    [one] 1 item
   *[other] { $count } itens
} · { $size }
local-files-refresh = Atualizar
local-files-new-file = Novo arquivo
local-files-new-folder = Nova pasta
local-files-explorer = Abrir no Explorer
local-files-col-name = Nome
local-files-col-size = Tamanho
local-files-col-modified = Modificado
local-files-empty = Esta pasta está vazia.
local-files-selected = { $count } selecionados
local-files-clear = Limpar
local-files-delete = Excluir
local-files-delete-title = { $count ->
    [one] Excluir 1 item?
   *[other] Excluir { $count } itens?
}
local-files-delete-note = Eles vão para a lixeira do launcher.
local-files-rename = Renomear
local-files-create = Criar
local-files-invalid-name = Use um nome sem / \ : * ? " < > |.
local-files-open = Abrir
local-files-reveal = Mostrar no Explorer
local-files-open-props = Abrir em Propriedades
local-files-tag-world = mundo ativo
local-files-tag-jar = jar do servidor
local-files-running-note = Com o servidor ligado, os jars e o mundo ativo não podem ser renomeados nem excluídos.
local-files-days-ago = { $count ->
    [one] há 1 dia
   *[other] há { $count } dias
}
local-files-error = A operação de arquivo falhou: { $error }

## Dependências de plugins/mods (confirmação antes de instalar, dependências faltando)
local-deps-title = Instalar { $name }
local-deps-title-missing = Instalar dependências faltando
local-deps-summary = { $count ->
    [0] { $name }
    [one] { $name } + 1 dependência: { $list }
   *[other] { $name } + { $count } dependências: { $list }
}
local-deps-summary-missing = { $count ->
    [0] Nada pode ser instalado automaticamente
    [one] 1 dependência: { $list }
   *[other] { $count } dependências: { $list }
}
local-deps-section-install = Será instalado
local-deps-section-optional = Dependências opcionais
local-deps-section-warnings = Precisa da sua atenção
local-deps-role-target = Selecionado
local-deps-role-dependency = Dependência
local-deps-role-optional = Opcional
local-deps-optional-hint = Desmarcadas por padrão. As marcadas são instaladas com as dependências delas.
local-deps-warn-unavailable = { $name } é obrigatória, mas não tem versão para { $target }.
local-deps-warn-incompatible = { $name } está instalado e foi declarado incompatível.
local-deps-warn-external = { $name } é obrigatória e fica em um site externo: baixe pela página dela.
local-deps-warn-external-optional = { $name } (opcional) fica em um site externo.
local-deps-warn-not-found = { $name } não foi encontrada no Modrinth, Hangar nem CurseForge.
local-deps-warn-manual = { $name } só pode ser baixada pela página dela (o autor desativou downloads por terceiros).
local-deps-warn-truncated = Dependências demais: a lista parou em { $count } arquivos.
local-deps-open-page = Abrir página
local-deps-install = { $count ->
    [one] Instalar 1 arquivo
   *[other] Instalar { $count } arquivos
}
local-deps-hint = Downloads verificados por hash em { $dest }. Com o servidor rodando, entram no próximo reinício.
local-deps-toast-installed = { $count ->
    [0] { $name } instalado.
    [one] { $name } + 1 dependência instalados: { $list }.
   *[other] { $name } + { $count } dependências instalados: { $list }.
}
local-deps-toast-missing = { $count ->
    [one] 1 dependência faltando instalada: { $list }.
   *[other] { $count } dependências faltando instaladas: { $list }.
}
local-deps-toast-manual = Baixe manualmente: { $list }. As páginas abriram no navegador.
local-deps-missing-title = { $count ->
    [one] Falta 1 dependência obrigatória
   *[other] Faltam { $count } dependências obrigatórias
}
local-deps-missing-needed = { $name } (exigida por { $by })
local-deps-missing-install = Instalar dependências faltando
local-deps-job-resolve = Verificando as dependências de { $name }
local-deps-job-missing = Procurando dependências faltando
local-deps-checking = Verificando…
