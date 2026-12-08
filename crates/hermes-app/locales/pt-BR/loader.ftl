# Instância → Configurações → Jogo e loader (trocar a versão do Minecraft e o loader de mods).

inst-settings-game = Jogo e loader
instance-chip-change-loader = Trocar a versão do jogo ou o loader
loader-desc = Troque a versão do Minecraft e adicione, troque ou remova o loader de mods.
loader-vanilla = Vanilla
loader-current = atual
loader-mc-version = Versão do Minecraft
loader-show-snapshots = Mostrar snapshots
loader-checking = Verificando quais loaders suportam esta versão…
loader-unavailable = Indisponível para { $version }: { $loaders }
loader-vanilla-note = Sem loader: os mods da pasta mods não são carregados.
loader-pick-recommended = Recomendada ({ $version })
loader-pick-latest = Mais recente ({ $version })
loader-version-warning = Trocar o Minecraft de { $from } para { $to } pode quebrar mundos e mods. Um mundo aberto numa versão mais nova não pode ser aberto de novo numa mais antiga.
loader-backup-worlds = { $count ->
    [one] Fazer backup do mundo antes
   *[other] Fazer backup dos { $count } mundos antes
}
loader-remove-warning = { $count ->
    [one] O Vanilla não carrega mods: 1 mod ativo continua na pasta mods, mas não será carregado.
   *[other] O Vanilla não carrega mods: { $count } mods ativos continuam na pasta mods, mas não serão carregados.
}
loader-switch-warning = { $count ->
    [one] 1 mod ativo foi feito para outro loader e não será carregado com o { $loader }.
   *[other] { $count } mods ativos foram feitos para outro loader e não serão carregados com o { $loader }.
}
loader-inactive-mods = { $count ->
    [one] 1 mod ativo feito para { $made } está inativo com { $loader }. Ele continua na pasta mods.
   *[other] { $count } mods ativos feitos para { $made } estão inativos com { $loader }. Eles continuam na pasta mods.
}
loader-more = +{ $count } outros
loader-disable-mods = Desativá-los
loader-mods-disabled = { $count ->
    [one] 1 mod desativado.
   *[other] { $count } mods desativados.
}
loader-running = Feche o jogo para trocar a versão ou o loader.
loader-busy = Outra tarefa está usando esta instância; aguarde ela terminar.
loader-reset = Desfazer
loader-apply = Aplicar e instalar
loader-applied = Versão do jogo e loader atualizados.
loader-job-title = Mudar { $name } para { $target }
