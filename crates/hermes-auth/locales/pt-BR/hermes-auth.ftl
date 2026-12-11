# hermes-auth — pt-BR

## Login steps
auth-step-browser = Navegador
auth-step-xbox-live = Xbox Live
auth-step-minecraft = Minecraft
auth-step-profile = Perfil
auth-step-done = Concluído

## Error titles
auth-title-xbox = Não foi possível entrar no Xbox Live
auth-title-network = Falha de conexão
auth-title-session-expired = Sessão expirada
auth-title-microsoft-unavailable = Login Microsoft indisponível
auth-title-no-profile = Perfil Java não encontrado
auth-title-no-game = Jogo não encontrado na conta
auth-title-skin = Skin inválida
auth-title-generic = Erro na conta

## Errors
auth-microsoft-unavailable = Login Microsoft indisponível nesta build.
auth-cancelled = Login cancelado.
auth-random-failed = O sistema não conseguiu gerar números aleatórios seguros. Reinicie o launcher e tente de novo.
auth-login-timeout = O login no navegador demorou demais. Tente de novo.
auth-loopback-failed = Não foi possível abrir o servidor local de login. Verifique o firewall ou antivírus, ou use "Entrar em outro dispositivo".
auth-oauth-error = A Microsoft recusou o login ({ $code }). Tente de novo.
auth-access-denied = Você recusou o acesso na página da Microsoft.
auth-device-code-expired = O código de login expirou. Gere um novo código e tente de novo.
auth-relogin-required = A sessão desta conta expirou ou foi revogada. Entre novamente com a conta Microsoft.
auth-xsts-banned = Esta conta Microsoft foi suspensa dos serviços Xbox e não pode entrar no Minecraft.
auth-xsts-no-xbox-account = Sua conta Microsoft ainda não tem um perfil Xbox. Crie um gratuitamente em xbox.com e tente de novo.
auth-xsts-country-unavailable = O Xbox Live não está disponível no país/região da sua conta.
auth-xsts-age-verification = É necessário verificar a idade da conta na página do Xbox antes de jogar.
auth-xsts-child-not-in-family = Contas de menores precisam ser adicionadas a um grupo Família Microsoft por um adulto, que também deve permitir jogos multijogador.
auth-xsts-transient = Falha temporária ao autenticar no Xbox. Tente de novo.
auth-xsts-unknown = O Xbox Live recusou o login desta conta (erro { $xerr }).
auth-app-not-approved = Esta build do Hermes ainda não está autorizada a usar a API do Minecraft (client ID aguardando aprovação da Mojang).
auth-rate-limited = Muitas tentativas de login seguidas. Aguarde alguns minutos e tente de novo.
auth-no-game = Esta conta Microsoft não possui o Minecraft: Java Edition.
auth-no-profile = A conta possui o jogo, mas ainda não tem um perfil Java. Abra o minecraft.net ou o launcher oficial uma vez para escolher o nome de jogador.
auth-invalid-offline-name = Nome de jogador inválido: use de 3 a 16 caracteres entre letras, números e _.
auth-offline-not-allowed = Contas offline exigem ao menos uma conta Microsoft que possua o Minecraft.
auth-account-not-found = Conta não encontrada.
auth-not-microsoft = Esta ação exige uma conta Microsoft.
auth-skin-too-large = O arquivo da skin tem { $size-kb } KB; o máximo é { $max-kb } KB.
auth-skin-not-png = O arquivo não é uma imagem PNG.
auth-skin-corrupt = O arquivo PNG está danificado ou incompleto.
auth-skin-animated = PNGs animados não são aceitos como skin.
auth-skin-bad-dimensions = A skin deve ter 64×64 ou 64×32 pixels (esta tem { $width }×{ $height }).
auth-skin-bad-url = A URL da skin precisa começar com http:// ou https://.
auth-skin-rejected = Os servidores do Minecraft recusaram esta skin.
auth-skin-url-invalid = Este não é um endereço web válido. Cole o link completo do arquivo PNG da skin.
auth-skin-url-timeout = { $host } não respondeu em { $seconds } segundos. Verifique sua conexão ou tente mais tarde.
auth-skin-url-unreachable = Não foi possível acessar { $host }. Verifique o endereço e sua conexão com a internet.
auth-skin-url-blocked = { $host } recusou o download (HTTP { $status }). O site pode exigir login ou captcha: abra o link no navegador, salve o PNG e use "Adicionar skin à biblioteca".
auth-skin-url-not-found = { $host } não tem nenhum arquivo neste endereço (HTTP 404). Confira o link.
auth-skin-url-http = { $host } não conseguiu entregar o arquivo (HTTP { $status }). Tente mais tarde.
auth-skin-url-web-page = { $host } devolveu uma página web, não uma imagem. Use o link direto do PNG (clique com o botão direito na imagem da skin → Copiar endereço da imagem).
auth-skin-url-too-large = O arquivo neste endereço é muito maior que uma skin (o máximo é { $max-kb } KB).
auth-skin-url-cancelled = Download cancelado.
auth-cape-not-owned = Esta capa não pertence a esta conta.
auth-invalid-texture = Uma imagem de skin ou capa dos servidores do Minecraft é inválida.
auth-invalid-response = Resposta inesperada dos servidores da Microsoft/Mojang. Tente mais tarde.
auth-network = Não foi possível falar com os servidores da Microsoft/Mojang. Verifique sua internet e tente de novo.
auth-store-failed = Não foi possível salvar a lista de contas.
auth-token-store-failed = Não foi possível acessar o cofre de credenciais do sistema.

## Loopback page (shown in the browser after login)
auth-loopback-page-title = Hermes Client
auth-loopback-success-heading = Login concluído
auth-loopback-success-body = Você já pode fechar esta aba e voltar ao Hermes Client.
auth-loopback-failure-heading = Falha no login
auth-loopback-failure-body = Volte ao Hermes Client e tente de novo.
auth-loopback-not-found = Página não encontrada.
auth-loopback-bad-request = Requisição inválida.
