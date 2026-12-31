# Modpack updates (library badge, instance Update button, update dialog).

status-pack-update = Atualização { $version }
status-pack-update-tip = Atualização do modpack disponível: { $version }
pack-update-menu = Versões do modpack…
pack-update-button = Atualizar
pack-update-button-tip = A versão { $version } do modpack está disponível
pack-update-title = Atualizar modpack
pack-update-installed = Instalada
pack-update-installed-tag = instalada
pack-update-target = Atualizar para
pack-update-unknown-version = Versão desconhecida
pack-update-unknown-source = Esta instância não foi instalada a partir de um modpack conhecido, então não é possível listar as versões.
pack-update-loading-versions = Carregando versões…
pack-update-pick-version = Escolha uma versão
pack-update-include-prereleases = Incluir versões beta e alfa
pack-update-channel-release = Estável
pack-update-channel-beta = Beta
pack-update-channel-alpha = Alfa
pack-update-changelog = Novidades
pack-update-loading-changelog = Carregando as novidades…
pack-update-no-changelog = Esta versão não tem lista de novidades.
pack-update-changes = O que muda
pack-update-analyzing = Baixando o modpack e comparando com esta instância…
pack-update-same-version = Esta versão já está instalada.
pack-update-no-changes = Nenhum arquivo muda.
pack-update-loader-change = Muda para { $target }
pack-update-mods-updated = { $count ->
    [one] 1 mod atualizado
   *[other] { $count } mods atualizados
}
pack-update-mods-added = { $count ->
    [one] 1 mod adicionado
   *[other] { $count } mods adicionados
}
pack-update-mods-removed = { $count ->
    [one] 1 mod removido
   *[other] { $count } mods removidos
}
pack-update-files-changed = Outros arquivos: { $added } adicionados, { $changed } alterados, { $removed } removidos
pack-update-conflicts = { $count ->
    [one] 1 arquivo que você alterou também muda no pack
   *[other] { $count } arquivos que você alterou também mudam no pack
}
pack-update-kept-modified = { $count ->
    [one] 1 arquivo que você alterou saiu do pack e será mantido
   *[other] { $count } arquivos que você alterou saíram do pack e serão mantidos
}
pack-update-manual = { $count ->
    [one] 1 arquivo precisa ser baixado manualmente (listado depois na aba Conteúdo)
   *[other] { $count } arquivos precisam ser baixados manualmente (listados depois na aba Conteúdo)
}
pack-update-download-size = Download: { $size }
pack-update-reconstructed = Os arquivos da versão instalada não estavam registrados; foram comparados com essa versão baixada de novo.
pack-update-conflicts-title = Arquivos que você alterou
pack-update-policy-title = Se você alterou um arquivo que o pack também altera
pack-update-keep-mine = Manter minhas alterações
pack-update-keep-mine-desc = Suas configs editadas ficam como estão. Recomendado.
pack-update-use-pack = Usar a versão do pack
pack-update-use-pack-desc = Substitui suas edições pelos arquivos novos do pack (elas vão para o backup).
pack-update-backup = Fazer backup dos mundos e configurações antes
pack-update-backup-hint = .hermes/backups
pack-update-downgrade-warning = Esta é uma versão mais antiga. Voltar pode estragar mundos criados com mods mais novos; mantenha o backup ligado.
pack-update-running = Feche o jogo para atualizar esta instância.
pack-update-user-files-kept = Mods e arquivos que você adicionou são mantidos.
pack-update-action-update = Atualizar para { $version }
pack-update-action-switch = Mudar para { $version }
pack-update-action-update-plain = Atualizar
pack-update-job = Atualizar { $name } para { $version }
pack-update-done = Modpack atualizado para { $version }.
pack-update-done-missing = Modpack atualizado para { $version }. { $count ->
    [one] 1 arquivo ainda precisa ser baixado manualmente (aba Conteúdo).
   *[other] { $count } arquivos ainda precisam ser baixados manualmente (aba Conteúdo).
}
pack-update-mock-applied = Modo de demonstração: nada foi alterado.
pack-update-failed = Não foi possível atualizar o modpack
pack-update-error-no-file = A versão { $version } não tem arquivo para baixar.
pack-reinstall-button = Reinstalar
pack-reinstall-title = Reinstalar { $name }?
pack-reinstall-body = A versão instalada do modpack é baixada de novo, e os mods, shaders e pacotes de recursos voltam ao estado original. Mods do pack que você atualizou ou trocou voltam para a versão do pack (a outra cópia fica nos backups da instância).
pack-reinstall-keeps = Seus mundos, opções, configurações, lista de servidores e os arquivos que você adicionou são mantidos.
pack-reinstall-note = Modpacks sem builds versionadas são reinstalados com a versão publicada agora.
pack-reinstall-job = Reinstalando { $name }
pack-reinstall-done = { $name } foi reinstalado ({ $count } arquivos restaurados).
pack-reinstall-done-missing = { $name } foi reinstalado, mas { $missing } arquivos precisam ser baixados manualmente (veja a aba Conteúdo).
