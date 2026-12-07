# Hermes Client — Documento de Arquitetura

| Campo | Valor |
|---|---|
| Documento | 01-arquitetura |
| Status | Rascunho para revisão (fase de documentação, sem código de aplicação) |
| Data | 2026-12-07 |
| Escopo | Arquitetura geral, workspace Cargo, modelo de UI (GPUI), runtime async, layout em disco, pipeline de lançamento, downloads, persistência, observabilidade, qualidade, empacotamento |
| Fora de escopo | Detalhes do sandbox de segurança (documento próprio), design visual detalhado, especificação completa das APIs de plataformas de modpack |

> Convenção: itens marcados **[a confirmar]** são pontos em que a informação não foi verificada em fonte primária ou depende de decisão/negociação externa. Endpoints e APIs citados sem essa marca foram verificados em dezembro de 2026 (código-fonte do GPUI em `zed-industries/zed@main`, crates.io e respostas reais dos servidores de metadados).

---

## Sumário

1. [Visão de alto nível e princípios](#1-visão-de-alto-nível-e-princípios)
2. [Workspace Cargo e crates](#2-workspace-cargo-e-crates)
3. [Modelo de UI com GPUI](#3-modelo-de-ui-com-gpui)
4. [Runtime assíncrono: tokio e executores do GPUI](#4-runtime-assíncrono-tokio-e-executores-do-gpui)
5. [Layout de dados em disco](#5-layout-de-dados-em-disco)
6. [Pipeline de lançamento](#6-pipeline-de-lançamento)
7. [Downloads](#7-downloads)
8. [Persistência de configurações e segredos](#8-persistência-de-configurações-e-segredos)
9. [Observabilidade, erros, testes, CI, empacotamento e atualização](#9-observabilidade-erros-testes-ci-empacotamento-e-atualização)
10. [Riscos e decisões em aberto](#10-riscos-e-decisões-em-aberto)
11. [Referências](#11-referências)

---

## 1. Visão de alto nível e princípios

O Hermes Client é um launcher de Minecraft: Java Edition para desktop (Windows, Linux, macOS), escrito em Rust, com interface em GPUI. Funcionalmente segue o Prism Launcher (instâncias isoladas, grupos, modpacks de Modrinth/CurseForge/Technic/FTB, mods avulsos, todas as versões do jogo desde as alphas até a atual, loaders Fabric/Quilt/Forge/NeoForge, contas Microsoft e offline, skins/capas). O diferencial é que **todo processo do jogo roda dentro de um sandbox** definido por política por instância.

```mermaid
flowchart LR
    subgraph UI["Processo do launcher (hermes-app / GPUI)"]
        V[Views e Entities] --> JM[JobManager]
        JM --> SVC[Serviços de domínio<br/>core / launch / platforms / auth]
        SVC --> NET[hermes-net<br/>tokio + reqwest]
        SVC --> ST[hermes-store<br/>disco]
    end
    SVC -- LaunchPlan --> SB[hermes-sandbox]
    SB -- spawn confinado --> JVM[(JVM do Minecraft)]
    JVM -- stdout/stderr --> SB --> V
    NET <--> EXT[(piston-meta, resources,<br/>Modrinth, CurseForge, ...)]
```

### 1.1 Princípios

| Princípio | O que significa na prática |
|---|---|
| **Segurança por padrão** | Todo lançamento passa por `hermes-sandbox`; não existe caminho de código que execute a JVM "direto". Todo artefato baixado tem hash verificado antes de ser usado (SHA-1 dos manifests da Mojang, SHA-1/SHA-512 do Modrinth, SHA-1/fingerprint do CurseForge). Segredos nunca vão para arquivos de texto. Configuração de log4j corrigida é sempre aplicada. Arquivos de modpack são tratados como entrada não confiável (zip-slip, caminhos absolutos, symlinks, tamanho). |
| **Offline-first** | Metadados e artefatos ficam em cache local com validade explícita. Uma instância já instalada lança sem rede (com conta offline ou com token Microsoft ainda válido em cache). Falha de rede degrada para "usando cache de <data>", nunca para tela de erro bloqueante. |
| **UI nunca bloqueia** | Nenhuma operação de I/O, rede, hash, descompressão ou parse de JSON grande roda na thread principal. A UI só recebe eventos de progresso já agregados e com taxa limitada. |
| **Reprodutibilidade** | Uma instância é descrita de forma declarativa (`instance.toml`: versão do jogo, loader e versão exata, lista de componentes com hashes). Dado o mesmo `instance.toml` e um lockfile de conteúdo, o resultado em disco é idêntico. Metadados resolvidos são "fixados" (pinned) por hash, não por "latest". |
| **Fronteiras claras** | Crates de domínio não dependem de GPUI. A UI é um cliente dos serviços. Isso permite CLI/headless e testes sem janela. |
| **Sem telemetria remota por padrão** | Logs locais com `tracing`; envio de relatórios só com ação explícita do usuário. |

### 1.2 Não-objetivos (por ora)

- Suporte a Bedrock Edition.
- Hospedagem de servidores dedicados (pode vir depois; o pipeline de meta já suporta `downloads.server`).
- Sincronização em nuvem de instâncias.

---

## 2. Workspace Cargo e crates

### 2.1 Árvore proposta

```text
hermes-client/
├── Cargo.toml                 # [workspace], [workspace.dependencies], perfis
├── rust-toolchain.toml        # toolchain fixada (GPUI exige Rust recente)
├── deny.toml                  # cargo-deny: licenças, advisories, fontes
├── crates/
│   ├── hermes-app/            # binário GPUI: janelas, views, temas aplicados, JobManager de UI
│   ├── hermes-core/           # domínio: Instance, Group, Component, ModRef, erros de domínio
│   ├── hermes-meta/           # piston-meta, asset index, Fabric/Quilt/Forge/NeoForge meta, merge de perfis
│   ├── hermes-launch/         # pipeline: resolve → baixa → verifica → monta LaunchPlan
│   ├── hermes-platforms/      # Modrinth, CurseForge, Technic, FTB (atual e legacy); import/export de packs
│   ├── hermes-auth/           # Microsoft (device code/OAuth), Xbox Live, XSTS, Minecraft Services, offline, skins
│   ├── hermes-java/           # descoberta, validação e instalação de runtimes Java
│   ├── hermes-sandbox/        # executa LaunchPlan sob política (documento próprio)
│   ├── hermes-net/            # cliente HTTP, cache HTTP, downloader com hash/retomada/mirrors
│   ├── hermes-store/          # caminhos por SO, TOML/JSON, migrações, escrita atômica, keyring, CAS
│   ├── hermes-theme/          # modelo de tema, temas embutidos, carregamento de temas do usuário
│   └── hermes-testkit/        # (dev) fixtures de manifests, servidor HTTP fake, helpers
├── fixtures/                  # JSONs reais de versão/asset index/loader (versionados)
└── xtask/                     # automação: empacotamento, atualização de fixtures, release
```

Todas as dependências externas são declaradas em `[workspace.dependencies]` para garantir versão única.

### 2.2 Responsabilidades e fronteiras

| Crate | Responsabilidade | Depende de | **Não** pode depender de |
|---|---|---|---|
| `hermes-core` | Tipos de domínio puros (`InstanceId`, `InstanceConfig`, `GameVersion`, `LoaderKind`, `Group`, `ContentItem`), traits de serviços (`ProgressSink`, `Clock`), erros de domínio. Sem I/O. | `serde`, `thiserror`, `semver`, `uuid`, `time` | qualquer crate com I/O, GPUI, tokio |
| `hermes-store` | Resolução de diretórios por SO, leitura/escrita atômica de TOML/JSON, migrações de schema, store de conteúdo endereçado por hash (CAS), acesso ao keyring. | `hermes-core`, `directories`, `toml`, `serde_json`, `keyring` | GPUI, `hermes-net` |
| `hermes-net` | `HttpClient` (reqwest), cache HTTP (ETag/Last-Modified), `Downloader` com paralelismo limitado, retomada, verificação de hash, mirrors, rate limit por host. | `hermes-core`, `hermes-store`, `tokio`, `reqwest`, `sha1`, `sha2` | GPUI |
| `hermes-meta` | Tipos serde do version manifest v2, version JSON, asset index, perfis de loaders; merge de `inheritsFrom`; avaliação de regras; cache de meta. | `hermes-core`, `hermes-net`, `hermes-store` | GPUI, `hermes-launch` |
| `hermes-java` | Detectar JVMs instaladas, ler `release`/`java -version`, instalar runtimes (Mojang/Adoptium), escolher runtime para `javaVersion.majorVersion`. | `hermes-core`, `hermes-net`, `hermes-store` | GPUI |
| `hermes-auth` | Fluxos de login Microsoft, renovação de tokens, perfis offline, API de skins/capas. Guarda tokens via `hermes-store` (keyring). | `hermes-core`, `hermes-net`, `hermes-store` | GPUI |
| `hermes-platforms` | Clientes de Modrinth, CurseForge, Technic, FTB; parse/escrita de `.mrpack`, `manifest.json` (CurseForge), packs Technic/FTB; resolução de dependências de mods. | `hermes-core`, `hermes-net`, `hermes-store`, `hermes-meta` | GPUI, `hermes-launch` |
| `hermes-launch` | Orquestra o pipeline (seção 6) e produz um `LaunchPlan`; entrega ao sandbox; faz o parse do log. | `hermes-core`, `hermes-meta`, `hermes-net`, `hermes-store`, `hermes-java`, `hermes-auth`, `hermes-sandbox` | GPUI |
| `hermes-sandbox` | Recebe `LaunchPlan` + `SandboxPolicy`, cria o processo confinado, expõe streams de saída e controle (kill). | `hermes-core` (+ crates de SO) | GPUI, rede |
| `hermes-theme` | Modelo de tokens de tema (cores semânticas, raios, fontes), temas embutidos (Escuro padrão, Claro, Dracula, One Dark Pro, JetBrains Darcula…), carregamento/validação de JSON de tema. | `serde`, `palette`/cores | GPUI (o mapeamento para GPUI fica em `hermes-app`) **[decisão: ver 10.2]** |
| `hermes-app` | Binário. Bootstrap do GPUI, runtime tokio, views/entities, `JobManager`, aplicação do tema no `gpui-component`. | todos acima, `gpui`, `gpui-component` | — |

### 2.3 Diagrama de dependências

```mermaid
graph TD
    app[hermes-app<br/>GPUI]
    launch[hermes-launch]
    platforms[hermes-platforms]
    auth[hermes-auth]
    java[hermes-java]
    meta[hermes-meta]
    sandbox[hermes-sandbox]
    net[hermes-net]
    store[hermes-store]
    theme[hermes-theme]
    core[hermes-core]

    app --> launch
    app --> platforms
    app --> auth
    app --> java
    app --> theme
    app --> store
    launch --> meta
    launch --> java
    launch --> auth
    launch --> sandbox
    launch --> net
    launch --> store
    platforms --> meta
    platforms --> net
    platforms --> store
    auth --> net
    auth --> store
    java --> net
    java --> store
    meta --> net
    meta --> store
    net --> store
    sandbox --> core
    store --> core
    net --> core
    meta --> core
    java --> core
    auth --> core
    platforms --> core
    launch --> core
```

Regras verificadas em CI (via `cargo-deny` `[bans]` ou um teste em `xtask` que lê `cargo metadata`):

1. Apenas `hermes-app` depende de `gpui`/`gpui-component`.
2. `hermes-core` não depende de nenhum crate do workspace nem de tokio.
3. `hermes-sandbox` não depende de `hermes-net` (o sandbox não deve ter capacidade de rede própria).
4. Sem ciclos (garantido pelo Cargo, mas também sem "ciclos lógicos" via traits globais).

### 2.4 Interfaces de serviço (ilustrativo)

```rust
// hermes-core
pub trait ProgressSink: Send + Sync + 'static {
    fn stage(&self, stage: Stage);                 // "Resolvendo versão", "Baixando bibliotecas"...
    fn bytes(&self, done: u64, total: Option<u64>);
    fn items(&self, done: u32, total: u32);
    fn log(&self, level: LogLevel, msg: &str);   // LogLevel próprio: core não depende de tracing
}

// hermes-launch
pub struct LaunchRequest {
    pub instance: InstanceId,
    pub account: AccountRef,        // Microsoft ou Offline
    pub quick_play: Option<QuickPlay>,
    pub demo: bool,
}

pub trait Launcher {
    async fn prepare(&self, req: LaunchRequest, progress: Arc<dyn ProgressSink>,
                     cancel: CancellationToken) -> Result<LaunchPlan, LaunchError>;
    async fn run(&self, plan: LaunchPlan, policy: SandboxPolicy)
        -> Result<GameProcess, LaunchError>;
}
```

(`async fn` em trait é estável desde Rust 1.75; para objetos `dyn` será usado `async-trait` ou tipos concretos — detalhe de implementação.)

---

## 3. Modelo de UI com GPUI

### 3.1 Situação do GPUI e do gpui-component (verificado em 2026-12)

- **GPUI** vive em `zed-industries/zed/crates/gpui`. No crates.io a versão publicada é `gpui 0.2.2`; o `main` do Zed evolui rápido e mudou APIs de bootstrap (ex.: no `main`, a criação do `Application` passou para o crate `gpui_platform`, com `gpui_platform::application()`, enquanto `Application::with_platform(...)` fica no `gpui`). **Decisão:** fixar GPUI por **revisão git** (ou pela versão que o `gpui-component` fixar), nunca seguir `main` flutuante.
- **gpui-component** (Longbridge) hoje é publicado como parte do **GPUI Kit** (`gpui-kit` e `gpui-component` 0.13.0 no crates.io, repositório `longbridge/gpui-kit`). Licença Apache-2.0. Fornece Table e listas virtualizadas, Dock, formulários, inputs, menus, temas em JSON com schema, ícones Lucide. O próprio kit fixa um snapshot de GPUI compatível; **seguiremos o snapshot fixado pelo kit** para evitar conflito de versões. **[a confirmar: API exata de tema/registry do gpui-component 0.13 — ver 10.2]**

### 3.2 Conceitos do GPUI usados (APIs verificadas no código-fonte)

| Conceito | API | Uso no Hermes |
|---|---|---|
| Estado com identidade | `Entity<T>` criado com `cx.new(\|cx\| T { .. })`; leitura `entity.read(cx)`, escrita `entity.update(cx, \|t, cx\| ..)` | Modelos: `InstanceList`, `JobManager`, `AccountStore`, `InstanceConsole` |
| Handle fraco | `entity.downgrade() -> WeakEntity<T>`; `weak.update(cx, ..) -> Result<R>` (erro se a entidade foi liberada) | Tarefas async não mantêm views vivas |
| Re-render | `cx.notify()` em `Context<T>` | Após mudança de estado do modelo |
| Eventos | `impl EventEmitter<E> for T`, `cx.emit(e)`, `cx.subscribe(&entity, \|this, other, ev, cx\| ..) -> Subscription` | `JobEvent::Finished`, `InstanceEvent::Launched` |
| Observação | `cx.observe(&entity, \|this, other, cx\| ..) -> Subscription` | View de lista observa `InstanceList` |
| Estado global | `trait Global` (marcador); `cx.set_global(g)`, `cx.global::<G>()`, `cx.update_global`, `cx.observe_global::<G>(..)` | `GlobalServices`, `GlobalJobs`, `ActiveTheme` |
| Tarefa na thread de UI | `cx.spawn(async move \|this, cx\| ..)` em `Context<T>`: closure recebe `WeakEntity<T>` e `&mut AsyncApp`; retorna `Task<R>` | Loops que consomem progresso e atualizam a UI |
| Tarefa com janela | `cx.spawn_in(window, async move \|this, cx\| ..)` com `&mut AsyncWindowContext` | Diálogos, foco |
| Tarefa em background | `cx.background_spawn(fut)` (método do trait `AppContext`, exige `Send + 'static`) ou `cx.background_executor().spawn(fut)` | Hash, descompressão, parse de JSON grandes, varredura de diretórios |
| Timer | `cx.background_executor().timer(Duration) -> Task<()>` | Throttle de progresso, backoff de retry |
| Ciclo de vida de `Task` | `Task<R>` é um future; **soltar (drop) cancela**; `.detach()` deixa rodar; `detach_and_log_err(cx)` (trait `TaskExt`, para `Task<Result<..>>`) | Cancelamento de jobs; tarefas "fire and forget" com log |
| Executor de UI | `cx.foreground_executor()`; `AsyncApp::update(\|cx\| ..)` | Acesso ao `App` entre awaits |

Observações importantes, derivadas do código:

- O future passado a `cx.spawn` roda **na thread principal** (é despachado pelo `ForegroundExecutor`) e **não precisa ser `Send`**. Portanto não se deve fazer trabalho pesado dentro dele: apenas `await` de canais/tarefas e atualização de entidades.
- `BackgroundExecutor::spawn` exige `Send + 'static` e roda num pool do próprio GPUI (dispatcher da plataforma). Esse pool **não é um runtime tokio** (ver seção 4).
- Bootstrap (snapshot do crates.io 0.2.x): `Application::new().run(|cx: &mut App| { cx.open_window(WindowOptions { .. }, |window, cx| cx.new(|cx| RootView::new(window, cx))) ... })`. No `main` atual: `gpui_platform::application().run(..)`. Com GPUI Kit: `gpui_kit::application()`, `gpui_kit::init(cx)` e `gpui_kit::open_window(..)` (montando o `Root` do kit). **[a confirmar no snapshot fixado]**

### 3.3 Árvore de views e entidades

```mermaid
graph TD
    Root[Root do gpui-component] --> Shell[AppShell]
    Shell --> Sidebar[Sidebar: navegação, grupos, contas]
    Shell --> Router[ContentRouter]
    Shell --> TaskPanel[TaskPanel / indicador de tarefas]
    Router --> Library[LibraryView: grade/lista de instâncias por grupo]
    Router --> InstanceView[InstanceView: abas Conteúdo, Mundos, Logs, Config, Sandbox]
    Router --> Browse[BrowseView: busca Modrinth/CurseForge/...]
    Router --> NewInstance[NewInstanceWizard: versão, loader, versão do loader]
    Router --> Skins[SkinsView]
    Router --> Settings[SettingsView: Java, rede, tema, sandbox padrão]
    InstanceView --> Console[ConsoleView: log com cores por nível, virtualizado]

    subgraph Modelos [Entities de modelo]
        IL[InstanceList]
        JM[JobManager]
        AS[AccountStore]
        RS[RunningSessions]
        TH[ThemeState]
    end
    Library -. observe .-> IL
    TaskPanel -. observe .-> JM
    Console -. observe .-> RS
```

Separação: **Entities de modelo** (sem `Render`) guardam estado; **views** (`impl Render`) apenas leem modelos e despacham ações. Os modelos são criados na inicialização e registrados em um `Global`:

```rust
// hermes-app (ilustrativo)
pub struct AppModels {
    pub instances: Entity<InstanceList>,
    pub jobs: Entity<JobManager>,
    pub accounts: Entity<AccountStore>,
    pub sessions: Entity<RunningSessions>,
}
impl gpui::Global for AppModels {}

pub struct Services {                 // Arcs dos serviços de domínio (Send + Sync)
    pub tokio: tokio::runtime::Handle,
    pub launcher: Arc<dyn Launcher>,
    pub platforms: Arc<PlatformRegistry>,
    pub store: Arc<Store>,
    // ...
}
impl gpui::Global for Services {}
```

Ações de teclado/menu usam o sistema de `actions!`/key bindings do GPUI (ex.: `hermes::LaunchSelected`, `hermes::NewInstance`).

### 3.4 Sistema de Jobs (tarefas de longa duração)

Toda operação demorada (instalar instância, importar modpack, atualizar mods, baixar Java, lançar) é um **Job**.

```rust
// hermes-core (independente de GPUI)
pub struct JobId(u64);

pub enum JobKind { InstallInstance, ImportPack, UpdateContent, InstallJava, Launch, Refresh }

pub enum JobState {
    Queued,
    Running { stage: Stage, progress: Progress },   // Progress: fração + bytes + itens + ETA
    Retrying { attempt: u32, next_in: Duration, last_error: String },
    Succeeded,
    Failed { error: UserFacingError, retryable: bool },
    Cancelled,
}

pub struct JobSpec {
    pub kind: JobKind,
    pub title: String,                 // "Instalando 'Fabulously Optimized'"
    pub instance: Option<InstanceId>,  // para exclusão mútua por instância
    pub class: ResourceClass,          // Network | Disk | Cpu | Launch
    pub retry: RetryPolicy,            // max_attempts, backoff exponencial com jitter
}
```

**`JobManager`** (Entity no `hermes-app`):

- **Fila com prioridade e classes de recurso.** Limites configuráveis por classe (ex.: 2 jobs de rede pesados simultâneos; downloads individuais têm seu próprio semáforo no `hermes-net`). Jobs que tocam a mesma instância são serializados (lock por `InstanceId`).
- **Execução.** O corpo do job é um future `Send` que roda **no runtime tokio** (seção 4). O `JobManager` mantém, para cada job, um `Task<()>` criado com `cx.spawn` que (1) aguarda o resultado do lado tokio e (2) consome o canal de progresso.
- **Progresso.** O job recebe um `Arc<dyn ProgressSink>` implementado sobre `tokio::sync::watch` (último valor vence — ideal para barras de progresso) mais um `mpsc` limitado para eventos discretos (logs, mudança de estágio). O lado GPUI lê com **throttle (~20–30 Hz)** usando `background_executor().timer(..)` e só então chama `this.update(cx, |m, cx| { ...; cx.notify(); })`. Assim, 10.000 arquivos de asset não geram 10.000 re-renders.
- **Cancelamento.** Cada job tem um `tokio_util::sync::CancellationToken`. Cancelar = `token.cancel()`; o código de domínio checa o token entre etapas e usa `tokio::select!` em I/O. Como rede extra, soltar a `Task` do lado GPUI aborta a tarefa tokio (mesmo comportamento do `gpui_tokio::Tokio::spawn` do Zed). Downloads parciais permanecem como `.part` para retomada.
- **Retry.** Só para erros classificados como transitórios (`NetError::Timeout`, 5xx, 429 respeitando `Retry-After`, conexão resetada). Backoff exponencial com jitter (ex.: 1s, 2s, 4s… teto 60s). Erros de integridade (hash divergente após N tentativas e mirrors esgotados), 4xx e erros de política de sandbox **não** fazem retry automático; o usuário pode pedir "Tentar novamente".
- **Painel de tarefas.** Indicador compacto na barra lateral (n jobs ativos, progresso agregado) que expande para o `TaskPanel`: lista com título, estágio, barra, velocidade, ETA, botões Cancelar/Tentar novamente/Ver log; histórico dos últimos N jobs concluídos da sessão. Notificações (toast do gpui-component) para conclusão/falha quando o painel está fechado.

Fluxo típico:

```mermaid
sequenceDiagram
    participant V as View (GPUI, thread principal)
    participant JM as JobManager (Entity)
    participant T as Runtime tokio
    participant D as Domínio (hermes-launch/net)
    V->>JM: enqueue(JobSpec, corpo)
    JM->>T: handle.spawn(corpo(progress_tx, cancel))
    JM->>JM: cx.spawn(async move |this, cx| loop de progresso)
    T->>D: resolve / baixa / verifica
    D-->>T: progress_tx.send(...)  (watch)
    loop a cada ~40 ms
        JM->>JM: lê watch, this.update(cx, ..), cx.notify()
    end
    T-->>JM: JoinHandle -> Result
    JM->>V: cx.emit(JobEvent::Finished) / notify
```

### 3.5 Console da instância

- `RunningSessions` mantém um `InstanceConsole` por processo: buffer circular (ex.: 50.000 linhas, configurável) de `LogLine { ts, level, thread, logger, text }`.
- As linhas chegam do sandbox por canal; o parse (log4j XML ou texto, ver 6.10) roda no tokio; a UI recebe **lotes** de linhas.
- Renderização com lista virtualizada do gpui-component; cores por nível vêm do tema (`log.error`, `log.warn`, `log.info`, `log.debug`, `log.fatal`), com filtro por nível, busca, "seguir final", copiar e "enviar log" (upload para mclo.gs **apenas** com confirmação explícita **[a confirmar: escolha do serviço de paste]**).

### 3.6 Temas

`hermes-theme` define tokens semânticos (`background`, `surface`, `surface_raised`, `border`, `text`, `text_muted`, `accent`, `success`, `warning`, `danger`, `log.*`, raio, densidade). Temas embutidos: **Escuro (padrão, inspirado no app Modrinth)**, Claro, Dracula, One Dark Pro, JetBrains Darcula; temas do usuário em `themes/*.json` validados por JSON Schema. `hermes-app` traduz tokens para o tema do gpui-component e o guarda num `Global` observado com `cx.observe_global`, causando re-render ao trocar. A troca é instantânea, sem reinício.

---

## 4. Runtime assíncrono: tokio e executores do GPUI

### 4.1 O problema

- O GPUI tem executores próprios: `ForegroundExecutor` (thread principal, futures `!Send`) e `BackgroundExecutor` (pool do dispatcher da plataforma). **Nenhum dos dois fornece o reactor do tokio.**
- `reqwest` (e `hyper`, `tokio::fs`, `tokio::process`, `tokio::time`) exigem estar dentro de um runtime tokio; executá-los no `BackgroundExecutor` causa pânico do tipo "there is no reactor running".
- O ecossistema que precisamos (reqwest, `tokio-util`, `async-compression`, `keyring` assíncrono, processos com stdout assíncrono) é centrado em tokio.

### 4.2 Decisão

**Dois executores, papéis distintos:**

| Executor | Usado para |
|---|---|
| Runtime **tokio multi-thread** (criado no `main` de `hermes-app`, guardado como `Global`) | Toda rede, I/O de arquivos assíncrono, processos, timers do domínio, todo o corpo dos Jobs. Os crates de domínio só conhecem tokio. |
| `ForegroundExecutor` do GPUI (`cx.spawn`) | Orquestração de UI: aguardar resultados e aplicar em entidades. |
| `BackgroundExecutor` do GPUI (`cx.background_spawn`) | Trabalho CPU puro e curto disparado pela UI que não toca tokio (ex.: filtrar/ordenar uma lista grande, fuzzy search local). Opcional; em dúvida, usar tokio `spawn_blocking`. |

Ponte: o padrão é exatamente o do crate `gpui_tokio` do repositório do Zed (verificado: `gpui_tokio::init(cx)` cria um runtime multi-thread e o guarda num global; `Tokio::spawn(cx, fut) -> Task<Result<R, JoinError>>` envolve o `JoinHandle` numa `Task` do GPUI e **aborta a tarefa tokio quando a `Task` é solta**; `Tokio::handle(cx)` devolve o `Handle`). Esse crate **não está publicado no crates.io**; opções: dependência git fixada na mesma revisão do GPUI, ou reimplementar (≈100 linhas) em `hermes-app`. **Recomendação:** reimplementar uma ponte própria equivalente (`hermes_app::rt`) para não acoplar a um crate interno do Zed.

```rust
// hermes-app::rt (ilustrativo — semântica igual à de gpui_tokio)
pub struct Rt { runtime: tokio::runtime::Runtime }
impl gpui::Global for Rt {}

pub fn spawn<C: gpui::AppContext, F, R>(cx: &C, fut: F) -> gpui::Task<Result<R, JoinError>>
where F: Future<Output = R> + Send + 'static, R: Send + 'static;
// implementação: handle.spawn(fut); envolver o JoinHandle num future que chama abort() no Drop;
// entregar via cx.background_spawn(..) para obter um gpui::Task.
```

Uso numa view:

```rust
// dentro de impl InstanceView (Context<Self>)
let task = rt::spawn(cx, services.launcher.prepare(req, sink, cancel));
self.pending = Some(cx.spawn(async move |this, cx| {
    let result = task.await;                 // não bloqueia a UI
    this.update(cx, |view, cx| {             // WeakEntity::update -> Result
        view.apply(result);
        cx.notify();
    }).ok();
}));
// soltar self.pending (ex.: ao fechar a view) cancela a espera e aborta a tarefa tokio
```

### 4.3 Justificativa e alternativas descartadas

- *Somente executores do GPUI + cliente HTTP não-tokio* (ex.: `isahc`/`ureq` em threads): perderíamos o ecossistema tokio e streaming eficiente; `ureq` é bloqueante (consumiria threads por download).
- *Somente tokio, chamando a UI via canais sem `cx.spawn`*: o GPUI exige que mutações de entidades ocorram na thread principal com um `App`; a forma idiomática de voltar para ela é `cx.spawn`/`AsyncApp`.
- *`block_on` na thread principal*: proibido (trava a janela). Regra de lint: nenhum `block_on` em `hermes-app` fora de testes.
- Dimensionamento: tokio com `worker_threads = min(num_cpus, 8)`, `max_blocking_threads` padrão; hashing de arquivos grandes via `spawn_blocking` ou `rayon` dedicado (evitar segurar workers do tokio).

---

## 5. Layout de dados em disco

### 5.1 Diretório raiz por SO

Resolvido com o crate `directories` (`ProjectDirs::from("", "", "HermesClient")` **[a confirmar qualificador/organização definitivos]**):

| SO | Dados (`data_dir`) | Config | Cache |
|---|---|---|---|
| Windows | `%APPDATA%\HermesClient\` (Roaming) **ou** `%LOCALAPPDATA%` — ver nota | mesmo diretório | `%LOCALAPPDATA%\HermesClient\cache` |
| Linux | `$XDG_DATA_HOME/hermesclient` (padrão `~/.local/share/hermesclient`) | `$XDG_CONFIG_HOME/hermesclient` | `$XDG_CACHE_HOME/hermesclient` |
| macOS | `~/Library/Application Support/HermesClient` | mesmo | `~/Library/Caches/HermesClient` |

Nota Windows: instâncias e bibliotecas podem somar dezenas de GB; perfis Roaming em domínios corporativos sincronizam `%APPDATA%`. **Recomendação:** dados pesados em `%LOCALAPPDATA%\HermesClient`, configuração leve em `%APPDATA%`. Modo portátil: se existir `portable.txt` ao lado do executável, tudo fica relativo a ele. O usuário pode mover a raiz de dados nas configurações (com job de migração).

### 5.2 Estrutura

```text
<data>/
├── config.toml                  # configuração global (schema_version)
├── accounts.json                # metadados de contas (sem tokens!)
├── groups.toml                  # grupos/categorias e ordem
├── instances/
│   └── <instance-id>/           # id = slug estável + sufixo curto (ex.: "fabulously-optimized-7f3k")
│       ├── instance.toml        # descrição declarativa da instância
│       ├── hermes.lock          # lockfile de conteúdo (hashes resolvidos)
│       ├── icon.png             # ícone próprio (opcional)
│       ├── sandbox.toml         # política de sandbox da instância (ver doc. do sandbox)
│       ├── natives/             # extraídos por lançamento (descartáveis)
│       ├── logs/                # logs do launcher para esta instância (latest-launch.log)
│       └── .minecraft/          # gameDir: mods/, config/, saves/, resourcepacks/, shaderpacks/, options.txt...
├── meta/                        # cache de metadados (version_manifest_v2.json, version JSONs, loaders), por fonte
│   ├── mojang/
│   ├── fabric/  quilt/  forge/  neoforge/
│   └── index.json               # timestamps/ETags
├── libraries/                   # layout Maven: group/artifact/version/artifact-version[-classifier].jar
├── assets/
│   ├── indexes/<id>.json
│   ├── objects/<2 primeiros hex>/<sha1>
│   ├── virtual/legacy/...       # para asset index com "virtual": true
│   └── log_configs/client-1.12.xml ...
├── versions/<id>/<id>.jar       # client.jar por versão (e jars de loaders processados)
├── java/                        # runtimes gerenciados: <vendor>-<major>-<os>-<arch>/
├── store/                       # CAS para conteúdo de mods/packs: sha256/<2>/<hash>
├── cache/                       # cache HTTP (corpo + metadados), thumbnails, respostas de busca
├── themes/                      # temas do usuário
├── icons/                       # ícones customizados reutilizáveis
└── logs/                        # logs do launcher (rotacionados)
```

### 5.3 Compartilhamento e deduplicação

- `libraries/`, `assets/`, `versions/` e `java/` são **compartilhados** entre instâncias e somente-leitura para o jogo (o sandbox monta/permite leitura apenas).
- Conteúdo de instância (mods, resource packs, shaders) é armazenado no `store/` endereçado por hash e **materializado** em `.minecraft/mods/` por:
  1. *reflink* (copy-on-write) quando o FS suporta (APFS, Btrfs, XFS, ReFS) — crate `reflink-copy`;
  2. senão **hardlink** (mesmo volume; NTFS, ext4) — atenção: o jogo/mod que reescreve o arquivo in-place alteraria o original; por isso o sandbox monta `mods/` como somente-leitura quando possível **[a confirmar com o doc. do sandbox]**;
  3. senão cópia.
- Garbage collection do `store/` por contagem de referências reconstruída a partir dos `hermes.lock` (job manual "Liberar espaço" + automático opcional).

### 5.4 `instance.toml` (exemplo)

```toml
schema_version = 1

[instance]
id = "fabulously-optimized-7f3k"
name = "Fabulously Optimized"
group = "modpacks"                # id do grupo em groups.toml
icon = "icon.png"                 # ou "builtin:grass", ou "icons/<arquivo>"
created = 2026-12-07T15:20:00Z
last_played = 2026-12-07T18:02:11Z
total_play_seconds = 5231
notes = ""

[game]
version = "1.21.1"                # id do version_manifest_v2
version_sha1 = "…"                # sha1 do version JSON fixado (reprodutibilidade)

[loader]
kind = "fabric"                   # vanilla | fabric | quilt | forge | neoforge | legacy-forge
version = "0.16.10"

[java]
mode = "managed"                  # managed | auto | path
major = 21                        # derivado de javaVersion.majorVersion; override opcional
path = ""                         # usado se mode = "path"
min_memory_mb = 1024
max_memory_mb = 4096
extra_jvm_args = ["-XX:+UseZGC"]

[window]
width = 1280
height = 720
fullscreen = false

[launch]
pre_launch_command = ""           # executado DENTRO do sandbox; desativado por padrão
wrapper_command = ""              # ex.: gamemoderun (Linux); sujeito à política
env = {}

[source]                          # de onde a instância veio (para atualizações)
platform = "modrinth"             # modrinth | curseforge | technic | ftb | ftb-legacy | local
project_id = "1KVo5zza"
version_id = "…"

[sandbox]
profile = "default"               # referência a sandbox.toml / perfis globais
```

`hermes.lock` (gerado, não editado à mão) lista cada item de conteúdo: `path`, `sha1`, `sha512`/`sha256`, `size`, origem (`modrinth:<version_id>`, `curseforge:<project>/<file>`, `url`, `local`), `env` (client/server) e se está habilitado (arquivos desabilitados recebem sufixo `.disabled`, compatível com Prism).

### 5.5 Grupos/categorias e ícones

`groups.toml`:

```toml
schema_version = 1
[[group]]
id = "modpacks"
name = "Modpacks"
collapsed = false
order = 0
[[group]]
id = "legacy"
name = "Versões antigas"
order = 1
```

- Uma instância pertence a no máximo um grupo (modelo do Prism); "sem grupo" é implícito. Tags múltiplas ficam como decisão em aberto (10.2).
- Ícones: embutidos (SVG/PNG no binário via `AssetSource` do GPUI), por instância (`icon.png`) ou compartilhados (`icons/`). Ícones de modpacks baixados são redimensionados (crate `image`) para 128×128/256×256 e cacheados. Formatos aceitos: PNG, JPEG, WebP; SVG só para ícones embutidos (evitar parse de SVG não confiável).

---

## 6. Pipeline de lançamento

Visão geral (cada caixa é um `Stage` reportado ao `ProgressSink`):

```mermaid
flowchart TD
    A[1. Carregar instance.toml + lock] --> B[2. Resolver version JSON<br/>piston-meta]
    B --> C[3. Aplicar perfil do loader<br/>inheritsFrom / merge]
    C --> D[4. Avaliar regras<br/>SO, arquitetura, features]
    D --> E[5. Selecionar Java]
    E --> F[6. Planejar downloads:<br/>client.jar, libraries, natives,<br/>asset index + objects, log config]
    F --> G[7. Baixar e verificar SHA-1]
    G --> H[8. Natives: extrair]
    H --> I[9. Assets: legacy / virtual / resources]
    I --> J[10. Classpath]
    J --> K[11. Autenticação: token válido ou offline]
    K --> L[12. Substituição de argumentos]
    L --> M[13. LaunchPlan imutável]
    M --> N[14. hermes-sandbox: spawn confinado]
    N --> O[15. Captura e parse de logs]
```

### 6.1 Resolver o version JSON

- Manifesto: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (verificado; campos `latest.release`, `latest.snapshot`, `versions[]` com `id`, `type`, `url`, `time`, `releaseTime`, `sha1`, `complianceLevel`). Em 2026 os ids de release seguem o novo esquema por ano (ex.: `26.3`, snapshots `26.4-rc-2`), coexistindo com `1.x`, `b1.x`, `a1.x`, `rd-*` etc. **O launcher não deve inferir nada a partir do formato do id**; usar `type` (`release`, `snapshot`, `old_beta`, `old_alpha`) e `releaseTime` para ordenação.
- O version JSON é baixado de `versions[].url` e verificado contra `versions[].sha1`. Cache em `meta/mojang/versions/<id>.json`.
- Campos relevantes do version JSON (verificados em `26.3`, `1.20.1`, `1.12.2`, `1.6.4`, `b1.7.3`):
  - `id`, `type`, `mainClass`, `minimumLauncherVersion`, `releaseTime`, `complianceLevel` (ausente em versões antigas, ex.: 1.6.4);
  - `assetIndex { id, sha1, size, totalSize, url }` e `assets` (id do índice);
  - `downloads { client, server, client_mappings?, server_mappings?, windows_server? }` — `26.3` não traz `client_mappings` (jogo distribuído sem ofuscação **[a confirmar a política oficial]**);
  - `javaVersion { component, majorVersion }` — ex.: `jre-legacy`/8 (1.12.2, b1.7.3), `java-runtime-gamma`/17 (1.20.1), `java-runtime-epsilon`/25 (26.3). **Ausente em 1.6.4** → padrão Java 8;
  - `libraries[]` (6.3), `logging.client` (6.9);
  - argumentos: `minecraftArguments` (string, versões até 1.12.2 inclusive) **ou** `arguments { game[], jvm[] }` (a partir de 17w43a/1.13).

### 6.2 Herança `inheritsFrom` (loaders)

Perfis de loader são version JSONs parciais com `inheritsFrom` apontando para a versão base. Ex. verificado (Fabric): `GET https://meta.fabricmc.net/v2/versions/loader/1.20.1/0.16.10/profile/json` retorna `id: "fabric-loader-0.16.10-1.20.1"`, `inheritsFrom: "1.20.1"`, `mainClass: "net.fabricmc.loader.impl.launch.knot.KnotClient"`, `arguments.jvm` adicionais e `libraries` com `name` + `url` de repositório Maven (sem `downloads`).

Fontes por loader:

| Loader | Lista de versões | Perfil | Observações |
|---|---|---|---|
| Fabric | `https://meta.fabricmc.net/v2/versions/loader/<game>` | `.../loader/<game>/<loader>/profile/json` | Bibliotecas sem SHA-1 no perfil: obter `<artefato>.jar.sha1` do Maven ou fixar no lock após o 1º download |
| Quilt | `https://meta.quiltmc.org/v3/versions/loader/<game>` | `.../loader/<game>/<loader>/profile/json` **[a confirmar caminho do perfil]** | Igual ao Fabric |
| Forge (1.13+) | `https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json`, `promotions_slim.json` | Instalador (`install_profile.json` + `version.json` dentro do jar) | Exige executar **processors** do instalador (Java) para gerar o client patcheado — roda **dentro do sandbox** com rede desligada |
| Forge legado (≤1.12.2) | idem | `version.json` no instalador/universal; muito antigo (<1.6) = jar mod | Casos especiais; usar launchwrapper + tweakers |
| NeoForge | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` (verificado) | Instalador, mesmo modelo de processors do Forge moderno | 1.20.1 usa artefato `net.neoforged:forge` **[a confirmar]** |

Alternativa estratégica: consumir o meta pré-processado do Prism (`https://meta.prismlauncher.org/v1/`, verificado online), que já normaliza Forge/NeoForge/LWJGL e corrige natives para ARM. Ver decisão 10.2 (licença e acoplamento).

**Algoritmo de merge** (filho = loader, pai = vanilla; aplicado recursivamente, com detecção de ciclo e profundidade máxima):

1. `mainClass`, `type`, `assets`/`assetIndex`, `javaVersion`, `logging`: valor do filho se presente, senão do pai.
2. `minecraftArguments`: do filho **substitui** o do pai (Forge legado repete a string inteira com `--tweakClass`).
3. `arguments.game` e `arguments.jvm`: **concatenação** pai + filho.
4. `libraries`: filho primeiro, depois pai, **deduplicando por `group:artifact[:classifier]`** com precedência do filho (evita duas versões de ASM/Guava no classpath).
5. `downloads.client`: do pai, salvo se o filho fornecer jar próprio (Forge processado).

O resultado é um `ResolvedVersion` normalizado, serializado em `meta/resolved/<instance-id>.json` com hash das entradas — se nada mudou, o passo é pulado no próximo lançamento.

### 6.3 Regras de bibliotecas (SO/arquitetura/features)

Cada entrada em `libraries[]` e cada argumento condicional pode ter `rules: [{ action: "allow"|"disallow", os?: { name?, version?, arch? }, features?: {..} }]`.

- Semântica (igual à do launcher oficial): sem `rules` → permitido. Com regras: começa **negado**; percorre em ordem; cada regra que **casa** define o resultado para sua `action`; o último que casar vence.
- `os.name`: `windows`, `osx`, `linux`. `os.arch`: ex. `x86`; `os.version`: **regex** sobre a versão do SO (ex. visto em b1.7.3: `^10\\.5\\.\\d$` para `osx`).
- `features` (só em `arguments`): `is_demo_user`, `has_custom_resolution`, `has_quick_plays_support`, `is_quick_play_singleplayer`, `is_quick_play_multiplayer`, `is_quick_play_realms` (vistos em 26.3).
- Arquitetura: Mojang publica natives `natives-macos-arm64` etc. nas versões novas (ex.: `org.lwjgl:lwjgl-glfw:3.3.1:natives-macos-arm64` em 1.20.1), mas **versões antigas não têm natives ARM64** (macOS Apple Silicon, Linux aarch64, Windows on ARM). Estratégia: tabela de *overrides* de LWJGL por versão/arquitetura em `hermes-meta` (como o Prism faz no meta dele) **[a definir fonte — ver 10.2]**.

### 6.4 Natives (LWJGL 2 vs LWJGL 3)

Três formatos coexistem:

1. **Formato clássico (LWJGL 2 e LWJGL 3 até ~1.18):** a biblioteca tem `natives: { windows: "natives-windows", osx: "natives-osx", linux: "natives-linux" }` (com `${arch}` em alguns casos, ex. `natives-windows-${arch}` → `32`/`64`), o jar real está em `downloads.classifiers[<classificador>]` e há `extract: { exclude: ["META-INF/"] }`. Verificado em b1.7.3/1.12.2 (`org.lwjgl.lwjgl:lwjgl-platform:2.9.x`, `net.java.jinput:jinput-platform:2.0.5`).
2. **Formato novo (~1.19+):** cada native é uma entrada própria com classificador no `name` (ex.: `org.lwjgl:lwjgl-glfw:3.3.1:natives-windows`) e `rules` por SO/arch, em `downloads.artifact`. Entra no classpath; o LWJGL 3 extrai por conta própria para `-Dorg.lwjgl.system.SharedLibraryExtractPath=${natives_directory}`.
3. **26.x:** os argumentos JVM apontam subdiretórios (`${natives_directory}/java`, `/jna`, `/lwjgl`, `/netty`) — verificado em 26.3.

Procedimento: `natives/` por instância é **recriado a cada lançamento** (ou validado por hash de manifesto); jars do formato 1 são extraídos respeitando `extract.exclude`, **com proteção contra zip-slip**, ignorando entradas fora da raiz e symlinks. Para o formato 2, extração também é feita (melhora compatibilidade com sandbox, que pode negar escrita em `/tmp`), e os jars permanecem no classpath. Os subdiretórios exigidos pelos argumentos são criados antes do spawn.

### 6.5 Asset index (incluindo legacy/virtual/resources)

- Índice: `assetIndex.url` (SHA-1 em `assetIndex.sha1`) → `assets/indexes/<id>.json`, formato `{ "objects": { "<caminho lógico>": { "hash": "<sha1>", "size": N } }, "virtual"?: bool, "map_to_resources"?: bool }`.
- Objetos: `https://resources.download.minecraft.net/<hash[0..2]>/<hash>` → `assets/objects/<hash[0..2]>/<hash>`, verificação SHA-1 = nome do arquivo.
- Casos (verificados):

| Índice | Exemplo | Flag | Ação do launcher | `${game_assets}` / `${assets_root}` |
|---|---|---|---|---|
| `pre-1.6` | b1.7.3, alphas | `map_to_resources: true` | Copiar/linkar objetos para `<gameDir>/resources/<caminho lógico>` | `--assetsDir ${game_assets}` aponta para `resources` **[a confirmar destino exato vs. `assets/virtual/pre-1.6`; Prism usa `resources/` no gameDir]** |
| `legacy` | 1.6.x–1.7.2 | `virtual: true` | Materializar em `assets/virtual/legacy/<caminho lógico>` | `${game_assets}` = esse diretório virtual |
| moderno | 1.7.10 em diante (`1.7.10`, `1.12`, `5`, `34`…) | nenhuma | Usar `objects/` diretamente | `${assets_root}` = `assets/`, `${assets_index_name}` = id |

Para versões alpha/beta muito antigas, sons e skins vinham de servidores legados extintos; corrigir requer *proxies/patches* (ex.: agentes Java de "legacy fixes" usados pela comunidade) **[a confirmar abordagem e licença; fora do MVP]**.

### 6.6 Seleção de Java

- Requisito: `javaVersion.majorVersion` do `ResolvedVersion` (padrão 8 quando ausente). Loaders podem impor mínimo maior.
- Ordem: override da instância → runtime gerenciado compatível em `java/` → JVMs detectadas no sistema (validadas executando `java -XshowSettings:properties -version` **dentro de um sandbox restrito** ou lendo o arquivo `release` do JDK, preferível por não executar binário) → oferecer instalação.
- Instalação: runtimes da Mojang via `https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` (responde 200; componentes `jre-legacy`, `java-runtime-gamma`, `java-runtime-epsilon`…; manifest por arquivo com SHA-1) ou Adoptium (`https://api.adoptium.net/v3/...` **[a confirmar endpoint final]**). Para arquiteturas sem runtime Mojang (ex.: Linux aarch64), usar Adoptium/Azul.
- Detalhes em documento próprio de Java **[a escrever]**.

### 6.7 Verificação SHA-1 e integridade

- Tudo que tem SHA-1 no manifesto é verificado **ao baixar** e **revalidado antes do lançamento** de forma barata: compara `size` + mtime registrados num índice (`meta/verified.db` ou JSON); rehash completo apenas se divergir ou em "Verificar arquivos" manual.
- Hash divergente em arquivo existente → mover para quarentena (`cache/quarantine/`) e baixar de novo; nunca sobrescrever silenciosamente sem log.
- Bibliotecas de loaders sem hash publicado: TOFU (trust on first use) com hash fixado em `hermes.lock` e aviso na UI; preferir `.sha1`/`.sha256` do Maven quando existir.

### 6.8 Classpath

Ordem: bibliotecas resolvidas (já filtradas por regras e deduplicadas, na ordem do `ResolvedVersion`) seguidas do `client.jar` (`versions/<id>/<id>.jar`), exceto quando o loader exige o jar do jogo fora do classpath (Forge moderno com `-p`/module path, via argumentos do próprio perfil). Separador `;` no Windows, `:` nos demais (`${classpath_separator}`). Caminhos absolutos; em Windows, se a linha de comando exceder o limite (~32 767 caracteres), usar **argfile** `@<arquivo>` (suportado pela JVM a partir do Java 9; para Java 8, usar diretório de libs curto ou `-cp` via variável `CLASSPATH`) **[a confirmar estratégia para Java 8]**.

### 6.9 log4j: configuração e patch de segurança (Log4Shell, CVE-2021-44228)

- O version JSON traz `logging.client = { argument: "-Dlog4j.configurationFile=${path}", file: { id, sha1, size, url }, type: "log4j2-xml" }` (ex.: `client-1.12.xml` em 1.12.2 e 1.20.1; `client-1.21.2.xml` em 26.3). O arquivo é baixado para `assets/log_configs/`, verificado por SHA-1, e `${path}` é substituído.
- A Mojang atualizou esses arquivos nos manifests após o Log4Shell; ainda assim o Hermes aplica **defesa em profundidade**:
  - Versões 1.7–1.18 (log4j 2 vulnerável, `log4j-core` < 2.17.1 no classpath): sempre usar a config do manifesto atual **e** adicionar `-Dlog4j2.formatMsgNoLookups=true` (efetivo em log4j ≥ 2.10); para log4j < 2.10 (1.7–1.11), a config da Mojang remove os lookups em `%msg` (`%msg{nolookups}`) **[a confirmar mapeamento exato versão → arquivo]**.
  - Opcional (recomendado): substituir `org.apache.logging.log4j:log4j-core/api` por 2.17.1+ quando compatível (o Prism faz isso no meta) — decisão 10.2.
  - Versões < 1.7 não usam log4j 2.
- Além disso, o sandbox bloqueia por padrão conexões de saída para LDAP/RMI arbitrários (ver doc. do sandbox).

### 6.10 Substituição de argumentos

Formato antigo (`minecraftArguments`, até 1.12.2) — string única dividida por espaços. Ex. verificados:

- b1.7.3: `${auth_player_name} ${auth_session} --gameDir ${game_directory} --assetsDir ${game_assets}` (mainClass `net.minecraft.launchwrapper.Launch`)
- 1.6.4: `--username ${auth_player_name} --session ${auth_session} --version ${version_name} --gameDir ${game_directory} --assetsDir ${game_assets}`
- 1.12.2: `--username ${auth_player_name} --version ${version_name} --gameDir ${game_directory} --assetsDir ${assets_root} --assetIndex ${assets_index_name} --uuid ${auth_uuid} --accessToken ${auth_access_token} --userType ${user_type} --versionType ${version_type}`

No formato antigo **não há argumentos JVM no JSON**; o launcher fornece: `-Djava.library.path=${natives_directory}`, `-cp ${classpath}`, memória, `-Dminecraft.launcher.brand/version`, e no macOS `-XstartOnFirstThread` (LWJGL 3) — para LWJGL 2 não **[a confirmar]**.

Formato novo (`arguments.game[]`, `arguments.jvm[]`): cada item é string ou `{ rules, value: string | string[] }`. Avaliar regras (6.3) com o conjunto de *features* da sessão e então substituir.

Placeholders suportados (tabela canônica do `hermes-launch`):

| Placeholder | Valor |
|---|---|
| `${auth_player_name}` | nome do perfil |
| `${auth_uuid}` | UUID do perfil (sem hífens) |
| `${auth_access_token}` | token Minecraft (offline: valor inerte, ex. `0`) |
| `${auth_session}` | legado: `token:<access_token>:<uuid>` (offline: `-`) **[a confirmar formato offline]** |
| `${auth_xuid}`, `${clientid}` | XUID do Xbox e client id (vazios/inertes no offline) |
| `${user_type}` | `msa` (Microsoft) / `legacy` ou `mojang` (offline) **[a confirmar valor offline]** |
| `${user_properties}` | `{}` (versões ~1.7–1.12 com twitch) |
| `${version_name}` | id da versão resolvida |
| `${version_type}` | `type` do JSON ou nome do launcher |
| `${game_directory}` | `<instância>/.minecraft` |
| `${assets_root}`, `${assets_index_name}`, `${game_assets}` | ver 6.5 |
| `${natives_directory}` | `<instância>/natives` |
| `${library_directory}`, `${classpath}`, `${classpath_separator}` | ver 6.8 |
| `${launcher_name}`, `${launcher_version}` | `hermes-client`, versão |
| `${resolution_width}`, `${resolution_height}` | se `has_custom_resolution` |
| `${quickPlayPath}`, `${quickPlaySingleplayer}`, `${quickPlayMultiplayer}`, `${quickPlayRealms}` | Quick Play (1.20+) |
| `${path}` | config log4j (dentro de `logging.client.argument`) |

Placeholder desconhecido → mantido literalmente e *warning* no log (comportamento conservador). **Tokens nunca aparecem em logs**: o `LaunchPlan` marca argumentos sensíveis (`Secret<String>`) e o `Debug` os mascara.

### 6.11 `LaunchPlan` e handoff para o sandbox

```rust
pub struct LaunchPlan {
    pub instance: InstanceId,
    pub java: PathBuf,
    pub jvm_args: Vec<Arg>,           // Arg = Plain(String) | Secret(SecretString)
    pub main_class: String,
    pub game_args: Vec<Arg>,
    pub cwd: PathBuf,                 // gameDir
    pub env: BTreeMap<String, String>,// mínimo; sem herdar o ambiente inteiro
    pub fs: FsGrants,                 // derivado do layout (seção 5)
    pub network: NetworkIntent,       // ex.: Mojang/Microsoft + servidores do usuário (definido pela política)
    pub log_format: LogFormat,        // Log4jXml | PlainText
}

pub struct FsGrants {
    pub read_only: Vec<PathBuf>,      // java/, libraries/, assets/, versions/, natives/
    pub read_write: Vec<PathBuf>,     // <instância>/.minecraft
}
```

O `LaunchPlan` é **imutável e serializável** (para depuração: "Exportar comando de lançamento" com segredos mascarados). `hermes-sandbox` combina `LaunchPlan` + `SandboxPolicy` da instância e cria o processo; o launcher **não** abre arquivos ou sockets em nome do jogo.

### 6.12 Captura de logs

- stdout/stderr lidos assincronamente (pipes entregues pelo sandbox).
- Com a config log4j da Mojang, o console sai em **XML de eventos log4j** (`<log4j:Event logger=".." timestamp=".." level="INFO" thread=".."><log4j:Message><![CDATA[..]]></log4j:Message></log4j:Event>`), o que permite extrair nível de forma confiável. Parser incremental tolerante (eventos podem vir quebrados entre leituras; linhas não-XML de mods que escrevem direto em `System.out` viram `LogLine` com nível inferido por heurística: `[ERROR]`, `Exception`, `at ...`).
- Versões sem log4j (≤1.6): texto puro, heurística.
- Saída: (1) `ConsoleView` (cores por nível do tema), (2) arquivo `instances/<id>/logs/launch-<timestamp>.log` rotacionado, (3) detecção de crash: código de saída ≠ 0 + presença de `.minecraft/crash-reports/` novo → diálogo com resumo e ação "abrir relatório".
- Segredos: filtro de redação aplicado às linhas antes de exibir/gravar (token de acesso, se algum mod o imprimir).

---

## 7. Downloads

### 7.1 Modelo

```rust
pub struct DownloadRequest {
    pub urls: Vec<Url>,              // primário + mirrors, em ordem de preferência
    pub dest: PathBuf,
    pub expected: Option<Hash>,      // Sha1 | Sha256 | Sha512
    pub size: Option<u64>,
    pub priority: Priority,
}
pub trait Downloader {
    async fn fetch_all(&self, reqs: Vec<DownloadRequest>, progress: Arc<dyn ProgressSink>,
                       cancel: CancellationToken) -> Result<Report, NetError>;
}
```

### 7.2 Comportamento

- **Paralelismo limitado:** semáforo global (padrão 16, configurável) + limite por host (ex.: 8 para `resources.download.minecraft.net`, menor para APIs com rate limit como CurseForge/Modrinth). HTTP/2 multiplexa no mesmo host.
- **Arquivos pequenos (assets):** milhares de objetos de poucos KB — o gargalo é latência; pipeline de streaming, sem buffer de arquivo inteiro na memória.
- **Escrita segura:** baixar para `<dest>.part`, calcular hash *em streaming* durante o download, `fsync`, `rename` atômico para `dest`. Nunca deixar arquivo final parcialmente escrito.
- **Retomada:** se `.part` existe e o servidor anunciou `Accept-Ranges: bytes`, requisitar `Range: bytes=<n>-` com `If-Range: <ETag>`; se a resposta for 200 (não 206), recomeçar. O estado do hasher não sobrevive ao processo → ao retomar, re-hash do prefixo existente (barato em relação ao download). Arquivos < 1 MiB não usam retomada.
- **Verificação:** hash divergente → apagar `.part`, tentar próximo mirror; esgotados → erro de integridade (não retentável automaticamente).
- **Mirrors:** lista configurável por tipo (ex.: BMCLAPI para usuários na China **[a confirmar termos de uso]**). Hash do manifesto oficial é a fonte de verdade: mirror só serve bytes.
- **Retry transitório:** timeouts de conexão (10s) e de leitura ociosa (30s), 3 tentativas com backoff; `429` respeita `Retry-After`.
- **User-Agent identificável:** `HermesClient/<versão> (+<url do projeto>)` — exigido pelo Modrinth.
- **TLS:** `rustls` com certificados do sistema (`rustls-platform-verifier`) para respeitar proxies corporativos; suporte a proxy HTTP/SOCKS por configuração e variáveis de ambiente.

### 7.3 Cache HTTP

- Para respostas de **API/metadados** (manifest, perfis de loader, buscas): cache em `cache/http/` com metadados `{ url, etag, last_modified, fetched_at, max_age }`. Revalidação condicional com `If-None-Match`/`If-Modified-Since`; `304` reaproveita o corpo. Política respeitando `Cache-Control` (crate `http-cache-semantics` ou implementação simples) com TTL mínimo próprio (ex.: manifest 10 min) para operar offline.
- **Offline:** se a rede falhar, servir a última cópia com selo "desatualizado"; a UI mostra a data.
- Para **artefatos imutáveis endereçados por hash** (libraries, assets, mods com hash): sem cache HTTP — o próprio arquivo verificado no disco é o cache.

---

## 8. Persistência de configurações e segredos

### 8.1 Formatos

| Arquivo | Formato | Motivo |
|---|---|---|
| `config.toml`, `instance.toml`, `groups.toml`, `sandbox.toml` | TOML | Editável por humanos, comentários (preservados com `toml_edit` ao salvar pela UI) |
| `accounts.json`, `hermes.lock`, caches de meta, `resolved/*.json` | JSON | Gerado por máquina, formatos externos já em JSON |
| Índices grandes (busca local, hashes verificados) | SQLite (`rusqlite`) **ou** JSON **[decisão 10.2]** | Consultas e atualização incremental |

### 8.2 Escrita atômica e concorrência

- Escrever em `<arquivo>.tmp` no mesmo diretório → `fsync` → `rename` (no Windows, `ReplaceFileW`/`MoveFileEx` com `MOVEFILE_REPLACE_EXISTING`, via std `fs::rename`) → `fsync` do diretório (Unix).
- Lock de processo único: arquivo `<data>/.lock` (crate `fs4`/`fd-lock`); uma segunda instância do launcher envia a ação (ex.: abrir URL `hermes://`) à primeira via IPC local e encerra **[a confirmar mecanismo de IPC]**.
- Detecção de edição externa: `notify` observa `instances/` para refletir mudanças feitas pelo usuário no explorador.

### 8.3 Migrações versionadas

- Todo arquivo persistido tem `schema_version` (inteiro).
- `hermes-store` mantém uma cadeia `migrate_v1_to_v2`, `v2_to_v3`… operando em `toml::Value`/`serde_json::Value` (não nos structs atuais, que mudam).
- Antes de migrar: backup `instance.toml.bak-v1`. Migração é idempotente e testada com fixtures de cada versão histórica.
- Arquivo com `schema_version` **maior** que o suportado (downgrade do app) → abrir em somente-leitura e avisar; nunca reescrever.
- Importadores externos (instâncias do Prism/MultiMC `instance.cfg` + `mmc-pack.json`, perfis do launcher oficial, CurseForge app) são "migrações de fonte" separadas.

### 8.4 Segredos

- Tokens (refresh token Microsoft, token do Minecraft com expiração, chave de API CurseForge do usuário se houver) via crate **`keyring`**: Windows Credential Manager, macOS Keychain, Linux Secret Service (GNOME Keyring/KWallet) com fallback para keyutils.
- `accounts.json` guarda apenas: id interno, tipo, nome, UUID, URL de skin em cache, `keyring_ref`.
- **Limite do Windows Credential Manager**: o blob de credencial genérica é limitado (~2560 bytes, `CRED_MAX_CREDENTIAL_BLOB_SIZE = 5*512`); refresh tokens + tokens de acesso podem passar disso. Solução: guardar no keyring apenas uma **chave de 256 bits** e cifrar o pacote de tokens em `secrets/<conta>.bin` (XChaCha20-Poly1305) — ou dividir em várias entradas **[decisão 10.2]**.
- Linux sem Secret Service (headless, alguns WMs): oferecer arquivo cifrado com senha mestra ou "não lembrar login"; nunca texto plano silenciosamente.
- Segredos em memória com `secrecy::SecretString` (zeroize ao descartar; `Debug` mascarado).

---

## 9. Observabilidade, erros, testes, CI, empacotamento e atualização

### 9.1 Logging e telemetria

- `tracing` + `tracing-subscriber` com: saída em arquivo rotacionado (`tracing-appender`, diário, manter 7) em `<data>/logs/hermes.log`, e um *layer* que alimenta a página "Logs do launcher" na UI.
- Spans por Job (`job_id`, `instance_id`) para correlação. Nível padrão `info`; `HERMES_LOG=debug` ou opção na UI.
- Redação: campos marcados como segredos não são registrados; URLs com query sensível têm a query removida.
- **Nenhuma telemetria remota por padrão.** Relatório de falha (panic hook gera `crash-<ts>.txt` local com backtrace e versão) só é enviado se o usuário clicar em "Enviar relatório" e revisar o conteúdo. Eventual telemetria futura: opt-in, documentada, anônima.

### 9.2 Tratamento de erros

| Camada | Abordagem |
|---|---|
| Crates de biblioteca (`core`, `meta`, `net`, `store`, `auth`, `java`, `platforms`, `launch`, `sandbox`) | `thiserror` com enums específicos (`NetError`, `MetaError`, `LaunchError`…), contendo contexto estruturado (URL, caminho, hash esperado/obtido). Classificação `is_transient()` usada pelo retry. |
| Fronteira com a UI (`hermes-app`) | `anyhow::Error` para composição; conversão para `UserFacingError { title, message, actions: [Retry, OpenLogs, OpenFolder...], technical: String }` com mensagens em pt-BR (i18n via `fluent` ou similar **[a confirmar]**). |
| Panics | `panic = "unwind"` no binário; panic em task tokio vira erro do Job, não derruba a UI. `#![deny(clippy::unwrap_used)]` nos crates de domínio (exceto testes). |

### 9.3 Testes

- **Unitários:** avaliação de regras (`os`, `arch`, regex de versão, `features`), merge `inheritsFrom`, substituição de argumentos, montagem de classpath/separadores, migrações de schema, parser de log4j XML incremental, extração de natives com zip-slip malicioso.
- **Integração com fixtures:** `fixtures/` contém JSONs reais versionados (version manifest; versões `rd-132211`, `a1.x`, `b1.7.3`, `1.6.4`, `1.7.10`, `1.12.2`, `1.13`, `1.16.5`, `1.19`, `1.20.1`, `1.21.x`, `26.x`; perfis Fabric/Quilt/Forge/NeoForge; asset indexes `pre-1.6`, `legacy`, moderno; `.mrpack` e `manifest.json` CurseForge). Servidor HTTP falso (`wiremock`/`axum`) em `hermes-testkit` para testar retomada (Range), ETag/304, 429, hash divergente, mirrors. Testes "golden": para cada fixture, o `LaunchPlan` gerado é comparado por snapshot (`insta`), com caminhos normalizados.
- **Testes de UI:** o GPUI oferece `#[gpui::test]` com `TestAppContext`/`VisualTestContext` e controle determinístico do executor (`run_until_parked`, `advance_clock`, verificados em `executor.rs`). Usar para testar entidades (`JobManager`, `InstanceList`) e fluxos de ações sem janela real. **Snapshots de pixels** não são uma ferramenta pública estável do GPUI **[a confirmar; o `gpui_platform` expõe `headless()` e um renderer headless no `main`, possível base futura]** — por ora snapshot do *estado* dos modelos com `insta`.
- **E2E opcional (nightly):** lançar de verdade versões selecionadas em modo headless com timeout curto, verificando que o jogo atinge "Setting user" / carregamento de recursos — exige GPU/Xvfb; rodar em runner dedicado.
- **Fuzzing:** `cargo-fuzz` em parsers de `.mrpack`/zip/manifest.

### 9.4 CI (GitHub Actions — proposto)

- Matriz: `windows-latest`, `ubuntu-latest`, `macos-latest` (arm64) + `macos-13`/x86_64 se ainda disponível **[a confirmar runners]**.
- Passos: `cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo nextest run`, `cargo deny check` (licenças, advisories, fontes git permitidas: apenas o repositório do GPUI/kit fixado), `cargo machete` (deps não usadas), teste de fronteiras de dependência (2.3).
- Cache com `Swatinem/rust-cache`. Dependências de sistema Linux para GPUI (Vulkan/Wayland/X11/xkbcommon/fontconfig) instaladas no job **[a confirmar lista exata para o snapshot do GPUI]**.
- Builds de release reprodutíveis (`--locked`, `SOURCE_DATE_EPOCH`), SBOM (`cargo-cyclonedx`), assinatura de artefatos.

### 9.5 Empacotamento

| Plataforma | Formato | Observações |
|---|---|---|
| Windows | **MSI** (WiX via `cargo-wix` ou `cargo-packager`) e/ou **MSIX** | Assinatura Authenticode (certificado EV/OV ou Azure Trusted Signing). MSIX tem sandbox/virtualização de FS própria que pode conflitar com nosso sandbox e com `%APPDATA%` virtualizado **[avaliar]**. Instalação por usuário (sem admin) como padrão. Portátil `.zip`. |
| Linux | **AppImage** e **Flatpak** (+ `.deb`/`.rpm` opcionais, `tar.gz`) | Flatpak: o app já roda dentro do bubblewrap do Flatpak; criar sandbox aninhado exige `flatpak-spawn --sandbox` ou permissões específicas — **risco forte para o diferencial de segurança** (ver 10.1). AppImage: depende de FUSE; atualização via zsync. |
| macOS | **.dmg** com `.app` universal (arm64 + x86_64) | Assinatura Developer ID + **notarização**; hardened runtime; entitlements mínimos. Java baixado também precisa poder executar (atributo de quarentena tratado pelo launcher). |

`cargo-packager` (CrabNebula) cobre MSI/NSIS/DMG/AppImage/deb e tem um updater; avaliar vs. ferramentas específicas **[decisão 10.2]**.

### 9.6 Auto-update assinado

- Canal: `stable`/`beta`. O app consulta um **manifesto de release** (`https://<domínio>/releases/<canal>/latest.json` **[domínio a definir]**) com versão, notas, e por plataforma: URL, tamanho, SHA-256.
- O manifesto é **assinado com Ed25519** (minisign/`ed25519-dalek`); a chave pública vai embutida no binário. Verificação: assinatura do manifesto → hash do pacote → (Windows/macOS) assinatura de código do SO.
- Anti-rollback: recusar versão menor que a instalada; manifesto tem `expires`.
- Aplicação: Windows — baixar MSI e executar `msiexec` após fechar o app (ou App Installer para MSIX); macOS — substituir `.app` atômica após verificar `codesign`; AppImage — substituir arquivo; Flatpak/distros — **sem auto-update** (delega ao gerenciador).
- Atualização nunca é aplicada com instância em execução; sempre opt-in de reinício.

---

## 10. Riscos e decisões em aberto

### 10.1 Riscos

| # | Risco | Impacto | Mitigação |
|---|---|---|---|
| R1 | **Instabilidade da API do GPUI** (sem semver estável; `main` muda bootstrap e assinaturas — ex.: `Application::new` → `gpui_platform::application()`) | Alto | Fixar revisão pelo GPUI Kit; camada fina de adaptação em `hermes-app`; domínio sem GPUI; atualizações de GPUI como tarefa planejada. |
| R2 | **Registro de app Microsoft/Mojang**: novos client IDs Azure precisam ser aprovados pela Mojang para usar `api.minecraftservices.com` **[a confirmar processo atual]** | Alto (sem login MSA) | Iniciar o pedido cedo; modo offline funciona sem isso. |
| R3 | **Sandbox vs. empacotamento** (Flatpak, MSIX, notarização macOS) | Alto | Prova de conceito do sandbox em cada formato antes de escolher; possivelmente não distribuir via Flatpak inicialmente. |
| R4 | **Forge/NeoForge moderno exige executar processors do instalador** (código Java de terceiros) | Médio/Alto | Executar no sandbox sem rede e com FS restrito; ou consumir meta pré-processado. |
| R5 | **ARM64** (Apple Silicon, Linux aarch64, Windows on ARM) sem natives oficiais para versões antigas | Médio | Tabela de overrides LWJGL; testes em hardware real. |
| R6 | **CurseForge**: API exige chave (`x-api-key`) e termos; alguns mods têm distribuição de terceiros desabilitada (download manual) | Médio | Fluxo de "download manual assistido"; obter chave de API do projeto **[a confirmar termos]**. |
| R7 | **Technic e FTB legacy**: APIs pouco documentadas/legadas | Médio | Tratar como best-effort, cobertura por fixtures. |
| R8 | **Limite de tamanho do keyring no Windows** | Médio | Envelope cifrado (8.4). |
| R9 | **Mudanças da Mojang** (versionamento por ano, remoção de ofuscação/`client_mappings`, Java 25+, novo layout de natives) | Médio | Nunca inferir por id; dirigir tudo pelos campos do JSON; fixtures atualizadas por job agendado. |
| R10 | **Hardlinks e mods que escrevem em seus jars** | Baixo/Médio | Reflink preferido; `mods/` somente-leitura no sandbox; opção de cópia. |
| R11 | **Uso de memória/CPU da UI com listas enormes** (busca de mods, console) | Baixo | Listas virtualizadas, throttle de eventos, paginação nas APIs. |

### 10.2 Decisões em aberto

1. **Fonte de metadados de loaders:** consumir APIs upstream (Fabric/Quilt/Forge/NeoForge + rodar instaladores) vs. usar o meta do Prism (`meta.prismlauncher.org`, normalizado, inclui correções de LWJGL/ARM e log4j) vs. manter um meta próprio (infra + licença). Verificar licença e termos do meta do Prism.
2. **Pin do GPUI:** revisão git fixa do Zed vs. snapshot fixado pelo GPUI Kit (`gpui-kit`/`gpui-component` 0.13) vs. `gpui` 0.2.2 do crates.io (antigo). Inclinação: seguir o GPUI Kit.
3. **Ponte tokio:** reimplementar (recomendado) vs. depender de `gpui_tokio` por git.
4. **Formato e API de temas:** adotar o JSON de tema do gpui-component diretamente (menos código, acoplamento) vs. formato próprio de tokens convertido (portável). E se `hermes-theme` deve conhecer tipos do GPUI.
5. **Índices locais:** SQLite vs. arquivos JSON para cache de busca, hashes verificados e metadados de mods.
6. **Diretório de dados no Windows:** `%LOCALAPPDATA%` para dados pesados (recomendado) vs. `%APPDATA%` (padrão do Prism/launcher oficial).
7. **Dedupe de conteúdo:** reflink/hardlink/cópia — padrão e se o usuário pode escolher; GC automático ou manual.
8. **Patch de log4j:** só flags + config da Mojang vs. também substituir os jars do log4j por versão corrigida.
9. **Armazenamento de segredos no Windows:** envelope cifrado com chave no keyring vs. dividir em múltiplas credenciais.
10. **Grupos vs. tags:** manter um grupo por instância (Prism) ou permitir múltiplas tags.
11. **Empacotamento:** `cargo-packager` vs. ferramentas específicas (WiX, appimagetool, flatpak-builder, create-dmg); MSIX sim/não; Flatpak sim/não no lançamento inicial.
12. **Mecanismo de auto-update:** próprio (manifesto Ed25519) vs. updater do `cargo-packager`/Velopack.
13. **Suporte a versões pré-1.6 "jogáveis"** (correções de skins/sons/online legados): escopo e ferramenta.
14. **Mirrors e proxies** de terceiros (ex.: BMCLAPI): incluir por padrão ou só por configuração.
15. **Internacionalização:** biblioteca (`fluent`, `rust-i18n`) e idiomas iniciais (pt-BR + en).
16. **Instância única + deep links** (`hermes://`, links `modrinth://`/`curseforge://`): mecanismo de IPC por SO.
17. **Serviço de upload de logs** (mclo.gs ou outro) e política de privacidade associada.
18. **Estratégia de classpath longo em Java 8 no Windows** (argfile não suportado).

---

## 11. Referências

Verificadas durante a redação (2026-12):

- GPUI — código-fonte: `zed-industries/zed/crates/gpui/src/executor.rs` (`BackgroundExecutor::spawn`, `timer`, `scoped`; `ForegroundExecutor::spawn`, `block_on`; `TaskExt::detach_and_log_err`), `src/app/context.rs` (`Context::spawn` com `AsyncFnOnce(WeakEntity<T>, &mut AsyncApp)`, `spawn_in`, `notify`, `emit`, `observe`, `subscribe`, `listener`; `background_spawn` via `AppContext`), `src/app.rs` (`Application::run`, `App::open_window`, `set_global`, `global`, `observe_global`), `src/global.rs` (`Global`, `ReadGlobal`, `UpdateGlobal`), `src/app/entity_map.rs` (`Entity::update/read`, `WeakEntity::update -> Result`).
- `zed-industries/zed/crates/gpui_tokio` (`init`, `init_from_handle`, `Tokio::spawn`, `Tokio::spawn_result`, `Tokio::handle`).
- `zed-industries/zed/crates/gpui_platform` (`application()`, `headless()`).
- crates.io: `gpui` 0.2.2; `gpui-kit` e `gpui-component` 0.13.0 (`github.com/longbridge/gpui-kit`).
- Mojang: `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` e version JSONs de `26.3`, `1.20.1`, `1.12.2`, `1.7.10`, `1.6.4`, `b1.7.3`; asset indexes `pre-1.6` (`map_to_resources`), `legacy` (`virtual`); `https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json`.
- Fabric Meta `https://meta.fabricmc.net/v2/`; Quilt Meta `https://meta.quiltmc.org/v3/`; Forge `files.minecraftforge.net/.../maven-metadata.json` e `promotions_slim.json`; NeoForge `maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge`; Prism meta `https://meta.prismlauncher.org/v1/`; Modrinth `https://api.modrinth.com/v2/`.
- CVE-2021-44228 (Log4Shell) e o comunicado da Mojang sobre mitigação no Minecraft: Java Edition.
