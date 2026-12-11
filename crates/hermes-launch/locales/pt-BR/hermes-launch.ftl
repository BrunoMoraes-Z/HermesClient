# hermes-launch: launch pipeline messages.

# Instalador do Forge / NeoForge (launch-forge-*)
launch-forge-jar-mod-unsupported = O Forge para o Minecraft { $game } é um "jar mod" anterior ao instalador e não é suportado. Escolha o Minecraft 1.6.1 ou mais recente.
launch-forge-unsupported-game-version = O { $loader } não está disponível para o Minecraft { $game }.
launch-forge-not-forge-like = O { $loader } não é instalado com o instalador do Forge.
launch-forge-installer-not-found = O instalador do { $loader } na versão { $version } não foi encontrado. A versão pode ter sido removida; escolha outra.
launch-forge-invalid-installer = O instalador do loader está danificado ou usa um formato desconhecido ({ $what }).
launch-forge-unsafe-installer = O instalador do loader contém um arquivo inseguro e foi rejeitado: { $path }.
launch-forge-integrity-failed = Um arquivo do loader falhou na verificação de integridade ({ $what }). Tente instalar novamente.
launch-forge-processor-failed = Uma etapa de instalação do loader falhou ({ $processor }). Veja o log para detalhes.
launch-forge-processor-timeout = Uma etapa de instalação do loader demorou demais e foi interrompida ({ $processor }).
launch-forge-processor-output-mismatch = Uma etapa de instalação do loader gerou um arquivo inesperado ({ $processor }). Tente instalar novamente.
launch-forge-missing-library = Falta um arquivo necessário para o loader: { $library }.
launch-forge-disk-error = Não foi possível ler ou gravar um arquivo do loader no disco: { $path }.
launch-forge-cancelled = A instalação do loader foi cancelada.

# Pipeline de lançamento (launch-error-*, launch-warning-*, launch-exit-*)
launch-error-unsupported-loader = Esta versão do Hermes ainda não consegue iniciar instâncias { $loader }.
launch-error-loader-version-missing = Esta instância usa { $loader }, mas nenhuma versão do loader foi escolhida. Escolha uma nas configurações da instância.
launch-error-invalid-version = Os metadados do Minecraft { $version } estão incompletos ou inválidos.
launch-error-missing-library = Falta um arquivo necessário do jogo e ele não pode ser baixado: { $library }.
launch-error-java-not-found = Nenhum Java { $major } disponível. Instale um ou deixe o Hermes gerenciar o Java desta instância.
launch-error-java-incompatible = O Java escolhido é a versão { $actual }, mas este jogo precisa do Java { $required }.
launch-error-java-outside-data-root = O Java { $major } em { $path } não pode rodar dentro do sandbox porque está instalado fora da pasta de dados do Hermes. Use um Java gerenciado pelo Hermes.
launch-error-natives = Não foi possível extrair as bibliotecas nativas do jogo. Tente iniciar novamente.
launch-error-io = Não foi possível ler ou gravar { $path }.
launch-error-command-line-too-long = A linha de comando do jogo é longa demais ({ $length } caracteres).
launch-error-cancelled = O lançamento foi cancelado.
launch-warning-java-outside-data-root = O Java { $major } em { $path } está fora da pasta de dados do Hermes. O Hermes o executa no sandbox a partir de uma letra de unidade temporária; se isso falhar, copie-o para o Hermes ou use um Java gerenciado pelo Hermes.
launch-warning-java-newer = Usando Java { $actual } para um jogo feito para o Java { $required }.
launch-warning-unknown-placeholder = Os metadados da versão usam um argumento desconhecido (${ $name }); ele foi repassado sem alteração.
launch-warning-server-list-unavailable = "Somente servidores da lista" ainda não está disponível neste sistema, então esta instância roda com a rede bloqueada (o singleplayer funciona). Para jogar online, permita todas as conexões nas configurações de sandbox da instância ou use o perfil Equilibrado.
launch-warning-library-pinned = { $library } não publica checksum; o hash foi registrado no primeiro download e será verificado daqui em diante.
launch-exit-ok = O jogo foi fechado normalmente.
launch-broker-rejected-scheme = O jogo pediu para abrir "{ $target }". Só links da web (http e https) podem ser abertos.
launch-broker-rejected-url = O jogo pediu para abrir um link inválido ou inseguro: { $target }
launch-broker-rejected-path = O jogo pediu para abrir "{ $path }", que está fora da pasta da instância ou não existe.
launch-exit-killed = O jogo foi interrompido.
launch-exit-crashed = O jogo travou (código { $code }). Um relatório de erro foi salvo.
launch-exit-early = O jogo fechou logo após iniciar (código { $code }). O sandbox ou o driver de vídeo pode estar bloqueando.
launch-exit-error = O jogo fechou com erro (código { $code }).

