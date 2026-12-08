# Arquivos faltando: downloads manuais pendentes ("mods bloqueados"), arrastar e soltar, ações de erro.

missing-title = { $count ->
    [one] 1 arquivo precisa ser baixado manualmente
   *[other] { $count } arquivos precisam ser baixados manualmente
}
missing-title-optional = { $count ->
    [one] 1 arquivo opcional pode ser baixado manualmente
   *[other] { $count } arquivos opcionais podem ser baixados manualmente
}
missing-desc = Os autores não permitem que launchers os baixem. Abra a página de download de cada um no navegador; o Hermes confere cada arquivo pelo hash e o adiciona a esta instância.
missing-downloads-folder = Downloads
missing-watching = Observando { $folder } em busca de novos arquivos
missing-not-watching = A pasta Downloads não está sendo observada. Use “Localizar arquivo…” ou solte os arquivos aqui.
missing-check-again = Verificar Downloads de novo
missing-checking = Verificando…
missing-open-all = Abrir todas as páginas
missing-open-page = Abrir página de download
missing-locate = Localizar arquivo…
missing-dismiss = Remover da lista (o arquivo não será instalado)
missing-required = Obrigatório
missing-optional = Opcional
missing-action-show = Mostrar
missing-action-launch-anyway = Iniciar mesmo assim
missing-launch-blocked = { $count ->
    [one] 1 arquivo de “{ $instance }” precisa ser baixado manualmente antes de jogar.
   *[other] { $count } arquivos de “{ $instance }” precisam ser baixados manualmente antes de jogar.
}
missing-toast-found = “{ $file }” foi encontrado em Downloads e adicionado a “{ $instance }”.
missing-toast-located = “{ $file }” verificado e adicionado a “{ $instance }”.
missing-toast-none-found = Nenhum arquivo correspondente em Downloads ainda.
missing-toast-install-pending = { $count ->
    [one] 1 dependência precisa ser baixada manualmente.
   *[other] { $count } dependências precisam ser baixadas manualmente.
}
missing-toast-drop-resolved = { $count ->
    [one] 1 arquivo faltando adicionado a “{ $instance }”.
   *[other] { $count } arquivos faltando adicionados a “{ $instance }”.
}
missing-toast-drop-added = { $count ->
    [one] 1 arquivo adicionado a “{ $instance }”.
   *[other] { $count } arquivos adicionados a “{ $instance }”.
}
missing-toast-drop-present = { $count ->
    [one] Esse arquivo já está instalado.
   *[other] { $count } arquivos já estão instalados.
}
missing-toast-drop-rejected = “{ $file }” não foi adicionado: { $reason }
missing-drop-no-instance = Abra uma instância para adicionar mods ou pacotes soltando-os na janela.
missing-drop-unreadable = não foi possível ler o arquivo.
missing-drop-not-a-file = não é um arquivo.
missing-drop-datapack = é um data pack; adicione-o a um mundo na aba Mundos.
missing-drop-unsafe = o arquivo compactado está danificado ou contém caminhos inseguros.
missing-drop-unknown = não é um mod, pacote de recursos, pacote de shaders nem modpack.
missing-drop-bad-name = o nome do arquivo não é permitido.
missing-drop-exists = já existe outro arquivo chamado “{ $file }” instalado.
missing-error-mismatch = “{ $file }” não é o arquivo esperado (o hash não confere). Baixe-o de novo pela página de download.
missing-error-too-large = “{ $file }” é grande demais.
missing-error-not-a-file = “{ $file }” não é um arquivo.
missing-error-io = Não foi possível copiar o arquivo para a instância.

error-action-download-manually = Baixar manualmente
error-action-open-link = Abrir link
error-action-open-logs = Abrir logs
