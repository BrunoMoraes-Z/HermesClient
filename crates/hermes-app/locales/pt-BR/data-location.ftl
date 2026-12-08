# Local dos dados: Configurações > Downloads e armazenamento > Pastas, o diálogo "mover dados" e o
# aviso de fallback.

data-location-kind-exe-dir = Ao lado do launcher
data-location-kind-system = Pastas do sistema
data-location-kind-custom = Pasta personalizada
data-location-kind-override = Definida por HERMES_DATA_DIR
data-location-kind-legacy-portable = Portátil (formato antigo)
data-location-desc-exe-dir = Instâncias, configurações e cache ficam em pastas ao lado do hermes.exe.
data-location-desc-system = O Hermes usa as pastas de dados de aplicativos do seu perfil de usuário.
data-location-desc-custom = O Hermes guarda suas pastas em um local que você escolheu.
data-location-desc-override = A variável de ambiente HERMES_DATA_DIR define a pasta de dados, então ela não pode ser alterada aqui.
data-location-desc-legacy-portable = Esta cópia portátil guarda tudo dentro da sua pasta data.
data-location-row = Local
data-location-row-desc = Mover renomeia ou copia todas as pastas do Hermes e depois reinicia o Hermes.
data-location-change = Alterar…
data-location-move-default = Mover para junto do launcher
data-location-bootstrap = A escolha fica salva em { $path }.
data-location-fallback-exe = A pasta do launcher ({ $path }) é somente leitura para o seu usuário, então o Hermes usa as pastas do sistema.
data-location-fallback-custom = A pasta { $path } não está disponível, então o Hermes usa as pastas do sistema desta vez.
data-location-pick-prompt = Escolher pasta

data-move-offer-title = Mover seus dados do Hermes?
data-move-offer-desc = O Hermes agora guarda os dados em pastas ao lado do launcher. Suas instâncias, contas e configurações de uma versão anterior ainda estão nas pastas do sistema.
data-move-confirm-title = Mover os dados do Hermes?
data-move-confirm-desc = Instâncias, configurações e cache serão movidos para o novo local (pastas data, config e cache). O Hermes reinicia ao terminar.
data-move-from = Local atual
data-move-to = Novo local
data-move-size = { $size } em { $files ->
    [one] { $files } arquivo
   *[other] { $files } arquivos
}
data-move-measuring = Medindo…
data-move-blocked-game = Feche os jogos em execução antes de mover os dados.
data-move-blocked-jobs = Aguarde downloads e instalações terminarem antes de mover os dados.
data-move-start = Mover dados
data-move-keep = Manter local atual
data-move-cancel = Cancelar
data-move-moving-title = Movendo seus dados…
data-move-moving-desc = Mantenha o Hermes aberto. Se algo falhar, tudo continua no local atual.
data-move-progress = { $done } de { $total }
data-move-done-title = Dados movidos
data-move-done-desc = O Hermes agora guarda os dados em { $path }. Reinicie o Hermes para continuar.
data-move-leftovers = Alguns arquivos antigos não puderam ser removidos porque estão em uso. Você pode apagá-los depois: { $path }
data-move-restart = Reiniciar o Hermes
data-move-failed-title = Não foi possível mover os dados
data-move-failed-desc = Seus dados ficaram no local atual.
data-move-close = Fechar
data-move-job = Movendo dados do Hermes
data-move-keep-failed = Não foi possível salvar a escolha em { $path }.

data-notice-title = Usando as pastas do sistema
data-notice-ok = OK