# Versões antigas: jar mods, Forge ≤ 1.5.2, arquivos do FML, pacotes Technic (launch-legacy-*)
launch-legacy-jar-mod-missing = O jar mod { $file } listado nesta instância não foi encontrado. Adicione-o novamente ou remova-o das configurações da instância.
launch-legacy-jar-mod-unsafe = O caminho do jar mod { $file } aponta para fora da pasta da instância e foi recusado.
launch-legacy-jar-mod-integrity = O jar mod { $file } foi modificado depois de adicionado (checksum diferente).
launch-legacy-invalid-archive = { $file } não é um arquivo zip/jar válido ou contém entradas inseguras.
launch-legacy-archive-too-large = { $file } é grande demais para ser aplicado como jar mod.
launch-legacy-forge-not-found = O Forge { $version } para o Minecraft { $game } não foi encontrado no repositório oficial do Forge. Escolha outra versão do Forge.
launch-legacy-modloader-required = O Forge { $version } para o Minecraft { $game } precisa do ModLoader, que não é distribuído pelo Forge. Adicione o zip do ModLoader como jar mod aplicado antes do loader, ou escolha o Forge 3.2.4 ou mais recente.
launch-legacy-fml-library-unavailable = Esta versão do Forge precisa do arquivo { $file }, que não está mais disponível em uma fonte verificada.
launch-legacy-technic-invalid = Este pacote Technic tem uma estrutura desconhecida ou danificada e não pode ser preparado.
launch-legacy-io = Não foi possível ler ou gravar { $path } ao preparar uma versão antiga.
launch-legacy-cancelled = A preparação da versão antiga foi cancelada.
launch-legacy-modloadermp-unavailable = Não existe uma versão arquivada do ModLoaderMP para o Minecraft { $game }.
launch-legacy-mmc-invalid = Este arquivo não é uma exportação de instância do MultiMC/Prism que o Hermes consiga ler.
launch-legacy-mmc-folder-invalid = Esta pasta não é uma instância do MultiMC/Prism que o Hermes consiga ler.
launch-legacy-mmc-no-instances = Nenhuma instância do MultiMC/Prism foi encontrada em { $path }. Escolha a pasta do launcher (a que tem prismlauncher.cfg ou multimc.cfg) ou a pasta de instâncias dele.
launch-legacy-jarmod-game-mismatch = { $file } foi feito para o Minecraft { $built }, mas esta instância usa a { $game }. Provavelmente vai travar; use a versão para a { $game }.
launch-legacy-jarmod-verified = { $file } corresponde à versão oficial arquivada do ModLoader para o Minecraft { $game }.
launch-legacy-jarmod-unknown-build = { $file } não é uma versão conhecida do ModLoader. Ele foi adicionado, mas só use arquivos de uma fonte confiável.
launch-legacy-jarmod-needs-modloader = { $file } precisa do ModLoader. Adicione também o zip do ModLoader para esta versão do Minecraft.
launch-legacy-jarmod-replaced = { $file } substituiu o ModLoader adicionado antes nesta instância.
launch-legacy-jarmod-flattened = As classes de { $file } estavam dentro da pasta "{ $folder }"; essa pasta foi removida para o mod ser aplicado corretamente.
launch-legacy-mmc-unsupported-component = O componente { $name } ({ $uid }) não é suportado pelo Hermes e foi ignorado.
launch-legacy-mmc-missing-jar-mod = O jar mod { $file } é listado pela instância, mas não está no arquivo; ele foi ignorado.
launch-legacy-mmc-order-guessed = Esta instância antiga do MultiMC não registra a ordem dos jar mods; eles são aplicados em ordem alfabética.
launch-legacy-mmc-custom-jar = A instância substituiu o jar do Minecraft; a substituição é aplicada como o primeiro jar mod.
launch-legacy-mmc-extra-loader = A instância lista mais de um mod loader; { $uid } foi ignorado.
launch-error-system-java-sandbox = O Java { $major } em { $path } não conseguiu iniciar dentro do sandbox. Copie-o para o Hermes para usá-lo no sandbox, ou deixe o Hermes gerenciar o Java desta instância.
launch-action-import-java = Copiar o Java { $major } para o Hermes
