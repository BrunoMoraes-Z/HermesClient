# hermes-app — pt-BR

app-title = Hermes Client

## Navigation
nav-library = Biblioteca
nav-discover = Descobrir
nav-skins = Skins
nav-settings = Configurações
topbar-search = Buscar ou executar comando…

## Common actions
action-play = Jogar
action-stop = Parar
action-cancel = Cancelar

## Units and time
hours-short = { $hours } h
duration-hours-minutes = { $hours } h { $minutes } min
time-never = Nunca jogado
time-today = Hoje
time-yesterday = Ontem
time-days-ago = { $count ->
    [one] há { $count } dia
   *[other] há { $count } dias
}
time-weeks-ago = { $count ->
    [one] há { $count } semana
   *[other] há { $count } semanas
}
time-months-ago = { $count ->
    [one] há { $count } mês
   *[other] há { $count } meses
}
time-years-ago = { $count ->
    [one] há { $count } ano
   *[other] há { $count } anos
}

## Library
library-subtitle = { $instances ->
    [one] { $instances } instância
   *[other] { $instances } instâncias
} em { $groups ->
    [one] { $groups } grupo
   *[other] { $groups } grupos
} · { $hours } h jogadas · { $size }
library-instance-count = { $count ->
    [one] { $count } instância
   *[other] { $count } instâncias
}
library-import = Importar
library-new-instance = Nova instância
library-filter-placeholder = Filtrar instâncias
library-filter-all = Todas
library-group-by = Agrupar:
library-group-category = Categoria
library-sort-by = Ordenar:
library-sort-last-played = Último jogo
library-no-results = Nenhuma instância corresponde ao filtro.

## Instance status
status-running = Em execução
status-update-available = v{ $version } disponível
status-installing = Instalando { $percent }%
status-alerts = { $count ->
    [one] { $count } alerta
   *[other] { $count } alertas
}
sandbox-ok = Sandbox ativo, o scanner não encontrou nada
sandbox-alert = O scanner encontrou arquivos suspeitos

## Sandbox profiles
sandbox-profile-strict = Estrito
sandbox-profile-balanced = Equilibrado
sandbox-profile-off = Desligado

## Instance page
instance-not-found = Instância não encontrada
instance-change-icon = Trocar ícone
instance-sandbox-chip = Sandbox: { $profile }
instance-stat-play-time = Tempo jogado
instance-stat-last-session = Última sessão
instance-stat-sessions = Sessões
instance-tab-content = Conteúdo
instance-tab-worlds = Mundos
instance-tab-servers = Servidores
instance-tab-controls = Controles
instance-tab-logs = Logs
instance-tab-settings = Configurações

## Content tab
content-kind-mods = Mods
content-kind-resource-packs = Resource packs
content-kind-shaders = Shaders
content-add-file = Adicionar arquivo
content-browse = Buscar conteúdo
content-filter-placeholder = { $count ->
    [one] Filtrar { $count } mod
   *[other] Filtrar { $count } mods
}
content-filter-all = Todos
content-filter-updates = Atualizações · { $count }
content-filter-disabled = Desabilitados · { $count }
content-filter-alerts = Alertas · { $count }
content-check-updates = Verificar atualizações
content-update-all = Atualizar tudo
content-col-active = Ativo
content-col-name = Nome
content-col-version = Versão
content-col-source = Origem
content-col-status = Status
content-source-local = Local
content-local-file = Arquivo local
content-status-verified = Hash verificado
content-status-update = Atualizar
content-status-disabled = Desabilitado
content-status-unverified = Não verificado
content-no-results = Nenhum mod corresponde ao filtro.
batch-selected = { $count ->
    [one] { $count } selecionado
   *[other] { $count } selecionados
}
batch-update = Atualizar
batch-disable = Desabilitar
batch-change-version = Trocar versão
batch-remove = Remover
batch-esc-hint = Esc para limpar

## Command palette and tasks
palette-placeholder = Buscar instâncias, telas e ações
palette-new-instance = Nova instância
palette-open-instance = Abrir { $name }
palette-change-theme = Tema: { $name }
palette-kind-screen = Tela
palette-kind-instance = Instância
palette-kind-action = Ação
palette-empty = Nada encontrado.
palette-footer = Enter para executar · Esc para fechar
tasks-title = Tarefas
tasks-done = Concluído

## New instance
new-instance-title = Nova instância
new-instance-body = O assistente de criação (versão, loader, perfil de sandbox) chega na próxima fase.

## Placeholders
under-construction-title = Em construção
under-construction-body = Esta tela faz parte do protótipo e será implementada nas próximas fases.

## Settings
settings-appearance = Aparência
settings-java = Java e memória
settings-sandbox = Sandbox padrão
settings-downloads = Downloads e armazenamento
settings-accounts = Contas e serviços
settings-shortcuts = Atalhos
settings-advanced = Avançado
settings-about = Sobre
appearance-subtitle = Temas são arquivos TOML em themes/ — você pode criar e compartilhar os seus.
appearance-accent = Cor de destaque
appearance-accent-desc = Substitui o destaque do tema atual.
appearance-accent-reset = Padrão do tema
appearance-language = Idioma
appearance-language-desc = Idioma da interface. "Sistema" segue o sistema operacional.
language-system = Sistema
appearance-follow-system = Seguir tema do sistema
appearance-follow-system-desc = Alterna entre Hermes e Claro conforme o sistema operacional.
appearance-density = Densidade
appearance-density-desc = Altura de linhas e espaçamentos em listas.
appearance-density-compact = Compacta
appearance-density-comfortable = Confortável
appearance-reduce-motion = Reduzir animações
appearance-reduce-motion-desc = Respeita a preferência de acessibilidade do sistema.

## Built-in theme names
theme-name-hermes = Hermes
theme-name-light = Claro
theme-name-dracula = Dracula
theme-name-onedark = One Dark Pro
theme-name-darcula = Darcula
theme-name-classic = Clássico

## Window caption buttons
window-minimize = Minimizar
window-maximize = Maximizar
window-restore = Restaurar
window-close = Fechar
