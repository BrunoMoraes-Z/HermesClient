# Configurações → Comportamento e a bandeja do sistema (área de notificação).

settings-behavior = Comportamento
settings-behavior-subtitle = O que acontece quando você fecha a janela do launcher.
settings-behavior-window = Janela
settings-behavior-tray = Minimizar para a bandeja do sistema ao fechar
settings-behavior-tray-desc = O botão de fechar esconde o Hermes Client na área de notificação. Clique no ícone da bandeja para trazer a janela de volta; clique com o botão direito para jogar, trocar de conta ou sair.
settings-behavior-tray-unsupported = A bandeja do sistema ainda não está disponível nesta plataforma.
settings-behavior-games = Jogos em execução continuam rodando
settings-behavior-games-desc = Fechar a janela nunca encerra um jogo. O Hermes Client fica em segundo plano até o último jogo terminar; abri-lo de novo traz a janela de volta.

tray-open = Abrir o Hermes Client
tray-play = Jogar
tray-more = Mais…
tray-no-instances = Nenhuma instância
tray-instance-running = { $name } (em execução)
tray-account = Conta
tray-account-offline = { $name } (offline)
tray-no-accounts = Nenhuma conta
tray-stop = Parar { $name }
tray-quit = Sair
tray-tooltip-playing = Jogando { $name }
tray-quit-confirm = { $count ->
    [one] { $games } está em execução. Sair do Hermes Client encerra o jogo. Sair mesmo assim?
   *[other] { $count } jogos estão em execução ({ $games }). Sair do Hermes Client encerra todos. Sair mesmo assim?
}
