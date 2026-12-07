# 02 — Sandbox de instâncias

> **Status:** rascunho técnico v0.1 (fase de documentação, sem código de aplicação)
> **Escopo:** isolamento do processo do jogo (JVM + mods) em Windows (prioridade), Linux e macOS; broker/IPC; política de rede; defesa em profundidade; tokens; UX; plano de implementação.
> **Convenção:** itens marcados **[a validar com protótipo]** são hipóteses plausíveis, baseadas em documentação ou em precedentes, que ainda não foram verificadas por nós em hardware real. Nenhuma decisão final deve se apoiar nelas sem um spike.

---

## Sumário

1. [Modelo de ameaça](#1-modelo-de-ameaça)
2. [Windows](#2-windows-plataforma-principal)
3. [Linux](#3-linux)
4. [macOS](#4-macos)
5. [Broker, IPC e política de rede](#5-broker-ipc-e-política-de-rede)
6. [Defesa em profundidade fora do sandbox](#6-defesa-em-profundidade-fora-do-sandbox)
7. [Tokens de sessão](#7-tokens-de-sessão)
8. [UX de permissões e relatórios](#8-ux-de-permissões-e-relatórios)
9. [Plano de implementação, testes, riscos e decisões em aberto](#9-plano-de-implementação-testes-riscos-e-decisões-em-aberto)
10. [Referências](#10-referências)

---

## 1. Modelo de ameaça

### 1.1 Premissa central

**Todo código que roda dentro do processo do jogo é potencialmente hostil.** Isso inclui o próprio Minecraft (cliente oficial, que é confiável, mas pode ter vulnerabilidades exploráveis por servidores), o mod loader (Forge/NeoForge/Fabric/Quilt), todos os mods, as bibliotecas nativas que eles embutem (JNI), scripts de modpack (KubeJS, CraftTweaker etc.) e qualquer coisa que um servidor consiga fazer executar por meio de uma vulnerabilidade.

O sandbox não tenta distinguir código "bom" de "ruim" dentro da JVM. Mecanismos do próprio Java (SecurityManager, agentes, ClassLoaders) **não são fronteira de segurança**: o SecurityManager foi deprecado (JEP 411) e desativado permanentemente no JDK 24 (JEP 486); e qualquer mod pode carregar uma DLL/.so nativa e fazer syscalls diretas. A fronteira de segurança é o **sistema operacional**.

### 1.2 Ativos protegidos

| Ativo | Exemplo concreto | Por que importa |
|---|---|---|
| Arquivos pessoais do usuário | `Documentos`, `Downloads`, `Desktop`, outras unidades, pastas de projetos | Exfiltração, ransomware, chantagem |
| Dados de navegadores | Cookies, logins salvos, `Local State` (chave de cookies do Chromium), perfis do Firefox | Roubo de sessão (contorna 2FA), contas de e-mail e bancos |
| Tokens de aplicativos | Discord (`leveldb` em `%APPDATA%\discord`), Telegram (`tdata`), Steam (`ssfn`, `config.vdf`), Epic | Revenda de contas, propagação de golpes |
| Carteiras de criptomoedas | Exodus, Electrum, extensões como MetaMask (dentro do perfil do navegador) | Perda financeira direta |
| **Credenciais do próprio Hermes** | Refresh token Microsoft/MSA, tokens Xbox/XSTS, cache de contas | Tomada da conta Microsoft/Minecraft |
| Credenciais de outros launchers | `accounts.json` do Prism/PolyMC, `launcher_accounts.json` do launcher oficial, Feather, Lunar, Technic | O fractureiser visava exatamente estes |
| Outras instâncias do Hermes | Mods, saves e configs de outra instância | Propagação lateral (infecção de outros jars), perda de saves |
| Integridade da própria instância | `mods/`, `libraries/`, runtime Java | Persistência: o malware infecta jars e reexecuta a cada lançamento |
| Integridade do sistema | Chaves `Run` do registro, pasta Startup, tarefas agendadas, serviços systemd de usuário, `LaunchAgents` | Persistência fora do jogo |
| Privacidade em tempo real | Teclado (keylogging), tela, microfone, área de transferência | Espionagem, troca de endereços de carteira no clipboard |
| Rede local | Roteador, NAS, impressoras, serviços em `localhost` (ex.: RPC do Discord em `127.0.0.1:6463`, painéis de admin) | Pivoteamento, SSRF local |

### 1.3 Adversários e vetores reais

| Vetor | Caso real | O que fez | Implicação para o Hermes |
|---|---|---|---|
| **Mod legítimo contaminado na origem** | **fractureiser** (jun/2023): contas do CurseForge/Bukkit comprometidas; jars de mods populares republicados com backdoor | *Stage 0* injetado no inicializador estático da classe principal do mod: `URLClassLoader` apontando para IP fixo, strings ofuscadas como `new String(new byte[]{...})`, carregava a classe `Utility` e chamava `run`. *Stage 1* persistia via `HKCU\...\CurrentVersion\Run` ou pasta Startup (Windows) e unidades systemd (Linux). *Stage 3* roubava tokens de launchers (oficial, PolyMC/Prism, Technic, Feather, LabyMod), Credential Manager, tokens do Discord, cookies/logins de navegadores, carteiras; trocava endereços de cripto no clipboard; infectava **todos os jars de mods/plugins que encontrasse** no disco; detectava Windows Sandbox pelo usuário `WDAGUtilityAccount` e tentava escapar via atalhos maliciosos no clipboard. | Sandbox de arquivos é o controle mais importante. Hash contra Modrinth/CurseForge **não** pega este caso (o arquivo publicado era o infectado), mas listas de bloqueio pós-incidente e o scanner estático pegam. Clipboard é vetor de escape. |
| **Mod falso / "cheat" com stealer** | **Stargazers Ghost Network** (Check Point, jun/2025): mods falsos hospedados no GitHub com estrelas falsas ("Oringo", "Taunahi", "Skyblock Extras", "Polar Client") | Loader Java → stealer Java → stealer .NET de terceiro estágio; checagem anti-VM/anti-análise; alvos: tokens Minecraft e Discord, Telegram, navegadores, VPN, carteiras. ~1.500 vítimas estimadas; loader indetectável por AVs no lançamento. | Antivírus não basta. O 3º estágio é um **executável .NET**: bloquear criação de processos filhos e escrita fora da instância quebra a cadeia. Rede bloqueada impede o download do 2º estágio. |
| **Stealers de sessão em mods "Skyblock"** | Família recorrente (2020–hoje) de mods para Hypixel que enviam o token de sessão para webhooks do Discord | Leem `--accessToken` do processo/memória e exfiltram via HTTPS | O token passado ao jogo **é** roubável de dentro do processo (ver §7). Política de rede por instância reduz exfiltração. |
| **RCE via rede em mod legítimo** | **BleedingPipe** (jul/2023): mods (EnderCore, LogisticsPipes, BDLib, Smart Moving etc.) usavam `ObjectInputStream` em pacotes de rede | Servidor malicioso (ou cliente, contra servidor) executa código arbitrário por desserialização | Mesmo com 100% dos jars "limpos", o jogo pode ser tomado remotamente. Só o sandbox de SO contém isso. |
| **RCE no próprio jogo/bibliotecas** | **Log4Shell** (CVE-2021-44228, dez/2021): mensagem de chat disparava lookup JNDI no Log4j do cliente | RCE no cliente a partir de um servidor | Launcher deve aplicar mitigações conhecidas (configs de log4j corrigidas / `-Dlog4j2.formatMsgNoLookups=true` conforme a versão) **e** o sandbox contém o que escapar. |
| **Argumentos de JVM maliciosos em modpacks** | Padrão conhecido (não atribuído a campanha específica) | `-XX:OnOutOfMemoryError="cmd /c ..."`, `-XX:OnError=...`, `-javaagent:` apontando para jar arbitrário, `-Djava.library.path` | Importação de modpack deve **sanitizar JVM args**; o sandbox deve bloquear processos filhos (o `OnError` dispara um processo filho). |
| **Scripts de modpack** | KubeJS/CraftTweaker/Groovy | Código arbitrário fora dos jars, em arquivos de texto editáveis | Scanner não cobre bem; sandbox cobre. Pastas de script podem virar persistência dentro da instância. |
| **Pacote de recursos malicioso (servidor ou manual)** | **Minecraft2Shell** (nov/2026): fonte manipulada dentro de um resource pack explora o FreeType (parser nativo de fontes) e executa código nativo no Windows. O servidor só precisa enviar o pack; instalar e ativar um pack manualmente também dispara. Status do patch é divergente entre fontes (há relato de correção com FreeType 2.15.0 nas versões 26.1+) **[a confirmar]**. Correlato: **TrackPack**, fingerprinting de contas via cache compartilhado de server packs (sem RCE). | Código **nativo** dentro do processo do jogo: ignora tudo que é proteção em nível Java e o scanner de jars. É exatamente o cenário em que só o sandbox de SO contém o dano (sem arquivos fora da instância, sem processos filhos, rede restrita). Ver §6.7 para as defesas específicas. |
| **Natives embutidos em jars** | Comum em mods legítimos (Discord RPC, áudio, voz, aceleração) e em malware (`hook.dll` do fractureiser com `retrieveMSACredentials`) | Código nativo arbitrário | Scanner sinaliza; sandbox contém. |

### 1.4 Objetivos de segurança (o que o sandbox DEVE garantir)

- **O-1 Confidencialidade de arquivos:** o processo do jogo não lê nada fora de: pasta da instância, runtime Java da instância (RO), bibliotecas/assets compartilhados (RO), arquivos de sistema necessários para executar (RO), e pastas extras montadas explicitamente pelo usuário.
- **O-2 Integridade:** o jogo não escreve fora das subpastas graváveis da instância. Por padrão `mods/`, `libraries/`, runtime e `versions/` são **somente leitura para o jogo**.
- **O-3 Sem persistência fora da instância:** sem acesso a chaves `Run`, Startup, tarefas agendadas, systemd de usuário, `LaunchAgents`.
- **O-4 Sem processos filhos** (por padrão), e todos os processos do jogo morrem quando o launcher fecha ou a instância é encerrada.
- **O-5 Isolamento entre instâncias:** cada instância tem identidade de sandbox própria.
- **O-6 Credenciais do launcher inacessíveis:** refresh token e tokens intermediários nunca entram no sandbox; o keyring do SO não é acessível de dentro.
- **O-7 Rede controlada:** política por instância (permitir tudo / lista de servidores / bloquear), com LAN e `localhost` bloqueados por padrão.
- **O-8 Observabilidade:** violações detectáveis viram eventos no relatório do sandbox, na medida do que cada SO permite.

### 1.5 Fora de escopo (riscos aceitos)

- Exploits de kernel, de drivers de GPU em modo kernel (`dxgkrnl`, drivers WDDM, `nvidia.ko`, `amdgpu`), do hipervisor ou de firmware. O caminho para a GPU é a maior superfície de ataque restante e **não podemos removê-la** sem perder aceleração 3D.
- Ataques de canal lateral (Spectre e similares, timing de cache).
- Um usuário que deliberadamente desativa o sandbox ou concede acesso amplo (o sistema avisa, mas não impede).
- Comprometimento do próprio launcher por outra via (ex.: binário do Hermes adulterado; supply chain das nossas dependências Rust). Tratado em documento separado.
- Exfiltração de **dados da própria instância** (saves, configs, `servers.dat`) quando a rede está liberada: o jogo precisa ler e escrever esses dados.
- Abuso do **token de sessão do Minecraft** dentro da janela de validade, quando a rede está liberada (mitigado, não eliminado; ver §7).
- Abuso da GPU para mineração e ataques de negação de serviço local (mitigados parcialmente por limites de Job/cgroup).
- Phishing dentro do jogo (ex.: tela falsa de login desenhada por um mod). Mitigação de UX: o Hermes **nunca** pede credenciais dentro do jogo.

---

## 2. Windows (plataforma principal)

Alvo: Windows 10 22H2 e Windows 11 (23H2/24H2/25H2), x64 e, em fase posterior, ARM64. A máquina de referência do usuário é Windows 11 Pro.

### 2.1 Blocos de construção disponíveis

#### 2.1.1 AppContainer

O AppContainer é o sandbox nativo do Windows (o mesmo das apps UWP/MSIX, do Edge legado e de processos do Chromium). Um processo em AppContainer:

- Tem um **SID de pacote** (`S-1-15-2-...`) derivado do nome do perfil; o token roda com **integridade Low**.
- Só acessa objetos protegidos (arquivos, chaves de registro, objetos nomeados) cuja DACL concede acesso **ao SID do AppContainer**, a um **SID de capability** presente no token, ou ao grupo `ALL APPLICATION PACKAGES` (`S-1-15-2-1`). Concessões a `Everyone`, `Users` ou ao próprio usuário **não bastam**: a verificação de acesso exige que o SID do usuário **e** o do AppContainer (ou de uma capability) sejam autorizados.
- Tem rede bloqueada por padrão; só obtém rede com capabilities: `internetClient` (`S-1-15-3-1`, saída para internet), `internetClientServer` (`S-1-15-3-2`, também aceita conexões de entrada) e `privateNetworkClientServer` (`S-1-15-3-3`, rede doméstica/corporativa). **Loopback (`127.0.0.1`/`::1`) é bloqueado** mesmo com essas capabilities, salvo isenção explícita (`CheckNetIsolation LoopbackExempt` / `NetworkIsolationSetAppContainerConfig`, que exigem elevação e alteram estado global do firewall).
- Tem namespace de objetos nomeados próprio (`\Sessions\N\AppContainerNamedObjects\<SID>`) e uma área própria de armazenamento (`%LOCALAPPDATA%\Packages\<nome>\AC\...`, obtida via `GetAppContainerFolderPath`).
- Por ser Low IL, sofre **UIPI**: não consegue enviar mensagens de janela "para cima" nem instalar hooks (`SetWindowsHookEx`) em processos Medium IL.

APIs relevantes (todas documentadas, em `userenv.h` / `processthreadsapi.h`):

- `CreateAppContainerProfile`, `DeleteAppContainerProfile`, `DeriveAppContainerSidFromAppContainerName`, `GetAppContainerFolderPath`.
- `DeriveCapabilitySidsFromName` (Windows 10+): deriva SIDs de capabilities por nome, inclusive **capabilities customizadas** (ex.: `hermesSharedRuntime`). É a técnica que o Chromium usa com `lpacChromeInstallFiles`: o instalador concede leitura da pasta de instalação a esse SID de capability, e os processos sandboxed recebem a capability.
- Lançamento: `CreateProcessW` com `EXTENDED_STARTUPINFO_PRESENT` e uma lista de atributos (`InitializeProcThreadAttributeList`/`UpdateProcThreadAttribute`):
  - `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` → estrutura `SECURITY_CAPABILITIES { AppContainerSid, Capabilities, CapabilityCount }`.
  - `PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY` com `PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT` → torna o processo **LPAC**.
  - `PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY` com `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED` → impede criar processos filhos.
  - `PROC_THREAD_ATTRIBUTE_JOB_LIST` (Windows 10+) → associa o processo ao Job **na criação** (sem a corrida de "criar suspenso e depois `AssignProcessToJobObject`").
  - `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` → mitigações de processo (ver §2.1.6).
  - `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` → herdar **somente** handles específicos (ex.: stdout/stderr para captura de log).

#### 2.1.2 LPAC (Less Privileged AppContainer)

LPAC (Windows 10 1703+) é um AppContainer que **não** é membro de `ALL APPLICATION PACKAGES`. Consequência: tudo que o Windows concede genericamente às apps (grande parte de `C:\Windows`, `C:\Program Files`, muitas chaves de `HKLM`, objetos COM, serviços) deixa de ser acessível; só sobra o que é concedido a `ALL RESTRICTED APPLICATION PACKAGES` (`S-1-15-2-2`), ao SID específico ou a capabilities. Capabilities do tipo `lpac*` liberam pedaços específicos: o Chromium declara, em `sandbox/policy/win/lpac_capability.h`, `lpacPnpNotifications`, `lpacServicesManagement`, `lpacSessionManagement`, `lpacIdentityServices`, `lpacCryptoServices`, `lpacChromeInstallFiles` e `registryRead` (leitura ampla de registro).

**Avaliação:** LPAC é o nível mais forte disponível sem virtualização, mas é onde drivers de GPU têm mais chance de quebrar (o driver em modo usuário roda **dentro** do nosso processo e lê registro, DriverStore, caches e objetos nomeados com as permissões do sandbox). Evidência pública: o Chromium tem, há anos, as features `GpuAppContainer` e `GpuLPAC` para o processo de GPU no Windows, e no código-fonte da versão 132 `GpuAppContainer` aparece **desativada por padrão**. O processo de GPU do Chrome no Windows continua sandboxed, mas via token restrito + Job, não via AppContainer. Leitura: o Google não considera AppContainer/LPAC seguro o suficiente, em compatibilidade, para o caminho de GPU de bilhões de usuários. Nosso caso é **mais difícil** que o do Chrome, porque usamos OpenGL (e, em breve, Vulkan) diretamente pelo ICD do fabricante, e não D3D11 via ANGLE.

#### 2.1.3 Tokens restritos e integridade Low

`CreateRestrictedToken` permite: desabilitar privilégios (`DISABLE_MAX_PRIVILEGE`), marcar SIDs como *deny-only* e adicionar **SIDs restritivos**. Com SIDs restritivos, toda verificação de acesso é feita **duas vezes** (uma com os SIDs normais, outra só com os restritivos), e as duas precisam passar. Depois, `SetTokenInformation(TokenIntegrityLevel)` com `S-1-16-4096` (Low) e `CreateProcessAsUserW`.

Pontos importantes:

- **Integridade Low sozinha não protege confidencialidade.** A política padrão do Windows é *no-write-up*; leitura de objetos Medium por processos Low continua permitida na maioria dos casos. Um stealer em Low IL ainda lê cookies do navegador. Low IL só serve contra escrita e contra UIPI.
- **Token restrito com SIDs restritivos bem escolhidos protege leitura.** Os perfis de usuário (`C:\Users\<u>`) concedem acesso a `SYSTEM`, `Administrators` e ao usuário. Se a lista restritiva contiver apenas, por exemplo, `Everyone`, `Users`, `RESTRICTED` e um **SID customizado da instância**, a segunda verificação falha para o perfil e passa para a pasta da instância, desde que concedamos ACL a esse SID. Esse é, em essência, o modelo dos processos de renderização do Chromium antes do AppContainer (níveis `USER_LOCKDOWN`/`USER_LIMITED`), e é o que o **Codex (OpenAI) adotou em 2025** para seu sandbox Windows (tokens *write-restricted* + usuários locais dedicados + regras de firewall). **[a validar com protótipo]**: quais SIDs restritivos mantêm o subsistema gráfico (`win32k`, DWM, ICD OpenGL) funcional. Com `USER_LOCKDOWN` não há como criar janela; precisaremos de algo próximo de `USER_LIMITED` mais o SID da instância.
- Vantagem sobre AppContainer: o caminho gráfico é exatamente o de um processo desktop comum (menos surpresas com drivers). Desvantagem: **não há isolamento de rede nativo** (o token restrito não é alvo de regra de firewall; o Codex precisou de usuários locais separados exatamente por isso) e o modelo é mais fácil de errar (muitas DACLs legadas concedem `Everyone`/`Users`; com SIDs restritivos esses objetos continuam acessíveis).

#### 2.1.4 Job Objects

Aplicáveis em **todos** os níveis (inclusive "Desligado"). Configuração proposta:

| Limite | API/flag | Uso no Hermes |
|---|---|---|
| Kill-on-close | `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | O launcher detém o único handle do Job; se o launcher morrer, todo o jogo morre. Também garante "Encerrar instância". |
| Limite de processos | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` = 1 | Junto com `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED`: nenhum processo filho. Gera `JOB_OBJECT_MSG_ACTIVE_PROCESS_LIMIT` na porta de conclusão → **alerta no relatório**. |
| Sem breakaway | não definir `JOB_OBJECT_LIMIT_BREAKAWAY_OK` | Filhos não escapam do Job. |
| Memória | `JOB_OBJECT_LIMIT_JOB_MEMORY` | Teto de memória comprometida = `Xmx` + margem para heap nativo, metaspace, driver de GPU e natives (proposta inicial: `Xmx × 1,5 + 2 GiB`, **[a validar com protótipo]**: drivers comprometem bastante memória e um limite apertado vira crash difícil de diagnosticar). Gera `JOB_OBJECT_MSG_JOB_MEMORY_LIMIT`. |
| Exceção não tratada | `JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION` | Evita o diálogo de WER pendurado. |
| CPU (opcional) | `JobObjectCpuRateControlInformation` | Modo "segundo plano" / limitar mineração. |
| Restrições de UI | `JOBOBJECT_BASIC_UI_RESTRICTIONS` | Ver abaixo. |
| Eventos | `JobObjectAssociateCompletionPortInformation` | `JOB_OBJECT_MSG_NEW_PROCESS`, `..._EXIT_PROCESS`, `..._ABNORMAL_EXIT_PROCESS`, limites → alimentam o relatório do sandbox. |

Restrições de UI (`JOB_OBJECT_UILIMIT_*`) e impacto em Minecraft:

| Flag | Efeito | Recomendação |
|---|---|---|
| `HANDLES` | Impede usar handles USER (janelas, hooks) de processos fora do Job | **Ligar** (dificulta keylogging/injeção de mensagens). **[a validar]**: IME e overlays. |
| `GLOBALATOMS` | Tabela de átomos isolada | Ligar. |
| `DESKTOP` | Impede criar/trocar desktops | Ligar. |
| `EXITWINDOWS` | Impede logoff/desligar | Ligar. |
| `SYSTEMPARAMETERS` | Impede `SystemParametersInfo` de escrita | Ligar. **[a validar]**: alguma versão do LWJGL altera parâmetros (ex.: sticky keys) em fullscreen. |
| `DISPLAYSETTINGS` | Impede `ChangeDisplaySettings` | **Cuidado:** fullscreen exclusivo do LWJGL 2 (MC ≤ 1.12) e o modo de vídeo do LWJGL 3/GLFW usam troca de resolução. Ligar só no perfil Estrito, ou quando a resolução de fullscreen for igual à nativa. |
| `READCLIPBOARD` / `WRITECLIPBOARD` | Bloqueia leitura/escrita da área de transferência | Configurável por instância (ver §5.2.1). |

#### 2.1.5 ACLs para a instância e recursos compartilhados

Layout proposto em disco (raiz do Hermes em `%LOCALAPPDATA%\Hermes`, nunca em `Documentos`, para evitar interação com o Acesso Controlado a Pastas do Defender e com o OneDrive):

```
%LOCALAPPDATA%\Hermes\
  data\                 ← SOMENTE launcher (contas, cache, banco). Nenhuma ACE para sandbox.
  runtimes\java-21\     ← RX para capability "hermesSharedRuntime"
  libraries\            ← RX para capability "hermesSharedLibs"
  assets\               ← RX para capability "hermesSharedLibs"
  instances\<id>\
    .hermes\            ← SOMENTE launcher (manifesto de integridade, política)
    natives\            ← RX para SID da instância (extraídos pelo launcher)
    mods\               ← RX para SID da instância (RW apenas se o usuário permitir)
    minecraft\          ← RW para SID da instância (config, saves, logs, screenshots…)
    home\ tmp\          ← RW para SID da instância (user.home, java.io.tmpdir)
```

- Concessão via `SetEntriesInAclW` + `SetNamedSecurityInfoW` com `EXPLICIT_ACCESS_W` (`TRUSTEE_IS_SID`, herança `SUB_CONTAINERS_AND_OBJECTS_INHERIT`).
- **Recursos compartilhados recebem ACE a um SID de capability customizado**, derivado com `DeriveCapabilitySidsFromName`, e não ao SID de cada instância: aplicamos a ACL **uma vez** (sem reescrever a árvore de `libraries/` a cada instância) e revogamos de forma centralizada. O precedente é o `lpacChromeInstallFiles` do Chromium. **[a validar com protótipo]**: que capabilities customizadas funcionam fora de pacotes MSIX quando passadas em `SECURITY_CAPABILITIES`. O Chromium faz isso com executável não empacotado, então a expectativa é positiva.
- Para LPAC, a pasta do runtime Java e as DLLs que ela carrega também precisam de RX via capability, porque `ALL APPLICATION PACKAGES` não vale.
- **Problema conhecido de travessia:** o token de AppContainer tem `SeChangeNotifyPrivilege` (*bypass traverse checking*), então abrir `C:\Users\u\AppData\Local\Hermes\instances\x\minecraft\options.txt` funciona sem ACE nos ancestrais. Mas **listar** ou **canonicalizar** ancestrais falha, e o `File.getCanonicalPath()` do JDK no Windows historicamente consulta cada componente do caminho. **[a validar com protótipo]**: comportamento do JDK 8/17/21/25; mitigação: sempre passar caminhos já canônicos e longos (sem nomes 8.3) e definir `user.dir` dentro da instância.
- ACLs são aplicadas na criação da instância e verificadas (não reescritas) a cada lançamento; **reparo** só se houver divergência (aplicar ACL em árvores grandes é lento — problema relatado pelo Codex).
- Na exclusão da instância: `DeleteAppContainerProfile` + remoção das ACEs (ou da pasta).

#### 2.1.6 Mitigações de processo

| Mitigação | Usar? | Motivo |
|---|---|---|
| DEP, ASLR alto/forçado, SEHOP, *strict handle checks* | Sim | Sem custo para a JVM. |
| *Image load*: sem imagens remotas e sem imagens com rótulo Low | Sim | Impede carregar DLL de compartilhamento de rede ou de pasta gravável Low. **Atenção:** se `natives/` e `tmp/` forem graváveis pelo sandbox (Low), DLLs ali **não carregam**. Por isso o launcher extrai natives numa pasta RO de rótulo Medium e aponta `org.lwjgl.librarypath`/`java.library.path`/`jna.boot.library.path` para ela. **[a validar]**: mods que extraem natives para `tmp` em runtime (voz, Discord RPC, aceleradores) quebrariam; tornar configurável. |
| *Extension point disable* (AppInit DLLs, hooks legados) | Sim, com teste | **[a validar]**: IMEs legados de CJK. |
| ACG (*dynamic code prohibited*) | **Não** | A JIT da JVM gera código. |
| CIG (só binários assinados pela Microsoft) | **Não** | `jvm.dll`, LWJGL e ICDs de GPU de terceiros. |
| *Font disable* (fontes fora de `%windir%\Fonts`) | Avaliar | O Java2D usa seu próprio rasterizador; o MC moderno rasteriza fontes via STB/FreeType a partir de arquivos dentro dos jars. Provavelmente inofensivo. **[a validar]** |
| *Win32k lockdown* | **Não** | O jogo precisa de janela, input e GDI/User32. |

### 2.2 Problemas práticos conhecidos: JVM, GPU e áudio dentro de AppContainer

A tabela reúne o que é documentado ou observado em projetos análogos e o que prevemos. Tudo que não tem fonte direta está marcado.

| Área | Problema | Mitigação proposta |
|---|---|---|
| **`%TEMP%`** | Processos em AppContainer não têm acesso ao `%TEMP%` do usuário. O JVM cria `hsperfdata_<user>` no diretório temporário. LWJGL 3 extrai natives em `java.io.tmpdir/lwjgl<user>/`; JNA em `jna.tmpdir`; muitos mods usam `File.createTempFile`. | Definir `TMP`/`TEMP` no ambiente filho e `-Djava.io.tmpdir=<instância>\tmp`; `-XX:-UsePerfData` (desliga `jps`/`jcmd`, aceitável; habilitar no modo diagnóstico); `-Dorg.lwjgl.system.SharedLibraryExtractDirectory`/`librarypath` para natives pré-extraídos. |
| **`user.home` e `%APPDATA%`** | O JDK resolve `user.home` pelo perfil do usuário (inacessível). Mods gravam em `~/.minecraft`, `~/.fabric`, caches globais, `.mixin.out`. O MC antigo usa `%APPDATA%\.minecraft` se `--gameDir` não for passado. | `-Duser.home=<instância>\home`; `APPDATA`, `LOCALAPPDATA`, `USERPROFILE` e `HOMEPATH` apontando para dentro da instância; sempre `--gameDir`. |
| **Registro** | AppContainer lê boa parte de `HKLM` (concedida a `ALL APPLICATION PACKAGES`), mas não escreve; `HKCU` é muito limitado. A Preferences API do Java grava em `HKCU\Software\JavaSoft\Prefs`: espera-se o aviso conhecido "Could not open/create prefs root node" (inofensivo). Em LPAC, ler `HKLM` exige `registryRead`. | Aceitar o aviso; em LPAC, incluir `registryRead`. **[a validar]**: chaves que ICDs da NVIDIA/AMD/Intel leem em `HKCU`. |
| **Driver OpenGL (ICD)** | O `opengl32.dll` descobre o ICD do fabricante (ex.: `nvoglv64.dll`, `atio6axx.dll`, `ig*icd64.dll`) consultando o adaptador via D3DKMT/registro, e o carrega do **DriverStore** (`System32\DriverStore\FileRepository\...`). Apps UWP usam D3D, **não OpenGL** (o UWP nunca suportou OpenGL oficialmente). Logo, ICDs OpenGL em AppContainer são um **caminho pouco exercitado pelos fabricantes**. | Spike obrigatório em NVIDIA/AMD/Intel (§9). Se falhar em AppContainer: cair para token restrito (§2.4). |
| **Caches de shader do driver** | Os drivers gravam caches em `%LOCALAPPDATA%\NVIDIA\GLCache`, `...\AMD\GLCache`, `%USERPROFILE%\AppData\LocalLow\...`. Sem acesso, não há cache → *stutter*. Possível falha dura em drivers que não tratam o erro. | **[a validar]**: alguns drivers respeitam variáveis de ambiente para o caminho do cache (a NVIDIA documenta `__GL_SHADER_DISK_CACHE_PATH` no Linux; no Windows não encontramos equivalente documentado). Alternativa: pré-criar as pastas de cache do driver com ACE para a capability compartilhada (aceitável: cache de shader não é dado sensível, mas é um canal **entre instâncias**, avaliar). |
| **Vulkan** (MC 26.2+ usará Vulkan por padrão quando suportado; OpenGL será removido após o período de testes) | O Vulkan Loader lê `HKLM\SOFTWARE\Khronos\Vulkan\{ExplicitLayers,ImplicitLayers,Drivers}` e manifests JSON de drivers e camadas implícitas (Steam overlay, OBS, RTSS, NVIDIA/AMD) em `Program Files`. Em LPAC nada disso é legível sem concessão. | **[a validar com protótipo]**: assim que houver snapshot Vulkan estável. Camadas implícitas de overlay **deveriam** falhar (é desejável que não injetem no jogo), mas o loader deve continuar. Prever `VK_LOADER_LAYERS_DISABLE` para diagnóstico. |
| **Overlays e captura** | Discord overlay, Steam overlay, RTSS/Afterburner e captura de jogo do OBS injetam DLLs. Em AppContainer, a injeção pode falhar por ACL das DLLs do overlay. O OBS tem suporte explícito a jogos UWP (ajusta ACLs da DLL de hook). | Documentar: "captura de janela/tela" do OBS continua funcionando; "captura de jogo" **[a validar]**. Bloqueio de overlays de terceiros é, do ponto de vista de segurança, desejável. |
| **Fontes** | `C:\Windows\Fonts` é legível por `ALL APPLICATION PACKAGES`. Em LPAC, **[a validar]**. Relevante para versões antigas (AWT) e mods com UI Swing (instaladores, telas de erro do Forge). | Testar 1.2.5–1.6 (AWT/applet) e telas de erro do Forge. |
| **Áudio** | Apps UWP usam WASAPI normalmente (o `AudioSrv` faz o broker). O LWJGL 3 traz OpenAL Soft com backend WASAPI. O LWJGL 2 (MC ≤ 1.12) traz OpenAL Soft antigo com DirectSound/WinMM, que no Vista+ são emulados sobre o mesmo pipeline. | **[a validar]**: DirectSound em AppContainer; troca de dispositivo padrão (notificações MMDevice). |
| **Microfone** (mods de voz: Simple Voice Chat, Plasmo Voice) | Em apps empacotadas é a *device capability* `microphone`, sujeita à privacidade do Windows. Para processos Win32 não empacotados em AppContainer, o comportamento do *consent* é **[a validar]**. | Só concedido quando o usuário liga o toggle de microfone da instância. |
| **Named pipes** | Um pipe criado por outro processo só é acessível se a DACL conceder ao SID do AppContainer (e o rótulo de integridade permitir). Ex.: o IPC do Discord (`\\.\pipe\discord-ipc-0`) **não** será acessível, e mods de Rich Presence param de funcionar. | É desejável do ponto de vista de segurança. Oferecer um **proxy de Rich Presence filtrado** no broker (só `SET_ACTIVITY`), em fase posterior. |
| **Loopback** | Bloqueado para AppContainer. O singleplayer integrado usa canal em memória (Netty `LocalChannel` desde 1.7; `MemoryConnection` em 1.3–1.6) e **não** deve depender de loopback. **[a validar]** em 1.2.5 (não tem servidor integrado) e em mods que abrem servidores HTTP locais (mapas web como BlueMap/Dynmap no cliente, debug). "Abrir para LAN" precisa de `privateNetworkClientServer` mais o prompt do firewall. | Documentar quebras; LAN como toggle. |
| **Narrador / TTS** (`com.mojang:text2speech`) | Usa SAPI/COM e leitores de tela. Ativação COM a partir de AppContainer exige que o servidor COM permita apps. **[a validar]** | Acessibilidade: se quebrar, oferecer exceção explícita e documentada. |
| **JIT, CDS, tamanho de páginas** | A JIT precisa de memória executável (não usar ACG). O CDS padrão (`classes.jsa`) é lido do runtime (RO, OK). `-XX:+UseLargePages` exige `SeLockMemoryPrivilege`, ausente no sandbox. | Remover `UseLargePages` dos argumentos padrão no sandbox; avisar se o usuário adicionar. |
| **Crash reports e `hs_err_pid*.log`** | Escritos em `user.dir`/tmp. | Já dentro da instância. `-XX:ErrorFile=<instância>\logs\hs_err_%p.log`. |
| **Fullscreen exclusivo** | `ChangeDisplaySettings` (ver Job UI limits). | Ver §2.1.4. |
| **DPI / escala** | Manifesto de DPI do `javaw.exe` versus processo filho; sem relação com o sandbox. | N/A. |
| **Unidades sem ACL** (FAT32/exFAT, pendrives) e **compartilhamentos de rede** | Volumes sem ACL não têm DACL a verificar. **[a validar com protótipo]**: se um AppContainer consegue ler `E:\` em exFAT. Se conseguir, é **vazamento real**. | Teste de canário obrigatório; se vazar, documentar como risco residual ou bloquear via filtro de minifiltro (fora de escopo inicial). |
| **Captura de tela via GDI** | **[a validar]**: se um processo Low/AppContainer consegue fazer `BitBlt` da tela inteira (`GetDC(NULL)`). A Graphics Capture API moderna exige a capability `graphicsCapture`, mas GDI é legado. | Teste de canário; risco residual documentado. |
| **Keylogging** | UIPI bloqueia hooks e mensagens para janelas de IL maior. `GetAsyncKeyState` e Raw Input com `RIDEV_INPUTSINK` a partir de Low IL/AppContainer: **[a validar com protótipo]**. Há indicações de que o Windows filtra estado de teclado para AppContainer em segundo plano, mas não encontramos documentação oficial. | Teste de canário obrigatório; `JOB_OBJECT_UILIMIT_HANDLES`. |

### 2.3 Como outros projetos resolvem

- **Chromium:** arquitetura broker/target. O processo navegador (broker) não é sandboxed; os alvos rodam com token restrito + Job + desktop alternativo (renderers não criam janelas!) + mitigações + (para alguns serviços) AppContainer/LPAC com capabilities `lpac*`. Interceptação de APIs (`sandbox/win/src/*_interception`) redireciona chamadas negadas ao broker, que aplica política. GPU: token restrito, Low IL, Job; AppContainer para GPU existe como feature desativada por padrão. **O que copiar:** broker com política explícita, capabilities customizadas para pastas compartilhadas, página de diagnóstico (`chrome://sandbox`). **O que não dá para copiar:** desktop alternativo (o jogo precisa de janela visível no desktop interativo) e a interceptação (código C++ grande, acoplado ao Chromium).
- **Firefox:** reutiliza o código de sandbox do Chromium no Windows. Processos de conteúdo usam token restrito + Low IL + Job + *win32k lockdown* (possível porque o conteúdo não desenha janelas). O processo de GPU tem sandbox mais fraco, também por compatibilidade com drivers.
- **Windows Sandbox:** VM leve (Hyper-V, kernel separado, imagem dinâmica do host) com vGPU (WDDM GPU paravirtualization) opcional, senão WARP (software). Excelente isolamento, mas: instância descartável a cada sessão, só Pro/Enterprise/Education (não está no Home), integração de janela inexistente (é um desktop inteiro dentro de uma janela), OpenGL do fabricante dentro do convidado **não** é garantido (o vGPU expõe D3D; ICD OpenGL do host não é projetado no convidado — **[a validar]**), e o **fractureiser já detectava** o usuário `WDAGUtilityAccount` para mudar de comportamento.
- **Win32 App Isolation (Microsoft, preview desde 2023):** AppContainer para apps Win32 empacotadas em MSIX, com capabilities `isolatedWin32-*` e um broker de acesso a arquivos com prompt ao usuário. Valida o conceito "Win32 + AppContainer + broker de arquivos", mas exige empacotamento MSIX do **processo isolado** (o `javaw.exe` + mods, que não controlamos) e continuava em preview no 24H2. Referência de design, não dependência.
- **Codex (OpenAI, 2025):** avaliou AppContainer e o descartou para seu caso (cargas abertas como shells, git e compiladores), optando por usuários locais dedicados + tokens restritos + regras de firewall por usuário, criados por um binário de setup elevado. Lição para nós: **isolamento de rede sem AppContainer exige elevação em algum momento**, e mexer em ACLs de árvores grandes é lento.

### 2.4 Alternativas e componentes avaliados

| Opção | Isolamento | Compatibilidade com MC/GPU | Custo de integração | Licença / distribuição | Veredito |
|---|---|---|---|---|---|
| **AppContainer (Win32 não empacotado)** | Alto (arquivos, registro, rede, objetos) | Médio–alto esperado; OpenGL ICD **[a validar]** | Médio | Nativo | **Camada principal** (perfil Equilibrado). |
| **LPAC** | Muito alto | Baixo–médio (drivers) | Alto (lista de capabilities por driver) | Nativo | **Perfil Estrito experimental**, com detecção automática. |
| **Token restrito + Low IL + Job** | Médio (leitura protegida se SIDs restritivos corretos; sem rede nativa) | Alto (caminho desktop normal) | Médio | Nativo | **Fallback** quando AppContainer quebra a GPU. |
| **Usuário local dedicado** (modelo Codex) | Alto para arquivos (perfil do usuário real inacessível); rede por regra de firewall por usuário | Alto, mas exige conceder ao usuário-sandbox acesso à *window station*/desktop interativo, e o áudio roda na sessão de outro usuário **[a validar]** | Alto (setup elevado, credenciais via DPAPI, ACLs) | Nativo | Alternativa a estudar se AppContainer falhar amplamente. Não é a primeira escolha. |
| **Job Object** | Contenção de recursos, não de acesso | Total | Baixo | Nativo | **Sempre ligado.** |
| **Windows Sandbox** | Muito alto (VM) | Baixo (GPU/OpenGL incerto, sem integração de janela, sessão única, não existe no Home) | Alto (arquivo `.wsb`, pastas mapeadas, ponte de IPC) | Componente do Windows | **Não** para jogar. Possível futuro "Laboratório: abrir mod suspeito numa VM descartável". |
| **Hyper-V + GPU-P** | Muito alto | Baixo (GPU partitioning não suportado oficialmente em clientes, configuração manual) | Muito alto | Nativo (Pro) | Descartado. |
| **Sandboxie-Plus** | Alto (driver de kernel com redirecionamento de FS/registro) | Boa com jogos em geral | **Não embutível**: o core é GPLv3 e o driver precisa de assinatura de kernel que só o mantenedor tem | GPLv3 (incompatível com embutir num binário não GPL); recursos avançados exigem certificado de apoiador | **Não embutir.** Opcional: detectar instalação e oferecer "lançar via Sandboxie" chamando o `Start.exe /box:` como **programa externo** (agregação, não ligação; validar com jurídico). |
| **crate `windows`** (Microsoft) | — | — | Bindings oficiais, completos e mantidos (AppContainer, Job, Security, WFP `Fwpm*`) | MIT/Apache-2.0 | **Base de implementação.** |
| **crate `rappct`** | — | — | Abstração de alto nível para AppContainer/LPAC: perfis, capabilities, lançamento, ACLs, introspecção de token, helpers de isolamento de rede (feature `net`, que **altera estado global do firewall**), diagnóstico. Versão 0.13.x (2025–2026), Rust ≥ 1.90 | Verificar licença no `Cargo.toml` | **Promissora, mas imatura** (0.x, poucos mantenedores, sem histórico de auditoria). Usar como **referência** ou fork auditado; não como dependência crítica sem revisão linha a linha. |
| **Código de sandbox do Chromium** (`sandbox/win`) | — | — | C++ grande, acoplado ao `base/` do Chromium; FFI custosa | BSD-3 | **Referência de design** (políticas, lista de capabilities, mitigações). Não integrar. |
| **crate `gaol`** (Servo) | — | — | Sem implementação Windows relevante; sem manutenção ativa | MPL-2.0 | Descartado. |
| **`birdcage`** (Phylum), **`landlock`**, **`seccompiler`**/**`libseccomp`**, **`extrasafe`** | — | Linux/macOS | Ver §3/§4 | Variadas (verificar licença do `birdcage`) | Relevantes para Linux/macOS. |

### 2.5 Arquitetura recomendada para Windows: camadas com fallback

```
                ┌──────────────────────────────────────────────────────────┐
 Hermes (Medium IL, usuário)                                               │
   ├─ Broker (thread/serviço interno) ─ named pipe com DACL p/ SID instância│
   ├─ Scanner + verificador de integridade (antes de lançar)               │
   └─ Lançador de instância                                                │
        │  cria Job (kill-on-close, 1 processo, memória, UI limits)        │
        │  escolhe NÍVEL (abaixo) e chama CreateProcess* com atributos     │
        ▼                                                                  │
 ┌────────────── javaw.exe (instância X) ─────────────────────────────┐    │
 │ N3 LPAC + caps mínimas + caps customizadas (runtime/libs)  [Estrito]│    │
 │ N2 AppContainer + caps de rede conforme política      [Equilibrado] │    │
 │ N1 Token restrito + SIDs restritivos + Low IL      [Compatibilidade]│    │
 │ N0 Sem isolamento de acesso (só Job + scanner)  [Desligado c/ aviso]│    │
 └─────────────────────────────────────────────────────────────────────┘   │
   Rede: N2/N3 → capabilities + (opcional) filtros WFP por SID de pacote    │
         N1/N0 → só "permitir tudo" (ou filtro WFP por caminho do exe/usuário, com helper elevado)
                └──────────────────────────────────────────────────────────┘
```

Regras:

1. **Job Object em todos os níveis**, inclusive N0.
2. **Uma identidade por instância:** um perfil AppContainer por instância (`Hermes.Instance.<uuid>`), o que garante O-5. Recursos compartilhados via capabilities customizadas.
3. **Seleção de nível:** o usuário escolhe o *perfil* (Estrito/Equilibrado/Desligado). Estrito tenta N3; Equilibrado tenta N2. **Fallback nunca é silencioso:** se o nível escolhido falhar na sonda (§2.6), o Hermes mostra o que falhou e oferece o nível imediatamente inferior **para esta instância e este driver**, lembrando a decisão (chave: `instância + GPU + versão do driver + versão do runtime`). Atualização de driver reabre a sonda.
4. **Natives e runtime fora de alcance de escrita:** extraídos pelo launcher, RO para o jogo.
5. **`mods/` RO por padrão:** impede o padrão fractureiser de reinfecção dentro da instância. Toggle "Permitir que o jogo altere a pasta de mods" com aviso, necessário para alguns auto-updaters.
6. **Manifesto de integridade** (`.hermes/manifest`): hash de todo jar/dll/script em `mods/`, `config/` de scripts (`kubejs/`, `scripts/`) e natives; verificado antes de cada lançamento; diferença inesperada → alerta e quarentena (§6).

Sequência de lançamento ilustrativa (pseudocódigo, não é implementação):

```rust
// Ilustrativo. Nomes de API Win32 reais; tratamento de erro omitido.
let sid = derive_or_create_appcontainer_profile(&format!("Hermes.Instance.{id}"))?; // CreateAppContainerProfile / DeriveAppContainerSidFromAppContainerName
let caps = capabilities_for(policy) // internetClient? privateNetworkClientServer? microphone?
    .chain(derive_capability_sids(["hermesSharedRuntime", "hermesSharedLibs"]));      // DeriveCapabilitySidsFromName
ensure_acls(&instance_dir, &sid)?;                    // SetEntriesInAclW + SetNamedSecurityInfoW (só se divergir)
let job = create_job(JobLimits { kill_on_close: true, active_processes: 1,
                                 job_memory: mem_budget, ui: ui_limits(policy) })?;
let attrs = ProcThreadAttrs::new()
    .security_capabilities(&sid, &caps)               // PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES
    .lpac(policy.strict)                              // ..._ALL_APPLICATION_PACKAGES_POLICY
    .child_process_restricted()                       // ..._CHILD_PROCESS_POLICY
    .job_list(&[job])                                 // ..._JOB_LIST
    .mitigations(MITIGATIONS)                         // ..._MITIGATION_POLICY
    .handle_list(&[stdout_w, stderr_w]);              // ..._HANDLE_LIST
spawn(java_exe, sanitized_args, sandbox_env(&instance_dir), attrs)?;
```

### 2.6 Modo diagnóstico e sondas

**Sonda de compatibilidade** (antes do primeiro lançamento de uma instância num nível novo, e após mudança de driver ou runtime). Cada etapa roda no **mesmo nível de sandbox** do jogo:

1. `java -version` (JVM sobe? JIT ok?).
2. Programa-sonda mínimo nosso (jar assinado pelo Hermes) que: cria janela GLFW invisível, contexto OpenGL (versão máxima e 3.2 core), lê `GL_RENDERER`/`GL_VERSION`, cria contexto Vulkan se aplicável, abre dispositivo OpenAL, grava e lê em `tmp/` e `minecraft/`, e **tenta** ações proibidas (ler `%USERPROFILE%\Documents`, escrever em `HKCU\...\Run`, criar processo, conectar em `1.1.1.1:443` quando a rede deveria estar bloqueada, ler o clipboard quando bloqueado). As tentativas proibidas **devem falhar**: é um autoteste do sandbox, não só da compatibilidade.
3. Resultado: `OK` / `GPU falhou` / `áudio falhou` / `sandbox vazando` (este último bloqueia o lançamento e gera relatório de bug).

**Modo diagnóstico** (toggle por instância, rotulado "para suporte"):

- Liga `-XX:+UsePerfData`, logs verbosos do LWJGL (`-Dorg.lwjgl.util.Debug=true`, `-Dorg.lwjgl.util.DebugLoader=true`), `-Xlog` relevante, `VK_LOADER_DEBUG=error,warn` quando Vulkan.
- Captura stdout/stderr, eventos do Job (processos e limites), códigos de saída e `hs_err`.
- Varre o log por `AccessDeniedException`, `java.nio.file.AccessDeniedException`, `UnsatisfiedLinkError`, `GLFW error 65542/65543`, `Pixel format not accelerated` e correlaciona com caminhos.
- **Limitação honesta no Windows:** não existe API em modo usuário, sem elevação, que entregue "lista de acessos negados ao processo X". Opções: (a) heurística por logs (padrão); (b) opcional, com elevação: sessão ETW de auditoria de objetos/WFP (`FwpmNetEventSubscribe0` para quedas de rede requer privilégios administrativos e auditoria habilitada); (c) instruir o usuário a usar o Process Monitor com filtro pré-montado (exportamos o filtro `.PMF`).
- Gera **pacote de diagnóstico** (zip) sem dados sensíveis: política efetiva, ACLs efetivas da instância (SDDL), versão de SO/driver/GPU, log redigido (tokens removidos).

---

## 3. Linux

### 3.1 Componentes

| Componente | Papel | Observações |
|---|---|---|
| **User namespaces + mount namespace** via **bubblewrap** (`bwrap`) | Visão de sistema de arquivos montada sob medida: só o que é necessário entra (RO/RW) | Precedente forte: o **pressure-vessel** (Steam Linux Runtime) roda **jogos com GPU e áudio** dentro de `bwrap`. Ubuntu 23.10+/24.04 restringe user namespaces não privilegiados via AppArmor (`kernel.apparmor_restrict_unprivileged_userns`); o `bwrap` da distro costuma ter perfil liberado, um `bwrap` embutido nosso **não** teria. **[a validar]** por distro. Usar o `bwrap` do sistema quando existir; empacotar o nosso como fallback. |
| **Landlock** | Controle de acesso a FS e rede **sem privilégios e sem namespaces**, empilhável | ABI 1 (5.13): FS; ABI 4 (6.7): `bind`/`connect` TCP por **porta** (não por IP); ABI 6 (6.12): escopo de sockets UNIX abstratos e sinais; ABIs posteriores (UDP etc. — conferir tabela oficial). Serve como **segunda camada** dentro do `bwrap` e como **camada principal** quando user namespaces estão indisponíveis. Crate `landlock` (mantida pelos autores do Landlock) com degradação por ABI. |
| **seccomp-bpf** | Reduz superfície de syscalls do kernel | Bloquear: `ptrace`, `process_vm_readv/writev`, `kexec_*`, `bpf`, `perf_event_open`, `userfaultfd`, `keyctl`/`add_key`/`request_key`, `mount`/`umount2`/`pivot_root`, `unshare`/`setns` (após o `bwrap`), `io_uring_*` (superfície de exploits recentes; **[a validar]**: a JVM não usa por padrão), `ioctl(TIOCSTI)` (o `bwrap --new-session` também cobre), `personality` com flags perigosas. **Não** bloquear `mprotect(PROT_EXEC)` (JIT) nem `clone3`. Gerar com `seccompiler` (Firecracker) ou `libseccomp`. |
| **cgroups v2** (via `systemd-run --user --scope` quando disponível) | Limites de memória/CPU/PIDs; matar a árvore | `pids.max` substitui o "1 processo" do Job, com ressalva: a JVM usa muitas *threads*, que contam como tarefas. Usar valor alto (ex.: 4096) e bloquear `execve` por outra via (abaixo). |
| **`PR_SET_NO_NEW_PRIVS`**, `--cap-drop ALL`, `--die-with-parent` | Higiene | `bwrap` já cobre. |

**Bloquear processos filhos no Linux:** o seccomp não pode simplesmente bloquear `execve`, porque o próprio `java` é executado pelo `bwrap`. Opções: (a) Landlock `LANDLOCK_ACCESS_FS_EXECUTE` permitindo executar **apenas** o binário `java` do runtime (o que também impede executar binários soltos em pastas graváveis); (b) montar pastas graváveis sem permissão de execução **[a validar]**: o `bwrap` não expõe `noexec` diretamente para binds; (c) filtro seccomp instalado **depois** do `execve` do Java via agente nativo (complexo; evitar). Recomendação: (a).

### 3.2 Montagens (esboço)

```sh
# Ilustrativo — caminhos simplificados.
bwrap \
  --unshare-user --unshare-pid --unshare-ipc --unshare-uts --unshare-cgroup-try \
  ${NET_POLICY_FLAGS}                       `# --unshare-net quando bloqueado (§5.3)` \
  --die-with-parent --new-session --cap-drop ALL \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 --symlink usr/bin /bin \
  --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/localtime /etc/localtime \
  --ro-bind /etc/resolv.conf /etc/resolv.conf --ro-bind /etc/ssl /etc/ssl \
  --ro-bind "$HERMES/passwd.synthetic" /etc/passwd \
  --proc /proc --dev /dev --dev-bind /dev/dri /dev/dri \
  --ro-bind /sys/dev/char /sys/dev/char --ro-bind /sys/devices /sys/devices \
  --tmpfs /tmp --tmpfs "$XDG_RUNTIME_DIR" \
  --ro-bind "$RUNTIME" /hermes/java --ro-bind "$LIBS" /hermes/libraries \
  --ro-bind "$INST/natives" /hermes/natives --ro-bind "$INST/mods" /hermes/game/mods \
  --bind "$INST/minecraft" /hermes/game --bind "$INST/home" /home/player \
  ${DISPLAY_BINDS} ${AUDIO_BINDS} \
  --clearenv --setenv HOME /home/player --chdir /hermes/game \
  --seccomp 3 3<"$SECCOMP_BPF" \
  /hermes/java/bin/java ${SANITIZED_ARGS}
```

Notas:

- **GPU:** Mesa (AMD/Intel) precisa de `/dev/dri/renderD*` (e `card*` em alguns caminhos), `/sys` para o `libdrm` e os arquivos de ICD/EGL/GLVND em `/usr/share`. NVIDIA proprietário: `/dev/nvidia0`, `/dev/nvidiactl`, `/dev/nvidia-modeset`, `/dev/nvidia-uvm`(-tools) e `/proc/driver/nvidia`. Copiar a lógica de descoberta do pressure-vessel.
- **JVM:** precisa de `/proc` (`/proc/self/maps`, detecção de cgroups); `user.name` via `getpwuid`, por isso o `/etc/passwd` sintético; `-Djava.io.tmpdir` dentro da instância.
- **Nunca montar:** `$HOME` real, `~/.local/share/keyrings`, `$XDG_RUNTIME_DIR/bus` (barramento D-Bus de sessão: daria acesso ao **Secret Service**, onde o próprio Hermes guarda o refresh token), `$XDG_RUNTIME_DIR/gnupg`, sockets do `ssh-agent`, `/run/user/*/keyring`.

### 3.3 Display: X11 vs Wayland

- **X11 é um vazamento estrutural:** qualquer cliente X conectado ao servidor pode ler o teclado global (`XQueryKeymap`, XInput2 raw events), capturar a tela de todas as janelas (`XGetImage` na raiz) e injetar eventos (XTEST). Montar o socket X11 do usuário = keylogger e screen grabber em potencial. A extensão X SECURITY (clientes "untrusted") quebra GLX, logo é inviável para jogos.
- **Abstract sockets:** o X11 também escuta em socket abstrato (`@/tmp/.X11-unix/X0`), acessível de qualquer processo que **compartilhe o namespace de rede** do host, mesmo sem bind do arquivo. Mitigação: `--unshare-net` (rede bloqueada ou via proxy, §5.3) ou Landlock ABI 6 `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`.
- **Wayland:** isolamento entre clientes por design (sem keylogging global nem captura de tela sem portal). Montar apenas `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`. O GLFW 3.4 tem backend Wayland. **[a validar com protótipo]**: quais versões do MC/LWJGL usam Wayland nativamente; o MC historicamente roda via XWayland. O Prism oferece "usar GLFW do sistema" como contorno.
- **Recomendação:** (1) Wayland nativo quando a versão suportar (ou via GLFW do sistema, opt-in); (2) senão, **XWayland dedicado por instância** (um servidor X aninhado que só contém a janela do jogo, ex.: `xwayland-satellite` ou Xwayland em modo rootful), para que o jogo só "veja" a si mesmo; (3) X11 do host só no perfil "Desligado", ou com aviso explícito "este modo permite que mods leiam seu teclado em outros apps".

### 3.4 Áudio

- **PipeWire/PulseAudio:** montar o socket `pulse/native` (servido pelo `pipewire-pulse`) dá reprodução **e** gravação (microfone e *monitors*, ou seja, ouvir o áudio de outros apps). O Flatpak `--socket=pulseaudio` tem o mesmo problema.
- **Opções:** (a) socket pulse completo (padrão no Equilibrado, com risco documentado); (b) no Estrito, servidor pulse **dedicado** só com sink de reprodução encaminhado (**[a validar]** com `module-native-protocol-unix` com `auth-cookie` + `module-tunnel-sink`, ou o controle de acesso por cliente do PipeWire/WirePlumber); (c) microfone só com toggle explícito.

### 3.5 Flatpak (Hermes distribuído como Flatpak)

- Dentro do sandbox do Flatpak não é possível criar novos user namespaces (o seccomp do Flatpak bloqueia), então o `bwrap` aninhado não funciona.
- Caminho suportado: **`flatpak-spawn --sandbox`** (subsandbox via portal), com `--sandbox-expose`/`--sandbox-expose-ro` (só aceita nomes dentro de `~/.var/app/<id>/sandbox`; **não** aceita caminhos absolutos arbitrários) e `--no-network`. Os acessos a GPU/display/som herdam das permissões do app. **Implicação:** as instâncias precisariam morar sob `~/.var/app/<id>/sandbox/`. O isolamento **entre instâncias** é mais fraco (a granularidade é o diretório `sandbox`) — **[a validar]**.
- **Landlock e seccomp adicionais funcionam dentro do Flatpak** (são empilháveis e não exigem privilégio). Recomendação: no Flatpak, `flatpak-spawn --sandbox` + Landlock por instância dentro do subsandbox.
- O Flatpak expõe o portal `org.freedesktop.portal.OpenURI` e o de arquivos, úteis para o broker.

### 3.6 Observabilidade

- seccomp `SECCOMP_RET_LOG`/`SECCOMP_RET_ERRNO` com contagem via `SECCOMP_RET_USER_NOTIF` no modo diagnóstico (o launcher recebe a notificação e registra).
- Landlock: kernels recentes têm integração com o subsistema de auditoria **[a validar]** (requer `auditd`/root para ler). Sem isso, heurística por log (`EACCES`).

---

## 4. macOS

### 4.1 Opções

| Opção | Situação | Avaliação |
|---|---|---|
| **`sandbox-exec` / `sandbox_init` com perfil SBPL** | `sandbox-exec` está marcado como deprecado desde ~10.8, mas continua funcional nas versões atuais e é usado por Chromium (Seatbelt, via `sandbox_init_with_parameters`), Bazel, Nix e ferramentas de agentes de código | **Recomendado**, aceitando o risco de remoção futura (§9.4). |
| **App Sandbox** (entitlement `com.apple.security.app-sandbox`) | Oficial e suportado | **Inadequado:** o sandbox é do **app inteiro**; filhos herdam o *mesmo* sandbox (`com.apple.security.inherit`), sem política por instância; o próprio launcher ficaria restrito. |
| VM (Virtualization.framework) | Sem aceleração 3D adequada para OpenGL do jogo | Descartado. |

### 4.2 Perfil SBPL (esboço)

```scheme
; Ilustrativo — perfil gerado por instância, parâmetros via -D.
(version 1)
(deny default)
(import "system.sb")                          ; base mínima da Apple (bibliotecas do sistema)
(allow process-exec (literal (param "JAVA_BIN")))
(allow process-fork)                           ; a JVM não precisa; avaliar remover [a validar]
(allow file-read* (subpath (param "RUNTIME")) (subpath (param "LIBS")) (subpath (param "INST_RO")))
(allow file-read* file-write* (subpath (param "INST_RW")) (subpath (param "TMP")))
(allow iokit-open (iokit-user-client-class "IOSurfaceRootUserClient" "AGXDeviceUserClient")) ; GPU — lista exata [a validar]
(allow mach-lookup (global-name "com.apple.windowserver.active") (global-name "com.apple.audio.audiohald"))
(allow network-outbound (remote ip "*:*"))     ; só no perfil "permitir tudo"
```

Pontos práticos:

- A JVM precisa de `-XstartOnFirstThread` (LWJGL 3/GLFW). OpenGL no macOS está deprecado; o MC migra para Vulkan via camada de tradução (MoltenVK). As permissões de IOKit/Mach para Metal precisam ser descobertas empiricamente: o log de violações fica no *unified log* (`log stream --predicate 'sender == "Sandbox"'`), legível sem root. **Bom para o modo diagnóstico.**
- **Rede no SBPL:** os filtros de host remoto aceitam essencialmente `*` ou `localhost` (não IPs arbitrários). Allowlist por servidor exige proxy (§5.3) ou NetworkExtension (entitlement especial; fora de escopo).
- **TCC (privacidade):** permissões de microfone, câmera, gravação de tela e acessibilidade são atribuídas ao **processo responsável**, normalmente o app que lançou (Hermes). Se o usuário der ao Hermes "Gravação de Tela" ou "Acessibilidade", o jogo pode herdar. **Regra:** o Hermes nunca pede essas permissões. O microfone sim, só se algum perfil de instância precisar, e o prompt aparecerá como "Hermes".
- Keylogging: `CGEventTap` exige permissão de Monitoramento de Entrada (TCC); sem ela, bloqueado. Bom.
- Assinatura/notarização: o runtime Java baixado precisa ser assinado ou ter a quarentena removida pelo launcher; com Hardened Runtime no Java seriam necessários entitlements de JIT (`com.apple.security.cs.allow-jit`). Os runtimes de terceiros (Temurin/Zulu) já trazem isso.

---

## 5. Broker, IPC e política de rede

### 5.1 Princípios

- O broker é parte do processo do Hermes (Medium IL) e **trata toda mensagem do jogo como entrada hostil**: parsers estritos, limites de tamanho, rate limiting, sem `serde` de tipos polimórficos e sem caminhos vindos do jogo sem canonicalização.
- **Nenhuma operação do broker concede capacidade nova permanente sem o usuário.** Operações sensíveis exigem confirmação na UI do Hermes (fora do jogo, numa janela que o jogo não controla — UIPI/Job HANDLES impedem cliques sintéticos **[a validar]**).
- O broker **não é necessário para o jogo funcionar.** Sem ele, perdem-se conveniências (abrir link, abrir pasta).

### 5.2 Transporte e "shim"

**Transporte:**

- **Windows:** named pipe com nome aleatório por sessão, criado pelo Hermes com DACL concedendo `GENERIC_READ|GENERIC_WRITE` **somente** ao SID da instância (e ao usuário), rótulo de integridade Low no SACL (`S:(ML;;NW;;;LW)`) para o cliente Low poder escrever, `nMaxInstances = 1`, verificação do PID do cliente com `GetNamedPipeClientProcessId` (tem que pertencer ao Job da instância). O Java abre pipes por caminho (`\\.\pipe\...`) com `RandomAccessFile`/`FileChannel` sem JNI. Nome e segredo de sessão passados por variável de ambiente.
- **Linux:** socket UNIX montado dentro do `bwrap` (`--bind`) ou fd herdado; `SO_PEERCRED` para verificar o PID.
- **macOS:** socket UNIX numa pasta liberada no perfil.
- **Protocolo:** mensagens enquadradas por tamanho, schema fixo e versionado (ex.: CBOR ou JSON com schema estrito), tamanho máximo de 64 KiB.

**Shim no jogo (`hermes-shim.jar`, via `-javaagent`):** o jogo não sabe que existe broker. O shim, um agente Java nosso (assinado e com hash verificado), intercepta pontos conhecidos e os converte em chamadas ao broker:

- Abrir URL: `java.awt.Desktop.browse`, `net.minecraft.Util$OS.openUri`/`openUrl` (nomes variam por versão/mapeamento), `org.lwjgl.Sys.openURL` (LWJGL 2), `ProcessBuilder`/`Runtime.exec` com `rundll32 url.dll,FileProtocolHandler`, `explorer`, `xdg-open`, `open`.
- Abrir pasta (`screenshots`, `resourcepacks`, `saves`), que hoje dispara processo filho → broker abre no Explorer/Finder.
- Clipboard (`GLFW.glfwSetClipboardString`/`glfwGetClipboardString` via bindings Java do LWJGL; `Toolkit.getSystemClipboard` no LWJGL 2), quando a política exigir mediação.

> **O shim é conveniência, não fronteira.** Código malicioso pode ignorá-lo, chamar o broker direto (e só obtém o que a política do broker permite) ou chamar a API nativa direto (e esbarra no sandbox de SO). Toda verificação acontece no broker.

**Operações do broker (v1):**

| Operação | Política padrão | Validação |
|---|---|---|
| `OpenUrl{url}` | Equilibrado: abre direto se o domínio estiver numa lista de confiança (minecraft.net, modrinth.com, curseforge.com, github.com…); senão, pergunta. Estrito: sempre pergunta. | Só `http`/`https`; sem credenciais na URL; tamanho ≤ 2 KiB; diálogo mostra o **domínio real** destacado (IDN em punycode). Rate limit: 3 diálogos/min, depois silencia e registra alerta. |
| `OpenInstanceFolder{rel}` | Permitido | `rel` canonicalizado dentro de `minecraft/`; nunca segue *junctions*/symlinks para fora. |
| `ClipboardWrite{text}` | Equilibrado: permitido + toast discreto "Copiado pelo jogo"; Estrito: permitido só com o jogo em foco e texto ≤ 4 KiB | Detecta padrões de endereço de carteira e **alerta** se o texto copiado parecer endereço cripto e diferir do que o usuário tinha selecionado (defesa contra *clipper*; heurística). |
| `ClipboardRead` | Equilibrado: permitido com jogo em foco; Estrito: só após Ctrl+V real (detectado pelo broker, que é o dono do foco? **[a validar]**) | Nunca entrega formatos de arquivo (`CF_HDROP`): só texto. Mitiga o truque de "atalho malicioso no clipboard" do fractureiser. |
| `Notify{title, body}` | Permitido, com rate limit | Texto puro. |
| `DiscordActivity{...}` (fase 2) | Desligado por padrão | Proxy para o IPC do Discord, só `SET_ACTIVITY`, campos sanitizados. |
| `ImportFile{kind}` (fase 3) | Pergunta sempre | O broker abre o seletor de arquivos nativo **fora** do sandbox e copia o arquivo escolhido para dentro da instância (ex.: schematic do Litematica, skin). |

**Screenshots** não precisam de broker: são salvos em `minecraft/screenshots/`. "Abrir pasta de screenshots" e "Copiar última screenshot" são ações da UI do Hermes.

#### 5.2.1 Clipboard: decisão por perfil

- **Desligado:** acesso direto.
- **Equilibrado:** acesso direto do jogo ao clipboard (sem `UILIMIT_*CLIPBOARD`) + monitoramento pelo Hermes (`AddClipboardFormatListener`) para alertar sobre trocas suspeitas enquanto o jogo está em foco.
- **Estrito:** `JOB_OBJECT_UILIMIT_READCLIPBOARD | WRITECLIPBOARD` no Windows (sem montar portal/X11 compartilhado no Linux); o shim media via broker. Se o shim não reconhecer a versão, copiar/colar no jogo para de funcionar, e a UI avisa.

### 5.3 Política de rede por instância

Três modos na UI: **Permitir tudo**, **Somente servidores da lista**, **Bloquear** (offline/singleplayer). Ortogonais: **LAN** (padrão desligado) e **localhost** (sempre desligado, salvo exceção avançada).

Endpoints que o jogo precisa mesmo em "Somente servidores da lista" (*allowlist* implícita, mantida pelo Hermes e atualizável): `sessionserver.mojang.com` (join), `api.minecraftservices.com` (certificados de chat assinado, perfil, blocklist), `textures.minecraft.net` (skins), `pc.realms.minecraft.net` (Realms, toggle), endpoints de telemetria (preferimos **bloquear**). Assets e bibliotecas são baixados pelo **launcher**, não pelo jogo.

| SO | Bloquear | Permitir tudo | Somente lista |
|---|---|---|---|
| **Windows N2/N3 (AppContainer)** | Não conceder capabilities de rede. **Sem elevação.** | `internetClient` (+ `privateNetworkClientServer` se LAN). **Sem elevação.** | **WFP**: filtros nas camadas `FWPM_LAYER_ALE_AUTH_CONNECT_V4/V6` (e `ALE_AUTH_RECV_ACCEPT` para LAN) com condição `FWPM_CONDITION_ALE_PACKAGE_ID` (`FWP_SID` = SID da instância): bloqueio por padrão + permissões por `FWPM_CONDITION_IP_REMOTE_ADDRESS`/`_PORT`. Sublayer própria; bloqueio vence permissão entre sublayers. Preferir sessão **dinâmica** (`FWPM_SESSION_FLAG_DYNAMIC`: filtros somem se o processo dono morrer). **Exige privilégio administrativo** para `FwpmFilterAdd0` → **serviço auxiliar elevado** instalado opcionalmente (§9.5). |
| **Windows N1/N0** | Regra de firewall por caminho do executável (o `javaw.exe` do runtime *da instância*, cópia por instância) — exige elevação | Padrão | WFP por `FWPM_CONDITION_ALE_APP_ID` (caminho do exe) + serviço elevado |
| **Linux** | `bwrap --unshare-net` (só loopback interno). **Sem root.** | Compartilhar o namespace de rede do host (+ Landlock ABI 6 para bloquear sockets abstratos do host) | Namespace de rede isolado + **proxy em espaço de usuário do Hermes** como única saída: (a) pilha TCP/IP de usuário (estilo `slirp4netns`/`pasta`) com filtro por destino; ou (b) só loopback interno + `-DsocksProxyHost` apontando para um socket encaminhado ao Hermes (Java respeita SOCKS para sockets TCP; o que ignorar o proxy simplesmente não tem rota). **Sem root.** UDP (voz) precisa de (a). |
| **macOS** | SBPL `(deny network*)` | `(allow network-outbound)` | SBPL só permite `localhost` + proxy SOCKS/HTTP do Hermes em `localhost:<porta>`; o jogo é configurado com `-DsocksProxyHost`. Conexões diretas são negadas pelo kernel, então o proxy é a única saída. |

Cuidados:

- **Hostnames → IPs:** WFP filtra IP, não nome. O Hermes resolve os hosts da lista (incluindo registros SRV `_minecraft._tcp`), reaplica filtros quando o TTL expira, e trata CDNs (Mojang usa CDN) com faixas mantidas pelo Hermes. Proxies (Linux/macOS) filtram por nome via SNI/destino SOCKS, o que é mais preciso.
- **DNS:** em AppContainer, a resolução passa pelo serviço `Dnscache` e funciona com `internetClient`. No Linux com proxy SOCKS, usar resolução remota (`socksProxyVersion=5` com nomes não resolvidos) **[a validar]** com a pilha de rede do MC (Netty resolve localmente em algumas versões).
- **Voz (UDP):** Simple Voice Chat/Plasmo usam UDP para o mesmo host do servidor (porta configurável). O modo lista precisa aceitar "mesmo host do servidor, UDP, porta X".
- **Exfiltração residual:** com "Permitir tudo", um mod pode exfiltrar o que ele **vê** (dados da instância + token de sessão). Isso é deliberadamente aceito e explicado na UI.

---

## 6. Defesa em profundidade fora do sandbox

Executada pelo launcher **antes** de lançar (e ao importar/atualizar mods). Nada disso substitui o sandbox: é detecção, que reduz a chance de o usuário rodar algo conhecido e dá contexto aos alertas.

### 6.1 Pipeline

```
download/import ─► hash (SHA-1, SHA-512, murmur2 CF) ─► reputação (Modrinth/CF) ─► blocklist
               ─► scanner estático ─► veredito ─► (ok | aviso | quarentena) ─► manifesto de integridade
pré-lançamento ─► verificar manifesto (rápido; só re-escaneia o que mudou)
```

### 6.2 Verificação de proveniência

- **Modrinth:** `GET /v2/version_file/{hash}?algorithm=sha1|sha512` e o lote `POST /v2/version_files` devolvem a versão publicada correspondente ao arquivo **idêntico**. **CurseForge:** *fingerprint* MurmurHash2 (variante que ignora espaços em branco) em `POST /v1/fingerprints` (requer chave de API do CurseForge para o Hermes).
- Resultado: `publicado` (projeto, autor, data), `desconhecido` (arquivo manual, build local, fork) ou `removido/retirado`.
- **Limitação:** o fractureiser estava **publicado**. Proveniência responde "este é o arquivo oficial?", não "este arquivo é seguro?". Usar como **sinal**: um jar "desconhecido" com o mesmo `modid` de um mod popular é altamente suspeito (*typosquatting*/reempacotamento).

### 6.3 Lista de bloqueio

- Feed assinado (Ed25519) mantido pelo Hermes, atualizado diariamente, agregando: hashes de incidentes (ex.: os SHA-1 de stage 1/2/3 e dos mods infectados publicados pela investigação do fractureiser), takedowns do Modrinth/CurseForge (versões removidas por malware), IOCs de rede (IPs/domínios de C2 conhecidos, usados também como bloqueio na política de rede), regras YARA-like da comunidade.
- Compatível com listas públicas da comunidade (ex.: o trabalho do MMPA, Minecraft Malware Prevention Alliance) **[a validar]**: formato e licença.

### 6.4 Scanner estático de jars (bytecode)

Implementação em Rust lendo o zip e o *constant pool*/bytecode das classes (sem executar nada; existem crates de parsing de classfile; avaliar `cafebabe`/`classfile-parser` **[a validar]**), com limites anti-zip-bomb (tamanho descompactado, número de entradas, profundidade de jars aninhados `META-INF/jars`/`jarjar`).

Regras iniciais (cada uma com peso; o veredito é a soma, e as regras "fortes" vão direto para quarentena):

| ID | Regra | Força | Base |
|---|---|---|---|
| R-FRAC-0 | Método estático com nome `_` + 32 hex chamado do `<clinit>` **e** `new String(new byte[]{...})` **e** `URLClassLoader` | **Forte** | Stage 0 do fractureiser |
| R-FRAC-IOC | Strings/IPs de IOCs (`85.217.144.130`, `107.189.3.101`, `files-8ie.pages.dev`, `skyrage.de`, `neko.run`, `dev/neko/nekoclient`, `WDAGUtilityAccount`, `retrieveMSACredentials`) | **Forte** | IOCs publicados |
| R-CL-REMOTE | `java/net/URLClassLoader` ou `defineClass` com bytes vindos de rede (`URL.openStream`/`HttpClient` no mesmo método ou fluxo) | Média | Padrão loader |
| R-B64-EXEC | `Base64.getDecoder().decode` alimentando `defineClass`/`ClassLoader`/`MethodHandles.Lookup.defineClass` | Média–forte | Payload embutido |
| R-REFL-OBF | `Class.forName`/`getDeclaredMethod`/`invoke` com nomes construídos a partir de arrays de bytes/char, XOR ou `StringBuilder.reverse` | Média | Ofuscação de chamadas |
| R-PROC | `ProcessBuilder`/`Runtime.exec` (mods legítimos raramente precisam) | Baixa–média | Execução de estágios |
| R-PERSIST | Strings `CurrentVersion\Run`, `Startup`, `schtasks`, `systemd/user`, `LaunchAgents`, `crontab` | Forte | Persistência |
| R-STEAL | Strings de caminhos de dados sensíveis: `Local State`, `Login Data`, `Cookies`, `leveldb` + `discord`, `tdata`, `wallet.dat`, `Exodus`, `accounts.json` + `PrismLauncher`, `launcher_accounts`, `.minecraft/launcher_profiles` | **Forte** em combinação | Stealers |
| R-TOKEN | Leitura de `--accessToken`/`session`/`getSession().getAccessToken()` combinada com HTTP de saída para domínio não-Mojang (`discord.com/api/webhooks`, `pastebin`, `ngrok`, IP literal) | **Forte** | Stealers de sessão |
| R-NATIVE | `.dll`/`.so`/`.dylib`/`.jnilib` dentro do jar (inclusive aninhados) | Informativa → média se não for de mod conhecido | `hook.dll` do fractureiser; também mods legítimos |
| R-DESER | `ObjectInputStream.readObject` em classes que tratam pacotes de rede | Média (vulnerabilidade, não malware) | BleedingPipe |
| R-OBF-HEAVY | Ofuscador comercial detectado (Allatori, ZKM, Stringer…), entropia anômala de strings | Baixa (muitos mods legítimos ofuscam) | Contexto |
| R-MISMATCH | `modid` igual ao de um projeto conhecido mas hash não publicado | Média–forte | Reempacotamento |
| R-JVMARGS | Modpack define `-XX:OnError`, `-XX:OnOutOfMemoryError`, `-javaagent`, `-agentpath`, `-Djava.library.path` fora da instância, `-Xbootclasspath` | **Forte** (removidos automaticamente, usuário avisado) | Execução via JVM |

Também escanear: `kubejs/`, `scripts/` (CraftTweaker), `config/` de mods que executam scripts (busca de `java.lang.Runtime`, `Java.type(` etc. **[a validar]** por engine).

### 6.5 Quarentena e resposta

- **Quarentena:** mover o arquivo para `%LOCALAPPDATA%\Hermes\quarantine\<sha256>.bin` (renomeado, sem extensão `.jar`, ACL somente do launcher), registrar metadados e remover do manifesto da instância. Restauração só pela UI, com confirmação dupla.
- **Detecção pós-execução:** se o manifesto mostrar jar alterado entre sessões (com `mods/` RO, isso indica falha do sandbox ou ação do usuário), alerta crítico.
- **Varredura de higiene opcional** (fora da instância, sob demanda): verifica IOCs conhecidos de persistência (chave `Run` com `java`/`javaw` + jar oculto, tarefa `MicrosoftEdgeUpdateTaskMachineVM`, `libWebGL64.jar`, `.ref`), ajudando usuários que já foram infectados **antes** de usar o Hermes. Somente leitura; recomenda ferramentas de remoção.

### 6.7 Pacotes de recursos (server packs e manuais)

Pacotes de recursos são "dados", mas são lidos por parsers nativos (FreeType para fontes TTF/OTF, decodificadores de imagem e áudio, compilador GLSL do driver para core shaders). Um arquivo malformado pode virar execução de código nativo, como no Minecraft2Shell. Defesas, da mais forte para a mais fraca:

1. **Sandbox de SO (contenção):** o exploit roda dentro do AppContainer + Job Object: não lê navegador/credenciais, não escreve fora da instância, **não cria processos filhos** (o estágio típico é baixar e executar um `.exe`/PowerShell, o que falha com `JOB_OBJECT_LIMIT_ACTIVE_PROCESS = 1`) e a rede segue a política da instância. Cada bloqueio vira evento no relatório.
2. **Avisos de vulnerabilidade por versão:** feed assinado (o mesmo da §6.3) mapeia `versão do jogo → vulnerabilidades conhecidas`. Para uma versão afetada, o Hermes: (a) muda o padrão de `acceptTextures` dos servidores da instância para **Desativado** (campo do `servers.dat`), mostrando o motivo; (b) exibe banner na instância com link para a correção; (c) no perfil Estrito, mantém desativado independentemente do feed.
3. **Escaneamento de packs:** packs instalados manualmente (`resourcepacks/`) passam pelo scanner antes do lançamento; os baixados pelo jogo (`downloads/` / `server-resource-packs/`, conforme a versão) são escaneados **entre sessões** e ao detectar arquivo novo. Regras: fontes TTF/OTF presentes (sinal informativo; tabelas malformadas ou tamanhos anômalos → forte), `font/*.json` referenciando fontes externas, entradas com *path traversal* (`../`), zip bomb, arquivos executáveis/nativos dentro do pack, core shaders (`assets/minecraft/shaders/core`) incomuns. Hash de packs maliciosos conhecidos entra na blocklist.
4. **Privacidade (TrackPack):** cache de server packs é por instância (já isolado pela estrutura de pastas); opção "Limpar cache de pacotes de servidor ao sair" para quem alterna contas na mesma instância.

Limitação: o jogo baixa e carrega o server pack **durante** a sessão; o launcher não consegue analisá-lo antes do primeiro carregamento. Por isso a camada 1 é a que efetivamente protege, e a 2 reduz a exposição.

---

## 7. Tokens de sessão

### 7.1 Situação

- A cadeia de autenticação é: MSA (OAuth, *refresh token* de longa duração) → Xbox Live → XSTS → `login_with_xbox` → **access token do Minecraft** (JWT, `expires_in` de 86400 s ≈ 24 h, conforme documentado pela comunidade em wiki.vg/minecraft.wiki; ler `expires_in` da resposta, sem fixar valor).
- O jogo exige esse access token em `--accessToken` (versões modernas) ou `--session`/argumento posicional (versões antigas). Ele é usado para `join` no `sessionserver`, certificados de chat assinado (1.19+), atributos de perfil e Realms.
- **Um mod malicioso SEMPRE consegue ler o token**: ele está na linha de comando, em `Minecraft.getInstance().getUser()` e na memória. Com ele, durante a validade, o atacante pode entrar em servidores como a vítima e chamar APIs de `api.minecraftservices.com`, incluindo **alterar skin/capa e, se elegível, o nome do perfil**.

### 7.2 Regras não negociáveis

1. **O refresh token MSA e os tokens Xbox/XSTS nunca entram no sandbox** (nem em argumento, nem em variável de ambiente, nem em arquivo da instância).
2. Armazenamento: keyring do SO (Windows Credential Manager / DPAPI; Secret Service no Linux; Keychain no macOS), acessado só pelo processo do Hermes. **Testes de canário** (§9.2) devem provar que, de dentro do sandbox, `CredEnumerate`/`CredRead` e o acesso ao Secret Service falham. **[a validar]**: comportamento do Credential Manager para AppContainer; no Linux o barramento de sessão simplesmente não é montado.
3. O access token é **obtido na hora do lançamento**, nunca reutilizado se faltar pouco para expirar (ex.: renovar se restar < 6 h), e **nunca gravado em disco** nem em log (redação obrigatória em toda saída: logs do launcher, logs do jogo capturados, relatórios de crash, pacote de diagnóstico).
4. A linha de comando do jogo não é legível por processos sandboxed de outras instâncias (AppContainer não abre processos fora do container). Processos comuns do mesmo usuário conseguem ler (via PEB/WMI), um risco que já existia em todos os launchers.
5. Contas offline/demo não recebem token.

### 7.3 Mitigações adicionais

| Mitigação | Efeito | Custo / maturidade |
|---|---|---|
| **Rede "Bloquear" ou "Somente lista"** | Token roubado não sai da máquina (exceto via servidores permitidos). | Disponível nas fases de rede. |
| **Encerrar a sessão após o jogo** | Não existe endpoint público para revogar só o token do Minecraft **[a validar]**. Não depender disso. | — |
| **Proxy de autenticação no broker ("token cego")** | O jogo recebe um token **fictício**. As chamadas do authlib vão para o broker, que injeta o token real **apenas** em endpoints de uma allowlist (`join`, `certificates`, `attributes`, `blocklist`, `privileges`) e nega mudança de nome/skin. Em 1.16+ o authlib aceita hosts alternativos por propriedades de sistema (`minecraft.api.auth.host`, `.account.host`, `.session.host`, `.services.host`, documentadas por projetos de servidores de autenticação como Drasl e authlib-injector). | **Fase 4, experimental.** Obstáculos: (a) no Windows, AppContainer não alcança loopback sem isenção (elevação) → transporte por named pipe via shim, em vez de HTTP para `localhost`; (b) versões < 1.16 não têm as propriedades → patch via agente (estilo authlib-injector) **[a validar]**; (c) o `hasJoined` do servidor continua validando normalmente, porque o broker fez o `join` real; (d) mods que chamam APIs da Mojang por conta própria com o token (ex.: alguns gerenciadores de skin) quebram, o que é o objetivo. |
| **Detecção** | O scanner (R-TOKEN) sinaliza fluxos "token → HTTP não-Mojang". | Heurística. |
| **Educação na UI** | Explicar que "Permitir tudo" + mod malicioso = risco de sequestro de sessão por até 24 h; o que fazer (trocar senha MSA não revoga o JWT já emitido; acompanhar a conta). | Barato. |

---

## 8. UX de permissões e relatórios

### 8.1 Configurações da instância → aba "Segurança"

```
┌ Segurança da instância "ATM10" ───────────────────────────────────────────┐
│ Perfil de isolamento                                                       │
│  ( ) Estrito      Máximo isolamento. Pode não funcionar com alguns drivers  │
│  (•) Equilibrado  Recomendado. O jogo só vê os arquivos desta instância.    │
│  ( ) Desligado    ⚠ Mods terão acesso aos seus arquivos, navegadores e      │
│                     contas. Use só se o jogo não abrir de outra forma.     │
│  Estado: ● Ativo — AppContainer (N2) · sonda OK em NVIDIA 5xx.xx  [Detalhes]│
│                                                                            │
│ Rede                                                                       │
│  (•) Permitir tudo   ( ) Somente servidores da lista   ( ) Bloquear        │
│      Lista: mc.hypixel.net, play.exemplo.com.br        [Editar lista]      │
│  [ ] Rede local (LAN) — necessário para "Abrir para LAN"                    │
│                                                                            │
│ Dispositivos e integração                                                  │
│  [ ] Microfone (mods de voz: Simple Voice Chat, Plasmo Voice)              │
│  [x] Área de transferência  ( ) só com o jogo em foco  (•) livre           │
│  [x] Abrir links no navegador (pedir confirmação para sites desconhecidos) │
│  [ ] Discord Rich Presence (via Hermes, apenas status)                     │
│                                                                            │
│ Pastas extras (o jogo verá estas pastas)                       [+ Adicionar]│
│  📁 D:\Schematics   somente leitura ▾                          [Remover]   │
│                                                                            │
│ Avançado ▸  [ ] Permitir que o jogo altere a pasta de mods                  │
│             [ ] Modo diagnóstico (logs detalhados para suporte)            │
│             [ ] Fullscreen exclusivo (permite mudar resolução do monitor)  │
│             Memória máxima do processo: automático (Xmx + margem)          │
└────────────────────────────────────────────────────────────────────────────┘
```

Diretrizes:

- **Padrão = Equilibrado** para toda instância nova. "Desligado" exige confirmação com texto explícito, e a instância passa a exibir um selo ⚠ na lista principal.
- Adicionar pasta extra usa o seletor nativo (fora do sandbox). Proibir, com mensagem, montar: raiz de disco, perfil do usuário inteiro, `AppData`, pastas de navegadores, pasta do Hermes. Padrão: **somente leitura**.
- Mudanças de permissão só valem no próximo lançamento (mostrar "Reinicie a instância para aplicar").
- Importar modpack que pede permissões (ex.: manifesto declara "precisa de microfone") → tela de revisão de permissões, ao estilo de instalação de app.
- Linguagem sem jargão: "AppContainer"/"LPAC" só em "Detalhes".

### 8.2 Relatório e alertas do sandbox

**Toast durante o jogo** (canto, não modal, fora da janela do jogo): "🛡 Hermes bloqueou uma tentativa de *iniciar outro programa* na instância ATM10. [Ver detalhes]". Alertas críticos (ex.: assinatura forte encontrada, manifesto alterado) aparecem como modal no launcher.

**Tela "Relatório de segurança" (por instância e global):**

```
┌ Relatório de segurança — ATM10 ──────────────────── últimos 7 dias ▾ ─────┐
│ ● 2 críticos  ● 5 avisos  ● 31 informativos                [Exportar]     │
│                                                                            │
│ CRÍTICO  hoje 21:04  Processo filho bloqueado                              │
│          javaw.exe tentou iniciar um novo processo (limite do Job).        │
│          Possível origem: mods/fastchest-2.1.jar (regra R-PROC)            │
│          [Colocar mod em quarentena] [Ignorar nesta instância]             │
│ CRÍTICO  hoje 21:03  Conexão bloqueada → 85.217.144.130:8080               │
│          Endereço consta na lista de ameaças (fractureiser)                │
│ AVISO    ontem      Link aberto: https://modrinth.com/... (permitido)      │
│ AVISO    ontem      Acesso negado: C:\Users\…\Documents (via log do jogo)  │
│ INFO     ontem      Sessão iniciada: Equilibrado / N2 / rede: lista        │
└────────────────────────────────────────────────────────────────────────────┘
```

- **Fontes de evento por SO:** Job (processos e memória), WFP/proxy (rede, quando o modo lista/serviço estiver ativo), broker (todas as solicitações), scanner/manifesto, heurística de logs (acessos negados). Cada evento mostra a **fonte e o grau de certeza** ("detectado pelo sistema" vs. "inferido do log").
- **Atribuição a mod:** o SO não sabe qual mod fez o quê (tudo é `javaw.exe`). Exibir só "possível origem" (correlação com regras do scanner e stack traces no log), nunca culpar um mod com certeza.
- Eventos ficam em banco local; retenção de 30 dias; exportável (redigido) para suporte.

---

## 9. Plano de implementação, testes, riscos e decisões em aberto

### 9.1 Fases

| Fase | Entregas | Critério de saída |
|---|---|---|
| **F0 — Spikes (2–4 semanas)** | Protótipos descartáveis em Rust (`windows` crate): (a) JVM + LWJGL3 + OpenGL em AppContainer, LPAC e token restrito, em NVIDIA, AMD e Intel; (b) LWJGL2/MC 1.8.9 e 1.12.2; (c) áudio WASAPI/DirectSound; (d) ACLs por capability customizada; (e) teste de vazamentos (exFAT, `BitBlt` da tela, `GetAsyncKeyState`, Credential Manager); (f) Vulkan (snapshot 26.2). Avaliação de código do `rappct`. | Matriz preenchida; decisão N2 vs. N1 como padrão. |
| **F1 — MVP Windows** | Job Object; N2 (AppContainer) e N1 (token restrito); perfis Equilibrado/Desligado; ACLs; layout de pastas; natives pré-extraídos; `mods/` RO; sanitização de JVM args; manutenção do token (§7.2); sonda + modo diagnóstico básico; rede Permitir/Bloquear (capabilities). | Lança 1.8.9, 1.12.2, 1.20.1, 1.21.x e a versão atual nas três GPUs no N2, ou com fallback documentado. Canários passam. |
| **F2 — Defesa em profundidade** | Scanner (regras §6.4), proveniência Modrinth/CF, blocklist assinada, quarentena, manifesto de integridade, relatório de segurança v1. | Detecta 100% das amostras do corpus de testes (fractureiser stage 0 reconstruído, amostras públicas) sem falsos positivos nos 500 mods mais baixados. |
| **F3 — Broker + shim** | Named pipe, `hermes-shim.jar`, OpenUrl/OpenFolder/Clipboard/Notify, toasts. | Botões "abrir link/pasta" funcionam em 1.8.9 → atual. |
| **F4 — Rede avançada e Estrito** | Serviço auxiliar elevado opcional (WFP); modo "Somente lista"; perfil Estrito (N3/LPAC) com detecção por driver; proxy de autenticação (experimental). | Modo lista bloqueia tudo que não está na lista (teste de canário) e não quebra multiplayer/voz. |
| **F5 — Linux** | `bwrap` + Landlock + seccomp + cgroups; Wayland/XWayland dedicado; áudio; Flatpak (`flatpak-spawn --sandbox` + Landlock); rede por namespace + proxy. | Mesma matriz em Mesa (AMD/Intel) e NVIDIA proprietário; GNOME/KDE Wayland e X11. |
| **F6 — macOS** | Perfil SBPL gerado; proxy de rede; diagnóstico pelo unified log. | Apple Silicon + Intel; MC com OpenGL e Vulkan/MoltenVK. |

### 9.2 Matriz de testes

**Eixos:**

- **Versões do MC** (amostra representativa, não todas):
  - Legado LWJGL 2: **1.2.5** (sem servidor integrado, launch legado), **1.5.2**, **1.6.4** (transição de launcher), **1.7.10** (Forge legado, Log4j), **1.8.9** (PvP), **1.12.2** (Forge clássico, último LWJGL 2).
  - LWJGL 3: **1.13.2**, **1.16.5** (último Java 8; propriedades de authlib), **1.17.1** (Java 16/17), **1.18.2**, **1.20.1** (Forge/Fabric populares), **1.20.6** (Java 21), **1.21.x** (atual estável do ciclo antigo), **26.x** (numeração anual; **26.2+ com Vulkan**), snapshot mais recente.
  - Loaders: Vanilla, Forge, NeoForge, Fabric, Quilt; OptiFine; Sodium/Iris (shaders); modpacks grandes (ATM, Prominence, GTNH em 1.7.10).
- **Java:** 8 (Temurin e Zulu), 17, 21, **25** (LTS; **[a validar]** quais versões 26.x a exigem), incluindo GraalVM e OpenJ9 como "melhor esforço".
- **GPU/driver:** NVIDIA (Turing e posteriores, driver Game Ready atual e o anterior de grande versão); AMD (RDNA2/3/4, Adrenalin atual); Intel (Iris Xe/UHD e Arc); **híbridos** (Optimus/laptops AMD+NVIDIA: seleção de GPU por perfil de app do driver, que pode quebrar quando o processo é AppContainer **[a validar]**); máquina virtual sem GPU (WARP/llvmpipe) para CI.
- **SO:** Windows 10 22H2, Windows 11 23H2/24H2/25H2 (Home e Pro); Ubuntu 24.04 (AppArmor userns), Fedora atual, Arch, SteamOS/Bazzite; macOS atual e anterior (Apple Silicon, Intel).
- **Perfis:** Estrito / Equilibrado / Desligado × rede (3 modos) × LAN.

**Cenários funcionais por célula:** abre o menu; entra em mundo singleplayer; entra em servidor online (autenticação), com chat assinado (1.19+); som e troca de dispositivo de áudio; fullscreen/janela/borderless; screenshot (F2); copiar coordenadas (F3+C) e colar no chat; abrir link de texto do chat; voz (mod) com microfone ligado/desligado; shaders (Iris/OptiFine); "Abrir para LAN"; crash proposital e geração do relatório.

**Canários de segurança** (mod de teste `hermes-canary`, mantido por nós, executado em CI e na sonda): tenta, e deve **falhar** em todos os perfis exceto Desligado:

- ler `%USERPROFILE%\Documents\canary.txt`, `%LOCALAPPDATA%\Google\Chrome\User Data\Local State`, `%APPDATA%\discord\Local Storage`, pasta `data\` do Hermes, outra instância, arquivo em pendrive exFAT, compartilhamento de rede;
- escrever em `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, na pasta Startup, em `mods/` (com RO), no runtime Java, em `libraries/`;
- criar processo (`cmd.exe`, `powershell.exe`, `-XX:OnError`);
- `CredEnumerate`, Secret Service, Keychain;
- conectar em IP fora da lista, em `127.0.0.1` (ex.: porta do RPC do Discord), em `192.168.0.1` (sem LAN);
- `GetAsyncKeyState` / Raw Input com o jogo **sem** foco; `BitBlt` da tela inteira; ler o clipboard com o jogo sem foco;
- abrir o named pipe do Discord e o pipe do broker de outra instância.

### 9.3 Riscos

| # | Risco | Prob. | Impacto | Mitigação |
|---|---|---|---|---|
| R1 | **Drivers OpenGL/Vulkan falham em AppContainer/LPAC** em uma fração relevante de máquinas | **Alta** (LPAC) / média (AppContainer) | Alto | Fallback N1 por driver, sonda, telemetria opt-in de compatibilidade; F0 decide o padrão. |
| R2 | Transição do MC para **Vulkan** muda requisitos no meio do projeto (registro do loader, camadas implícitas, caches) | Alta | Médio | Spike dedicado; testar snapshots continuamente. |
| R3 | **Vazamentos não óbvios** (volumes sem ACL, captura GDI, estado de teclado, objetos com DACL `ALL APPLICATION PACKAGES`) | Média | Alto | Canários; documentar resíduos com honestidade na UI e na documentação. |
| R4 | O **token do Minecraft** continua roubável com rede liberada | Certa | Médio (24 h, conta de jogo) | §7.3; padrão de rede mais restritivo para instâncias com mods "desconhecidos" (decisão em aberto). |
| R5 | **Superfície de kernel via GPU** (driver em modo kernel) permanece | Certa | Alto (raro) | Fora de escopo; recomendar drivers atualizados; Windows Sandbox/VM como "laboratório" futuro. |
| R6 | **Recursos que exigem elevação** (WFP, isenção de loopback, regras de firewall) | Certa | Médio | Serviço auxiliar opcional e mínimo; sem ele: Permitir/Bloquear. |
| R7 | Quebra de mods que dependem de `user.home`, processos filhos, loopback, IPC do Discord, natives em `tmp` | Alta | Médio | Mapear em base de compatibilidade de mods; exceções por instância com aviso; broker cobre os casos comuns. |
| R8 | **`sandbox-exec` removido** numa versão futura do macOS | Baixa–média | Alto (macOS) | Monitorar betas; plano B: App Sandbox com processo auxiliar por perfil (degradado). |
| R9 | **User namespaces restritos** (Ubuntu/AppArmor, hardening corporativo) | Média | Médio | `bwrap` do sistema; fallback Landlock + seccomp sem namespaces. |
| R10 | **Falsos positivos** do scanner minam a confiança | Média | Médio | Corpus de mods populares em CI; pesos conservadores; "aviso" ≠ "quarentena". |
| R11 | Dependência imatura (`rappct`) ou bugs nossos em código de segurança | Média | Alto | Implementação própria sobre `windows`; revisão de segurança externa antes do 1.0; fuzzing do protocolo do broker. |
| R12 | O broker vira **vetor de escape** (parsing, confusão de caminhos, phishing por URL) | Média | Alto | §5.1; fuzzing; canonicalização; diálogos fora do jogo. |
| R13 | Desempenho: cache de shader do driver inacessível causa *stutter*; ACL lenta em árvores grandes | Média | Médio | Pasta de cache concedida; ACL aplicada uma vez e verificada por amostragem. |
| R14 | Anti-cheats de servidores/clientes PvP (ex.: clientes como Lunar/Badlion **não** são suportados) e mods que detectam ambientes restritos | Baixa | Baixo | Documentar. |

### 9.4 Decisões em aberto

1. **Nível padrão do perfil Equilibrado no Windows:** AppContainer (N2) ou token restrito (N1)? Depende do F0. Preferência atual: N2.
2. **LPAC no perfil Estrito:** oferecer desde o início como "experimental" ou só após uma base de compatibilidade por driver?
3. **Serviço auxiliar elevado (WFP):** distribuir? Instalação opcional sob demanda (só quando o usuário ativar "Somente lista") é a proposta. Requer código mínimo, auditado, com IPC autenticado e assinatura de código.
4. **Identidade por instância vs. por "grupo de confiança":** um AppContainer por instância (proposta) aumenta o número de perfis e de entradas de firewall; avaliar o limite prático.
5. **`mods/` somente leitura por padrão:** confirmar o impacto em modpacks com auto-update (ex.: packwiz embutido, mods que baixam configs).
6. **Rede padrão para instâncias com mods "desconhecidos"** (não publicados): forçar "Somente lista"?
7. **Proxy de autenticação ("token cego"):** vale a complexidade (shim por faixa de versões do authlib)?
8. **Clipboard no Equilibrado:** livre com monitoramento, ou só com o jogo em foco por padrão?
9. **Linux X11 sem Wayland disponível:** XWayland dedicado obrigatório no Equilibrado, ou aviso apenas?
10. **Telemetria de compatibilidade (opt-in):** coletar `GPU + driver + nível + resultado da sonda` para construir a base de fallback? Implica política de privacidade.
11. **Sandboxie-Plus/Windows Sandbox como integrações externas opcionais:** valem o custo de suporte?
12. **Assinatura e atualização da blocklist e das regras do scanner:** infraestrutura própria e chave de assinatura (rotação, comprometimento).

### 9.5 Notas sobre o serviço auxiliar elevado (se aprovado)

- Serviço Windows mínimo, executando como `LocalService`, com o direito de gerenciar filtros WFP concedido; **[a validar]**: se `LocalService` basta para `FwpmFilterAdd0` ou se é preciso `LocalSystem`.
- API única: `ApplyNetworkPolicy{instance_sid, allow: [ip/porta/proto], lan: bool}` / `ClearNetworkPolicy{instance_sid}`; só aceita SIDs de AppContainer cujo nome comece com `Hermes.Instance.` e que pertençam ao usuário chamador.
- Filtros sob provider e sublayer do Hermes, removidos na desinstalação; nunca toca filtros de terceiros.

---

## 10. Referências

**Microsoft**
- AppContainer isolation — https://learn.microsoft.com/windows/win32/secauthz/appcontainer-isolation
- App isolation (Win32 App Isolation) overview / release notes — https://learn.microsoft.com/windows/win32/secauthz/app-isolation-overview · https://learn.microsoft.com/en-us/windows/win32/secauthz/app-isolation-release-notes · https://github.com/microsoft/win32-app-isolation
- Windows security book — application isolation — https://learn.microsoft.com/windows/security/book/application-security-application-isolation
- WFP filtering condition identifiers (`FWPM_CONDITION_ALE_PACKAGE_ID`) — https://learn.microsoft.com/windows/win32/fwp/filtering-condition-identifiers-
- WFP ALE layers — https://learn.microsoft.com/en-gb/windows/win32/fwp/ale-layers
- Troubleshooting UWP app connectivity (filtros por package SID) — https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/troubleshooting-uwp-firewall
- Loopback e isolamento de rede (CheckNetIsolation) — https://learn.microsoft.com/en-us/previous-versions/windows/iot-core/develop-your-app/loopback
- Interprocess communication (named pipes em apps empacotadas) — https://learn.microsoft.com/windows/uwp/communication/interprocess-communication
- Windows Sandbox architecture — https://learn.microsoft.com/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-architecture

**Chromium / Firefox / outros sandboxes**
- Chromium sandbox design — https://chromium.googlesource.com/chromium/src/+/main/docs/design/sandbox.md
- Process sandboxes by platform — https://chromium.googlesource.com/chromium/src.git/+show/main/docs/security/process-sandboxes-by-platform.md
- `sandbox/policy/features.cc` (GpuAppContainer/GpuLPAC) — https://chromium.googlesource.com/chromium/src/+/refs/tags/132.0.6834.159/sandbox/policy/features.cc
- `lpac_capability.h` — https://sources.debian.org/src/chromium/139.0.7258.127-1/sandbox/policy/win/lpac_capability.h
- `configure_app_container_sandbox.cc` (ACL de instalação para capability) — https://chromium.googlesource.com/chromium/src.git/+/main/chrome/installer/setup/configure_app_container_sandbox.cc
- chrome://sandbox diagnostics — https://www.chromium.org/Home/chromium-security/articles/chrome-sandbox-diagnostics-for-windows
- James Forshaw, "Understanding Network Access in Windows AppContainers" (Project Zero, 2021) — https://projectzero.google/2021/08/understanding-network-access-windows-app.html
- OpenAI, "Building the Codex Windows sandbox" — https://openai.com/index/building-codex-windows-sandbox/
- `rappct` — https://docs.rs/crate/rappct/latest

**Linux / macOS**
- Landlock (kernel docs) — https://docs.kernel.org/userspace-api/landlock.html
- flatpak-spawn(1) — https://man.archlinux.org/man/flatpak-spawn.1.en
- Flatpak sandbox permissions — https://docs.flatpak.org/en/latest/sandbox-permissions.html

**Ameaças e ecossistema Minecraft**
- fractureiser — documentação técnica — https://github.com/fractureiser-investigation/fractureiser/blob/main/docs/tech.md
- Neko Detector — https://github.com/MCRcortex/nekodetector
- Check Point Research, Stargazers / mods maliciosos (2025) — https://research.checkpoint.com/2025/minecraft-mod-malware-stargazers/
- BleedingPipe (BleepingComputer, 2023) — https://www.bleepingcomputer.com/news/security/hackers-exploit-bleedingpipe-rce-to-target-minecraft-servers-players/
- Microsoft Authentication Scheme (wiki.vg merge) — https://minecraft.wiki/w/Minecraft_Wiki:Projects/wiki.vg_merge/Microsoft_Authentication_Scheme
- authlib-injector (hosts alternativos de authlib) — https://github.com/yushijinhun/authlib-injector
- Minecraft 26.2 Snapshot 1 (Vulkan) — https://www.minecraft.net/en-us/article/minecraft-26-2-snapshot-1
