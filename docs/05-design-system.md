# Hermes Client — Design system

Fonte da verdade visual: `HermesClient.pen` (variáveis + componentes). Este documento descreve as regras para a
implementação em GPUI (crate `hermes-theme` + componentes em `hermes-app`).

## 1. Princípios

1. **Funcional antes de decorativo.** Sem gradientes, sombras ou ilustrações sem significado. Cor indica estado.
2. **Estado sempre visível.** Rodando, instalando, desatualizado, inseguro: cada estado tem ícone, cor e texto.
   Cor nunca é o único sinal.
3. **Contexto preservado.** Ações que levam a outra tela carregam o contexto, por exemplo "Buscar conteúdo" a
   partir de uma instância trava versão e loader no Descobrir.
4. **Ação destrutiva é reversível ou confirmada.** Remover mod vai para a lixeira da instância (desfazer por 10
   s). Desligar o sandbox exige confirmação explícita.
5. **Grades niveladas.** Todo item de grade (cards, tiles, temas) tem altura fixa definida no componente. Texto longo é truncado, nunca empurra a altura. Em GPUI, isso é altura explícita no elemento, não "hug content".
6. **Densidade de ferramenta.** Listas e tabelas compactas, com texto de 13 px como base, como num app de
   desktop e não numa landing page.

## 2. Tokens

Todos os componentes usam **apenas tokens**, nunca cores literais. Exceções: artes de instância e skins.

| Token | Uso | Hermes (padrão) |
|---|---|---|
| `bg` | Fundo da janela/conteúdo | `#0E1217` |
| `rail` | Barra de navegação lateral, console | `#0A0D11` |
| `surface` | Cards, tabelas, painéis | `#151A21` |
| `surface2` | Hover, botões secundários, chips | `#1B222B` |
| `surface3` | Selecionado em segmentos, trilhos | `#232B36` |
| `border` / `borderStrong` | Divisores / bordas de modal e foco suave | `#252D38` / `#334050` |
| `text` / `muted` / `subtle` | Texto primário / secundário / terciário | `#E5E9EF` / `#98A3B3` / `#677385` |
| `accent` / `accentHover` / `accentSoft` / `accentFg` | Ação primária, seleção | `#4F8CFF` / `#6A9EFF` / 12% / `#FFFFFF` |
| `success`/`warning`/`danger` (+ `Soft`) | Estados semânticos | `#3DBE7E` / `#E8A93A` / `#F0605D` |
| `overlay` | Scrim de modais | `#05070ACC` |

Temas: `hermes`, `light`, `dracula`, `onedark`, `darcula`, `classic`. Os valores de cada tema estão nas
variáveis do `.pen`. A cor de destaque escolhida pelo usuário sobrescreve `accent*` e o restante do tema
continua igual.

**Contraste:** `text` sobre `bg` e `surface` deve passar de 7:1, e `muted` de 4.5:1 (AA). `subtle` serve só
para metadados não essenciais e nunca para o único rótulo de um controle. Os temas importados passam por esse
mesmo validador ao carregar.

**Tipografia:** Inter (UI) e JetBrains Mono (versões, caminhos, logs, argumentos).

| Papel | Tamanho/peso |
|---|---|
| Título de página | 22–24 / 700, tracking −0.3 |
| Título de seção | 15 / 600 |
| Corpo / controles | 13 / 400–500 |
| Metadados | 12 / 400 |
| Rótulo de coluna/seção | 11 / 600, caixa alta, tracking +0.5 |

**Espaçamento:** escala de 4 px (4, 6, 8, 10, 12, 14, 16, 18, 20, 24, 28). Padding de página `24×28`.
**Raios:** 6 (controles pequenos), 8 (inputs/botões), 10–12 (cards/painéis), 14 (modais).

## 3. Formato de tema (TOML)

```toml
[meta]
name = "Dracula"
id = "dracula"
base = "dark"          # herda os valores que faltarem
schema = 1

[colors]
bg = "#282A36"
surface = "#2E303E"
accent = "#BD93F9"
# ... demais tokens
```

Temas do usuário ficam em `<dados>/themes/*.toml`, recarregados ao vivo. Se faltar um token, o valor vem de
`base`. Se o contraste for inválido, a UI avisa mas carrega o tema mesmo assim.

