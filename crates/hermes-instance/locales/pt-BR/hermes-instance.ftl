# hermes-instance — Português (Brasil)

## Errors
instance-error-not-found = Instância não encontrada: { $id }
instance-error-running = A instância está em execução. Feche o jogo para editar.
instance-error-in-use = "{ $file }" está em uso, provavelmente pelo jogo em execução. Feche o jogo e tente de novo.
instance-error-duplicate-name = Já existe uma instância chamada "{ $name }".
instance-error-name-empty = O nome não pode ficar vazio.
instance-error-name-too-long = O nome pode ter no máximo { $max } caracteres.
instance-error-name-control-chars = O nome contém caracteres inválidos.
instance-error-schema-too-new = Esta instância foi salva por uma versão mais nova do Hermes (formato { $found }, suportado { $supported }). Ela foi aberta somente para leitura.
instance-error-invalid-config = O arquivo de configuração da instância está danificado.
instance-error-group-not-found = Grupo não encontrado: { $group }
instance-error-duplicate-group-name = Já existe um grupo chamado "{ $name }".
instance-error-group-name-too-long = O nome do grupo pode ter no máximo { $max } caracteres.
instance-error-enable-conflict = Existem "{ $file }" e uma cópia desativada ao mesmo tempo. Remova uma delas primeiro.
instance-error-options-without-version = Os controles serão aplicados depois do primeiro lançamento desta instância.
instance-error-image-rejected = Esta imagem não pode ser usada. Use PNG, JPEG, WebP ou GIF com até 4 MB e 4096×4096 pixels.
instance-error-timeout = O servidor não respondeu a tempo.
instance-error-ping = Não foi possível contatar o servidor.
instance-error-internal = Erro inesperado: { $detail }

## Keybind categories
instance-key-category-movement = Movimento
instance-key-category-gameplay = Gameplay
instance-key-category-inventory = Inventário
instance-key-category-multiplayer = Multijogador
instance-key-category-interface = Interface
instance-key-category-creative = Criativo
instance-key-category-misc = Diversos

## Resource pack scanner
instance-scan-path-traversal = "{ $entry }" tenta gravar fora da pasta do pacote.
instance-scan-executable = "{ $entry }" parece um programa ou biblioteca nativa.
instance-scan-font = O pacote contém uma fonte TrueType/OpenType ("{ $entry }").
instance-scan-anomalous-font = A fonte "{ $entry }" está malformada ou é grande demais.
instance-scan-ttf-provider = "{ $entry }" carrega uma fonte TrueType.
instance-scan-core-shader = O pacote substitui shaders principais ("{ $entry }").
instance-scan-oversized-entry = "{ $entry }" é grande demais ({ $size } bytes).
instance-scan-zip-bomb = O pacote se expande para um tamanho suspeito ({ $total } bytes).
instance-scan-too-many-entries = O pacote tem arquivos demais ({ $count }).
instance-scan-unreadable = Não foi possível ler o pacote.
