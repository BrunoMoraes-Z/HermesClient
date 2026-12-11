# hermes-platforms: Modrinth, CurseForge, Technic, FTB e arquivos de modpack.

platforms-error-title = Erro na plataforma de conteúdo
platforms-provider-disabled-title = Plataforma indisponível
platforms-manual-download-title = Download manual necessário
platforms-pack-invalid-title = Modpack inválido

platforms-network-error = Não foi possível acessar a plataforma de conteúdo. Verifique sua conexão e tente novamente.
platforms-curseforge-key-missing = O CurseForge está indisponível porque nenhuma chave de API foi configurada. Defina { $env } ou informe uma chave nas Configurações.
platforms-provider-disabled = { $platform } está indisponível no momento.
platforms-not-found = { $what } não foi encontrado em { $platform }.
platforms-invalid-response = { $platform } retornou uma resposta inesperada. Tente novamente mais tarde.
platforms-invalid-input = O pedido à plataforma de conteúdo é inválido.
platforms-manual-download = O autor de "{ $file }" não permite downloads por launchers. Baixe o arquivo em { $url } e o Hermes o detectará.

platforms-pack-invalid = O arquivo do modpack está corrompido ou incompleto.
platforms-pack-unsafe-path = O modpack foi rejeitado porque contém um caminho inseguro: { $path }.
platforms-pack-too-large = O modpack foi rejeitado porque é grande demais ou tem arquivos demais.
platforms-pack-unknown-format = Este arquivo não é um modpack suportado (.mrpack do Modrinth ou zip do CurseForge).
platforms-pack-unsupported = Este modpack não é suportado: { $what }.
platforms-pack-blocked-domain = O modpack foi rejeitado: "{ $path }" seria baixado de um site não confiável ({ $url }).
platforms-pack-disk-error = Não foi possível gravar os arquivos do modpack no disco.

platforms-pack-warn-unknown-dependency = Dependência desconhecida do modpack ignorada: { $name }.
platforms-pack-warn-multiple-loaders = O modpack declara mais de um mod loader; usando { $loader }.
platforms-pack-warn-unknown-env = { $path }: ambiente de cliente desconhecido "{ $value }"; tratado como obrigatório.
platforms-pack-warn-untrusted-domain = { $path } será baixado de um site fora da lista confiável ({ $url }).
platforms-pack-warn-file-not-found = O arquivo { $file } do projeto { $project } não foi encontrado no CurseForge e será ignorado.
platforms-pack-warn-file-project-mismatch = O arquivo { $file } não pertence ao projeto { $project } e será ignorado.
platforms-pack-warn-world-skipped = O mundo "{ $name }" incluído no modpack não é instalado automaticamente.
platforms-pack-warn-ftb-jarmod = { $name } é um jar mod, que packs do FTB instalados pelo Hermes ainda não suportam; ele foi ignorado.
platforms-pack-warn-manual-downloads = { $count ->
    [one] Um arquivo não pode ser baixado automaticamente e precisa de download manual.
   *[other] { $count } arquivos não podem ser baixados automaticamente e precisam de download manual.
}