## 4. Componentes (no `.pen`)

| Componente | Variações / estados |
|---|---|
| `App/Shell` | Rail (Biblioteca, Descobrir, Skins; Configurações e conta embaixo), topbar com histórico, breadcrumb, busca/comandos (Ctrl K), pílula "em execução" com parar, botão de tarefas com badge. Conteúdo em slot |
| `Nav/Item` | Normal, hover (`surface2`), ativo (`accentSoft` + ícone `accent`) |
| `Instance/Card` | **Altura fixa (126 px)** em toda a grade, qualquer que seja o conteúdo. Nome em uma linha com reticências e tooltip com o nome completo. Status curto (`há 3 dias`, `v2.14 disponível`) mais selo de tempo jogado. Estados: ocioso, em execução (botão vira parar), atualização, instalando (cancelar), alerta do scanner (escudo vermelho) |
| `Icon/Tile` | Altura fixa. Rótulo em até 2 linhas com reticências, alinhado ao topo, para manter as linhas da grade niveladas |
| `Instance/Header` | Arte, título, chips (MC, loader, Java, sandbox), botão Jogar com menu (offline, servidor, abrir pasta), abas |
| Botões | Primário, secundário, fantasma, ícone; altura 34 (30 em barras densas) |
| Inputs | Texto, select, numérico com unidade, busca com atalho |
| Segmentado, Toggle, Checkbox, Radio card | Usados em seleção de loader, GC, perfis de sandbox, temas |
| Tabela | Cabeçalho em caixa alta, linhas de 48–52 px, seleção com `accentSoft`, barra de lote flutuante |
| Keycap | Normal, capturando (`accent`), conflito (`warning`) |
| Banner | Info, sucesso, aviso, perigo, sempre com ação quando houver uma |
| Toast/Tarefa | Progresso, pausado, erro com ação, concluído |

## 5. Padrões de interação

- **Paleta de comandos (Ctrl K):** busca instâncias, mods instalados, telas e ações ("Jogar Cobblemon", "Abrir
  pasta de logs", "Mudar tema"). É o atalho principal para usuários avançados.
- **Menu de contexto** em cards e linhas: Jogar, Jogar offline, Editar, Duplicar, Mover para grupo, Exportar,
  Abrir pasta, Excluir.
- **Arrastar e soltar:** jars/zip/mrpack na janela importa ou adiciona à instância aberta; cards entre grupos;
  servidores para reordenar.
- **Edição bloqueada durante o jogo:** com a instância rodando, mods, controles e servidores ficam somente
  leitura, com um banner explicando o motivo e a ação "Parar instância".
- **Herança de configurações:** cada seção mostra "Sobrescrever global". Desligada, a seção aparece com os
  valores herdados em leitura, sem esconder nada.
- **Validação antecipada:** argumentos JVM, nomes offline, endereços de servidor e caminhos de Java são validados
  ao digitar. Erros aparecem com linha e motivo.
- **Erros acionáveis:** toda falha diz o que aconteceu e o que fazer. Exemplo: mod bloqueado pelo CurseForge,
  com o botão "Baixar manualmente".
- **Vazio útil:** a biblioteca vazia oferece "Criar instância", "Importar" e "Explorar modpacks".

## 6. Atalhos de teclado

| Atalho | Ação |
|---|---|
| Ctrl K | Paleta de comandos |
| Ctrl N | Nova instância |
| Enter (card focado) | Jogar |
| Ctrl F | Filtrar a lista atual |
| Alt ← / Alt → | Voltar / avançar |
| Ctrl , | Configurações |
| Del | Remover seleção (com desfazer) |
| Esc | Fechar modal / limpar seleção / cancelar captura de tecla |

Todos os controles são alcançáveis por Tab, com anel de foco de 2 px `accent`. Reduzir animações segue o sistema
operacional.

## 7. Iconografia

Lucide (MIT) como biblioteca única. Ícone do app: "H" com asa (referência a Hermes), com gradiente azul
`#6AA2FF → #2F5FCB`. Logos de plataformas (Modrinth, CurseForge etc.) só aparecem nos arquivos oficiais de cada
marca, seguindo as diretrizes delas. Nunca são redesenhados.
