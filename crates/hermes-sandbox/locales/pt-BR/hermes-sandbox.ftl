# hermes-sandbox — pt-BR

sandbox-event-process-created = Processo do jogo iniciado (PID { $pid }).
sandbox-event-child-process-blocked = O jogo tentou iniciar outro programa e o sandbox bloqueou.
sandbox-event-process-exited = O processo { $pid } terminou.
sandbox-event-abnormal-exit = O processo { $pid } travou.
sandbox-event-memory-limit = O jogo atingiu o limite de memória da instância (PID { $pid }).
sandbox-event-all-exited = O jogo foi fechado.
sandbox-event-other = Evento do sandbox { $code } (PID { $pid }).

sandbox-error-invalid-plan = A configuração de lançamento é inválida: { $detail }
sandbox-error-unsupported = Este recurso do sandbox ainda não está disponível: { $detail }
sandbox-error-command-line-too-long = A linha de comando do jogo é longa demais ({ $length } caracteres).
sandbox-error-os = Uma chamada de sistema falhou ao preparar o sandbox ({ $operation }, { $code }).
sandbox-error-acl = Não foi possível dar ao sandbox acesso a { $path } ({ $code }).
sandbox-error-appcontainer = O jogo não conseguiu rodar dentro do contêiner isolado (etapa: { $stage }, código { $code }). Você pode tentar um nível de sandbox menos restrito para esta instância.
sandbox-error-io = Erro de entrada/saída no sandbox: { $detail }
