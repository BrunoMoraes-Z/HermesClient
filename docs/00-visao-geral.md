# Hermes Client — Visão geral

> Status: **fase de prototipação e especificação**. Nenhum código de aplicação foi escrito ainda.
> Protótipo de interface: `HermesClient.pen` (OpenPen). PNGs exportados em `design/screens/`.

## 1. O que é

O Hermes Client é um launcher de Minecraft: Java Edition para desktop, escrito em **Rust** com UI em **GPUI**.
Ele segue a filosofia do Prism Launcher: "funcionar primeiro", com instâncias isoladas, grupos, modpacks de várias
plataformas e controle total de Java. O visual se inspira no app do Modrinth.

**Diferencial:** toda instância roda dentro de um **sandbox do sistema operacional**. Mods maliciosos (stealers de
cookies/tokens, droppers como o fractureiser) não enxergam nada fora da pasta da instância.

## 2. Escopo funcional (v1)

| Área | Funcionalidades |
|---|---|
| Biblioteca | Instâncias em grade/lista, grupos (categorias) recolhíveis, filtro por loader, ordenação, status (em execução, atualização disponível, instalando, alertas do scanner) |
| Criar instância | Nome, ícone, grupo, perfil de sandbox, versão do jogo (release/snapshot/beta/alpha/experimentais), loader (Nenhum/Fabric/Quilt/Forge/NeoForge) e versão do loader, Java automático |
| Importar | Arquivo `.zip`/`.mrpack`/CurseForge, Modrinth, CurseForge, Technic, FTB (atual e Legacy), instâncias de Prism/MultiMC |
| Descobrir | Busca de modpacks, mods, resource packs, shaders e data packs no Modrinth e CurseForge (Technic/FTB: modpacks). Quando aberta a partir de uma instância, versão e loader ficam travados |
| Conteúdo da instância | Mods/resource packs/shaders: ativar/desativar (`.disabled`), remover, atualizar, trocar versão, ações em lote, status de verificação por hash |
| Servidores | Editar `servers.dat` (NBT): adicionar, editar, remover, reordenar, ping de status, entrar direto (Quick Play / `--server`) |
| Controles | Remapear keybinds vanilla no `options.txt` (formato LWJGL2 pré‑17w43a e `key.keyboard.*` depois), detecção de conflitos. Keybinds de mods em modo BETA (somente leitura/preservação no início) |
| Java e memória | Detecção de JVMs, download gerenciado, Xms/Xmx com recomendação, presets de GC, CDS, argumentos com validação antes do lançamento, variáveis de ambiente, herança Global → Instância |
| Sandbox | Perfis Estrito/Equilibrado/Desligado, permissões por recurso (arquivos, rede, microfone, clipboard, links, processos filhos), pastas extras mapeadas, scanner antes de jogar, relatório de violações |
| Contas | Microsoft (navegador do sistema + PKCE, device code como alternativa), várias contas, conta offline |
| Skins | Preview 3D, modelo Clássico (4px) / Slim (3px), 2ª camada, biblioteca local de skins, troca de capa, upload por arquivo ou URL |
| Logs | Console ao vivo com níveis coloridos, eventos do sandbox no mesmo fluxo, histórico de sessões |
| Aparência | Temas Hermes (padrão), Claro, Dracula, One Dark Pro, Darcula, Clássico; cor de destaque; densidade; reduzir animações; temas em TOML |
| Tarefas | Painel único de downloads/instalações/scans com pausa, retry e erros acionáveis |

**Fora do escopo da v1:** Bedrock Edition, hospedagem de servidores, editor de mundos, publicação de modpacks.

## 3. Mapa de telas (protótipo)

| # | Frame no `.pen` | Propósito |
|---|---|---|
| — | `Logo/Mark`, `App icon 256` | Ícone do app (H com asa — Hermes, o mensageiro) |
| 01 | Biblioteca | Tela inicial |
| 02 | Nova instância | Modal de criação; a barra lateral também leva aos fluxos de importação |
| 03 | Instância · Conteúdo | Tabela de mods + barra de ações em lote |
| 04 | Instância · Servidores | Lista + editor lateral, política de rede do sandbox visível |
| 05 | Instância · Controles | Keybinds por categoria, captura de tecla, conflito |
| 06 | Instância · Configurações · Java | Instalações, memória, GC, argumentos com validação |
| 07 | Instância · Configurações · Sandbox | Perfil, permissões, pastas extras, scanner |
| 08 | Descobrir · Mods | Busca com contexto da instância |
| 09 | Contas e Skins | Contas, preview 3D, biblioteca de skins, capas |
| 10 | Configurações · Aparência | Temas e preferências visuais |
| 11 | Instância · Logs | Console com eventos de sandbox |
| 12 | Login Microsoft | Fluxo de autenticação em etapas + device code |
| 13 | Tema · Claro / Dracula / One Dark Pro | Mesma Biblioteca nos outros temas (prova dos tokens) |
| 14 | Painel de tarefas | Popover do botão de downloads |
| 15 | Ícone da instância | Seletor: ícones de modpacks (salvos ao instalar), padrões, do usuário e file picker |

Regra adotada: **nenhum menu sem função**. Cada item de navegação, aba e botão do protótipo corresponde a uma
funcionalidade da tabela acima.

## 4. Documentos

| Arquivo | Conteúdo |
|---|---|
| `01-arquitetura.md` | Workspace Cargo, GPUI + tokio, jobs, layout em disco, pipeline de lançamento, downloads, persistência, testes, empacotamento |
| `02-sandbox.md` | Modelo de ameaça, AppContainer/Job Objects (Windows), bubblewrap/Landlock (Linux), macOS, broker, rede, scanner |
| `03-integracoes.md` | Microsoft/Xbox/Minecraft auth, skins/capas, piston-meta, loaders, Modrinth, CurseForge, Technic, FTB |
| `04-java-e-instancias.md` | Detecção e seleção de Java, memória/GC, servidores (`servers.dat`), keybinds (`options.txt`), conteúdo |
| `05-design-system.md` | Tokens, temas, componentes, padrões de interação, acessibilidade, atalhos |

## 5. Decisões críticas em aberto (consolidado)

1. **Client ID da Microsoft:** apps novos precisam de aprovação da Mojang (`aka.ms/mce-reviewappid`). Sem ela, o
   login falha com 403. **Pedir já**, porque está no caminho crítico.
2. **Chave da API do CurseForge:** é por aplicação, precisa de pedido próprio e não pode ir para o repositório.
3. **Versão do GPUI:** o crates.io está defasado. Fixar uma revisão git do Zed ou o snapshot do GPUI Kit.
4. **Metadados de loaders (Forge/NeoForge):** usar as APIs upstream e rodar o instalador em modo headless dentro
   do sandbox, ou reutilizar o meta do Prism (precisa de autorização).
5. **FTB:** só importação até haver autorização formal para download direto.
6. **Conta offline:** exigir ao menos uma conta Microsoft que possua o jogo (modelo do Prism). Recomendado.
7. **Sandbox no Windows:** AppContainer vs. LPAC e compatibilidade com drivers de GPU. Validar com protótipo
   técnico antes de fechar a arquitetura (ver `02-sandbox.md`).
