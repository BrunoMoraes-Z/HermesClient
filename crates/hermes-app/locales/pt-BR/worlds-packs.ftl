# Descobrir: instalação Technic e FTB (somente leitura)
discover-ftb-open = Site do FTB
discover-ftb-notice-title = Fonte experimental
discover-ftb-notice = Pacotes FTB são instalados pela API não oficial da Feed The Beast, que pode mudar sem aviso. A instalação usa a versão estável mais recente. Arquivos hospedados só no CurseForge são baixados pela API do CurseForge quando há uma chave configurada; caso contrário, e quando o autor bloqueia downloads por terceiros, eles são listados para download manual.
discover-technic-installs = instalações
discover-technic-solder = Pacote Solder
discover-technic-solder-down = Servidor Solder inacessível
discover-technic-zip = Zip único
discover-technic-install-build = Instalar build { $build }
discover-technic-install-note = Instala como uma nova instância. Cada arquivo do Solder é conferido com o MD5 publicado; pacotes antigos com bin/modpack.jar são configurados como jar mods.
discover-technic-zip-version = Este pacote é um download único (versão { $version }).
discover-technic-recommended = Recomendada
discover-no-filters = Esta fonte não tem filtros de busca; ela lista apenas modpacks.
discover-technic-latest = Mais recente
technic-error-md5 = "{ $file }" não confere com o checksum publicado pelo servidor Solder do pacote. Ele não foi instalado; tente de novo mais tarde.
technic-error-nothing = Este pacote não tem nenhuma build para baixar.
technic-error-no-minecraft = O pacote não informa qual versão do Minecraft precisa.

# Instância → Mundos
worlds-title = Mundos
worlds-summary = { $count ->
    [one] 1 mundo · { $size }
   *[other] { $count } mundos · { $size }
}
worlds-empty = Nenhum mundo ainda. Jogue uma vez ou restaure um backup.
worlds-refresh = Atualizar
worlds-open-saves = Abrir pasta saves
worlds-restore = Restaurar backup
worlds-restore-recent = Backups recentes
worlds-restore-file = Escolher um arquivo zip…
worlds-restore-dialog = Restaurar backup de mundo
worlds-zip-filter = Backup de mundo (zip)
worlds-damaged = level.dat ilegível
worlds-mode-survival = Sobrevivência
worlds-mode-creative = Criativo
worlds-mode-adventure = Aventura
worlds-mode-spectator = Espectador
worlds-mode-hardcore = Hardcore
worlds-mode-unknown = Modo desconhecido
worlds-field-mode = Modo de jogo
worlds-field-version = Aberto pela última vez na
worlds-field-played = Última vez jogado
worlds-field-size = Tamanho
worlds-field-backup = Último backup
worlds-backup = Fazer backup
worlds-backup-none = Nunca
worlds-backup-done = Backup salvo: { $file }
worlds-restore-done = Restaurado como "{ $name }"
worlds-copy-to = Copiar para instância
worlds-copy-done = Mundo copiado para { $instance }
worlds-delete = Mover para a lixeira
worlds-deleted = "{ $name }" movido para a lixeira
worlds-locked = Feche o jogo para alterar este mundo.
worlds-job-backup = Backup de { $name }
worlds-job-restore = Restaurar { $file }
worlds-job-copy = Copiar { $name } para { $instance }
worlds-datapacks = Data packs
worlds-datapacks-empty = Este mundo não tem data packs.
worlds-datapacks-hint = As mudanças valem na próxima vez que o mundo for aberto.
worlds-datapack-add = Adicionar
worlds-datapack-dialog = Adicionar data packs
worlds-datapack-filter = Data pack (zip)
worlds-datapack-remove = Mover para a lixeira
worlds-datapack-removed = "{ $name }" movido para a lixeira
worlds-datapack-from-disk = Do disco…
worlds-datapack-from-library = Dos data packs baixados…
worlds-datapack-browse = Procurar data packs
worlds-datapack-library = Data packs baixados
worlds-datapack-library-empty = Nenhum data pack baixado para esta instância ainda. Use "Procurar data packs" para encontrar alguns.
worlds-datapack-library-worlds = Adicionar aos mundos
worlds-datapack-library-apply = { $worlds ->
    [one] Adicionar a 1 mundo
   *[other] Adicionar a { $worlds } mundos
}
worlds-datapack-library-added = { $count ->
    [one] 1 data pack adicionado a { $list }
   *[other] { $count } data packs adicionados a { $list }
}

# Contas: client ID ainda não aprovado pela Mojang
accounts-login-not-approved-title = O login do Minecraft ainda não está liberado para esta build
accounts-login-not-approved = Sua conta Microsoft entrou corretamente, mas os servidores do Minecraft recusaram esta cópia do Hermes: o registro de aplicativo (client ID) dela ainda aguarda a aprovação da Mojang. Não é um problema da sua conta, e tentar de novo não vai adiantar até a aprovação sair.
accounts-login-not-approved-offline = Enquanto isso, você pode jogar singleplayer, LAN e servidores em modo offline com uma conta offline.
accounts-login-not-approved-no-offline = Contas offline são liberadas depois que uma conta Microsoft que possui o Minecraft é adicionada; por enquanto, use uma build do Hermes com client ID aprovado.
accounts-login-use-offline = Usar uma conta offline
