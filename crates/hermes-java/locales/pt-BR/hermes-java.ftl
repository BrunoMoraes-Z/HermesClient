## hermes-java — pt-BR

## Erros
java-error-timeout = O Java em { $path } não respondeu em { $secs } segundos.
java-error-not-runnable = Não foi possível executar o Java em { $path }.
java-error-network = Não foi possível baixar o runtime Java. Verifique a conexão e tente de novo.
java-error-bad-package = O pacote Java baixado é inválido ou inseguro e foi descartado.
java-error-no-runtime = Não há runtime Java { $major } disponível para este sistema ({ $platform }).
java-error-cancelled = A instalação do Java foi cancelada.
java-error-io = Não foi possível ler ou gravar os arquivos do runtime Java.

## Fontes de detecção
java-source-managed = Gerenciado pelo Hermes
java-source-registry = Registro do Windows
java-source-java-home = JAVA_HOME
java-source-common = Pasta do sistema
java-source-user = Pasta do usuário
java-source-path = PATH

## Compatibilidade
java-incompatible-arch = Este Java é { $java_arch }, incompatível com este sistema ({ $os_arch }).
java-incompatible-major = Esta instância precisa do Java { $required }, mas o Java selecionado é o { $actual }. O jogo não vai iniciar.
java-legacy-forge-needs-8 = O Forge para Minecraft 1.12.2 ou anterior só funciona com Java 8. O Java selecionado é o { $actual }.
java-newer-than-legacy = Esta versão do jogo foi feita para o Java 8. O Java { $actual } pode funcionar, mas não é suportado.
java-newer-than-required = Esta instância usa Java { $required }. O Java { $actual } geralmente funciona, mas alguns mods podem falhar.
java-emulated-arch = O Java { $major } ({ $java_arch }) roda emulado neste sistema e terá desempenho pior.
java-32-bit = O Java { $major } é de 32 bits: a memória máxima fica limitada a cerca de 1,4 GB.
java-none-compatible = Nenhum Java { $required } compatível foi encontrado. Baixe o Java { $required } gerenciado pelo Hermes com um clique.

## Memória
java-memory-max-too-low = A memória máxima precisa ser de pelo menos { $min_mb } MB.
java-memory-min-above-max = A memória mínima não pode ser maior que a máxima.
java-memory-above-system-ram = A memória máxima ({ $max_mb } MB) é maior que a RAM do sistema ({ $ram_mb } MB).
java-memory-little-ram-left = A memória máxima ({ $max_mb } MB) deixa pouca RAM livre para o sistema. Recomendado: até { $recommended_mb } MB.
java-memory-32-bit-limit = Este Java é de 32 bits e não consegue usar mais que cerca de { $limit_mb } MB. Use um Java de 64 bits.
java-memory-very-large-heap = Mais de 12 GB raramente ajuda; com heaps grandes, prefira o ZGC.

## Coletor de lixo
java-gc-not-hotspot = Esta JVM não é HotSpot (ex.: OpenJ9): os presets de GC não se aplicam e foram ignorados.
java-gc-zgc-non-generational = O ZGC geracional exige Java 21 ou mais novo; o Java { $major } usará o ZGC não geracional.
java-gc-zgc-unavailable = O Java { $major } não tem ZGC estável; usando G1.
java-gc-shenandoah-unavailable = O Java { $major } não tem Shenandoah; usando G1.
java-gc-shenandoah-oracle = O Oracle JDK não inclui o Shenandoah; a validação de flags vai confirmar o suporte.
java-gc-large-heap-prefer-zgc = Com mais de 12 GB de heap, o ZGC geracional costuma ter pausas menores que o G1.

## Validação de flags da JVM
java-flag-not-an-option = "{ $flag }" não é uma opção da JVM: opções precisam começar com "-".
java-flag-unrecognized = Este Java não reconhece { $flag }.
java-flag-needs-unlock-experimental = { $flag } é experimental e precisa de -XX:+UnlockExperimentalVMOptions antes dela.
java-flag-needs-unlock-diagnostic = { $flag } é uma opção de diagnóstico e precisa de -XX:+UnlockDiagnosticVMOptions antes dela.
java-flag-invalid-value = Valor inválido em { $flag }.
java-flag-invalid-max-heap = Tamanho máximo de heap inválido: { $flag }.
java-flag-invalid-initial-heap = Tamanho inicial de heap inválido: { $flag }.
java-flag-initial-heap-above-max = A memória inicial (-Xms) é maior que a máxima (-Xmx).
java-flag-multiple-collectors = Mais de um coletor de lixo selecionado ({ $flag }).
java-flag-not-supported = Esta distribuição do Java não suporta { $flag }.
java-flag-removed = { $flag } foi removida neste Java e é ignorada; pode ser apagada.
java-flag-deprecated = { $flag } está depreciada neste Java; ainda funciona, mas deve ser removida.
java-flag-jvm-failed = A JVM não iniciou com estes argumentos: { $line }

## Argumentos sanitizados (removidos de modpacks)
java-arg-removed-runs-commands = { $arg } foi removido: executa comandos do sistema quando a JVM falha.
java-arg-removed-loads-agent = { $arg } foi removido: carrega um agente que pode executar código arbitrário.
java-arg-removed-boot-classes = { $arg } foi removido: substitui classes centrais do Java.
java-arg-removed-internal-paths = { $arg } foi removido: altera caminhos internos do Java.
java-arg-removed-flags-file = { $arg } foi removido: lê flags adicionais de um arquivo, escondendo-as da validação.
java-arg-removed-hides-errors = { $arg } foi removido: esconde erros de flags inválidas.
java-arg-removed-classpath = { $arg } foi removido: o classpath é definido pelo launcher.
java-arg-removed-native-path = { $arg } foi removido: carrega bibliotecas nativas de fora da pasta da instância.

## Conflitos de argumentos
java-conflict-memory-flags = Use o campo Memória em vez de { $args } nos argumentos.
java-conflict-multiple-collectors = Mais de um coletor de lixo selecionado: { $args }.
java-conflict-collector-with-preset = Os argumentos escolhem um coletor de lixo ({ $args }) e o preset também. Use o preset "Personalizado".

## Importar para os runtimes gerenciados
java-import-action = Copiar para o Hermes
java-import-offer = Copiar o Java { $major } de { $path } para a pasta de dados do Hermes (cerca de { $size_mb } MB)? A cópia roda dentro do sandbox; a instalação original não é alterada.
java-import-done = O Java { $major } foi copiado para o Hermes e agora pode rodar dentro do sandbox.
java-import-damaged = O Java copiado está danificado ({ $count } arquivos ausentes ou modificados). Copie-o novamente.
