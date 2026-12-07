# 04 — Java e Instâncias

> **Status:** rascunho técnico (fase de documentação). Nenhum código de aplicação aqui; os trechos servem só para ilustrar.
> **Escopo:** como o Hermes Client detecta, valida, baixa e configura runtimes Java, e como cria e gerencia instâncias (conteúdo, servidores, controles).
> **Convenção:** **[a confirmar]** marca o que não foi verificado em fonte primária ou que pode mudar entre versões. As fontes estão no fim do documento.
> **Verificado em:** 2026-12-07. Nesta data a release mais recente do jogo é a 26.3 e a 26.4 está em snapshots.

---

## Sumário

- **Parte A — Java**
  1. Detecção e validação de instalações Java
  2. Versão do jogo → versão do Java; seleção automática e download gerenciado
  3. Configurações de execução: memória, GC, JIT/CDS, argumentos, ambiente, janela, comandos e GPU
  4. Herança de configurações: Global → Grupo → Instância
- **Parte B — Instâncias**
  5. Criação, importação e cópia
  6. Gerenciamento de conteúdo
  7. Servidores (`servers.dat`, ping, entrar direto)
  8. Controles (keybinds em `options.txt`)
  9. Outras opções do `options.txt`
  10. Decisões em aberto
- Anexo A — Campos de UI propostos
- Fontes

---

# PARTE A — Java

## 1. Detecção e validação de instalações Java

### 1.1 Princípios

- **Varredura barata, validação cara.** Primeiro juntamos candidatos (caminhos para `java`/`javaw.exe`) de várias fontes. Depois validamos cada um executando o binário, com timeout e cache.
- **Cache por identidade do binário.** A chave é `(caminho canônico, tamanho, mtime)` do executável. Se nada mudou, reaproveitamos o resultado e não executamos o Java de novo. Isso deixa a tela de seleção instantânea.
- **Deduplicação.** Use o caminho canônico, resolvendo symlinks, junctions do Windows e `/etc/alternatives` no Linux. Por exemplo, `/usr/bin/java` aponta para `/usr/lib/jvm/...`.
- **Os Java detectados são somente leitura para o sandbox.** O diretório do runtime é montado como leitura dentro do sandbox da instância (ver o documento de sandbox).

### 1.2 Fontes de candidatos — Windows

O Prism Launcher (`launcher/java/JavaUtils.cpp`) procura em `HKEY_CURRENT_USER` e `HKEY_LOCAL_MACHINE`, nas visões de registro de 64 e 32 bits, e trata cada subchave (uma por versão) como uma instalação:

| Chave (sob `HKCU`/`HKLM`) | Valor lido | Observação |
|---|---|---|
| `SOFTWARE\JavaSoft\Java Runtime Environment\<ver>` | `JavaHome` | Oracle/Sun JRE ≤ 8 |
| `SOFTWARE\JavaSoft\Java Development Kit\<ver>` | `JavaHome` | Oracle JDK ≤ 8 |
| `SOFTWARE\JavaSoft\JRE\<ver>` / `SOFTWARE\JavaSoft\JDK\<ver>` | `JavaHome` | Oracle 9+ |
| `SOFTWARE\AdoptOpenJDK\JRE` / `...\JDK` | `<ver>\hotspot\MSI` → `Path` | AdoptOpenJDK legado |
| `SOFTWARE\Eclipse Foundation\JDK` | `<ver>\hotspot\MSI` → `Path` | Temurin antigo |
| `SOFTWARE\Eclipse Adoptium\JRE` / `...\JDK` | `<ver>\hotspot\MSI` → `Path` | Temurin atual |
| `SOFTWARE\Semeru\JRE` / `...\JDK` | `<ver>\openj9\MSI` → `Path` | IBM Semeru (OpenJ9) |
| `SOFTWARE\Microsoft\JDK` | `<ver>\hotspot\MSI` → `Path` | Microsoft Build of OpenJDK (só 64 bits) |
| `SOFTWARE\Azul Systems\Zulu` | `InstallationPath` | Azul Zulu |
| `SOFTWARE\BellSoft\Liberica` | `InstallationPath` | BellSoft Liberica |

Além do registro:

- **Caminhos fixos:** `C:\Program Files\Java\*`, `C:\Program Files (x86)\Java\*`, `C:\Program Files\Eclipse Adoptium\*`, `C:\Program Files\Zulu\*`, `C:\Program Files\Microsoft\jdk-*`, `C:\Program Files\BellSoft\*`. O Prism só fixa `Java\jre{6,7,8}`; o resto é sugestão nossa, para cobrir instalações por zip que não passam pelo registro.
- **Diretórios de usuário:** `%USERPROFILE%\.jdks\*` (IntelliJ) e `%USERPROFILE%\scoop\apps\*jdk*\current` (Scoop) **[a confirmar o layout do Scoop]**.
- **Runtimes do launcher oficial:** `%APPDATA%\.minecraft\runtime\**` e, na versão da Microsoft Store, `%LOCALAPPDATA%\Packages\Microsoft.4297127D64EC6_8wekyb3d8bbwe\LocalCache\Local\runtime\**`. O Prism faz busca recursiva por pastas `bin`.
- **`PATH`:** cada entrada + `javaw.exe`.
- **`JAVA_HOME`:** o Prism **não** usa `JAVA_HOME` na detecção; ele o remove do ambiente do processo do jogo. Nós propomos **listar** `%JAVA_HOME%\bin\javaw.exe` como candidato, com o rótulo "JAVA_HOME", e **também remover** a variável do ambiente do jogo (ver §3.8).
- **Runtimes gerenciados pelo Hermes:** `<data>/runtimes/**`.
- **Variável de override:** `HERMES_JAVA_PATHS` (separada por `;`), equivalente ao `<LAUNCHER>_JAVA_PATHS` do Prism.

No Windows, use **`javaw.exe`** para lançar o jogo, porque ele não abre console. Use **`java.exe`** para validar, porque precisamos capturar stdout/stderr. Os dois ficam no mesmo `bin`.

### 1.3 Fontes de candidatos — Linux

Lista do Prism, que adotamos integralmente:

- `/usr/java/*`, `/usr/lib/jvm/*`, `/usr/lib64/jvm/*`, `/usr/lib32/jvm/*`
- `/usr/lib{,64}/openjdk-*`, `/opt/openjdk-*`, `openj9-*` (Gentoo); `/usr/lib/java*` (AOSC)
- `/opt/jdk/*`, `/opt/jdks/*`, `/opt/ibm/*`
- `/app/jdk/*` (Flatpak); com `$SNAP`, os mesmos caminhos prefixados (Snap)
- `~/.jdks/*` (IntelliJ), `$SDKMAN_DIR/candidates/java/*` (padrão `~/.sdkman`), `$ASDF_DATA_DIR/installs/java/*` (padrão `~/.asdf`), `$GRADLE_USER_HOME/jdks/*` (padrão `~/.gradle`)
- `~/.minecraft/runtime/**`
- `java` no `PATH` (resolvido via `which`) e `JAVA_HOME`

Em cada diretório, teste `bin/java`, `jre/bin/java` e `java`.

### 1.4 Fontes de candidatos — macOS

- `/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java` (e `.../Contents/Home/jre/bin/java` para Java 8)
- `~/Library/Java/JavaVirtualMachines/*/Contents/Home/bin/java`
- `/System/Library/Java/JavaVirtualMachines/*` (Apple Java 6, legado)
- `/Library/Internet Plug-Ins/JavaAppletPlugin.plugin/Contents/Home/bin/java` (JRE 8 da Oracle)
- SDKMAN e asdf, como no Linux; Homebrew em `/opt/homebrew/opt/openjdk*/` (arm64) e `/usr/local/opt/openjdk*/` (x64) **[a confirmar: o Prism não lista Homebrew]**
- `~/Library/Application Support/minecraft/runtime/**`
- **`/usr/libexec/java_home -V`** lista as JVMs registradas, e `java_home -X` devolve um plist. É uma fonte barata e confiável, mas não substitui a varredura de diretórios: JVMs instaladas por SDKMAN/asdf não aparecem nela.

Atenção: no macOS, `/usr/bin/java` é um *stub* que, sem JVM instalada, abre um diálogo pedindo instalação. **Não valide `/usr/bin/java` diretamente**; use `java_home`.

### 1.5 Validação

Há duas estratégias, que combinamos:

**(a) Caminho rápido: arquivo `release`.** JDKs e JREs modernos trazem `<JAVA_HOME>/release` com linhas como `JAVA_VERSION="21.0.5"`, `IMPLEMENTOR="Eclipse Adoptium"` e `OS_ARCH="x86_64"`. Isso pode ser lido sem executar nada e serve para pré-preencher a UI. Há JREs 8 antigos sem esse arquivo ou com campos incompletos **[a confirmar]**, e o arquivo pode estar errado (por exemplo, em builds reempacotados). Por isso ele **não** é autoritativo.

**(b) Validação autoritativa: executar o Java.** Há duas variantes:

1. **Sem arquivo auxiliar:**
   ```
   java -XshowSettings:properties -version
   ```
   A saída vai para **stderr**, no formato `    chave = valor` (indentado). Interessam `java.version`, `java.vendor`, `java.runtime.name`, `java.vm.name`, `os.arch`, `sun.arch.data.model` (32/64) e `java.home`. `-XshowSettings` existe desde o JDK 7. Valores multilinha, como `java.library.path`, vêm em linhas extras indentadas e precisam ser tolerados pelo parser.
2. **Checker próprio (como o Prism):** um `.class` mínimo que imprime `chave=valor` para `os.arch`, `java.version` e `java.vendor` e sai com código 1 se faltar algum. O `JavaCheck.java` do Prism tem cerca de 20 linhas. Compilado com `--release 8` (ou `-target 1.6`, se quisermos detectar Java 6/7), roda em qualquer JVM. A saída é estável e independe de locale ou de mudanças de formato do `-XshowSettings`.

**Recomendação:** usar o **checker próprio** como padrão, embarcado no binário do Hermes e extraído para `<data>/tools/HermesJavaCheck.class`, e o `-XshowSettings` como fallback. Timeout de **10 s**; exceder o timeout marca o candidato como "não responde".

**Normalização dos dados:**

| Dado | Fonte | Normalização |
|---|---|---|
| Versão major | `java.version` | `1.8.0_402` → 8; `17.0.2` → 17; `21` → 21; `25-ea` → 25 (prefixo `1.` = esquema antigo) |
| Vendor | `java.vendor` (+ `java.vm.vendor`) | mapear para enum: Oracle, Eclipse Adoptium, Azul, Microsoft, BellSoft, IBM/Semeru, Amazon (Corretto), Red Hat, Mojang-runtime, outro |
| Arquitetura | `os.arch` | `amd64`/`x86_64` → x64; `x86`/`i386`/`i686` → x86; `aarch64`/`arm64` → arm64 |
| Bitness | `sun.arch.data.model` | 32/64 (ausente em algumas JVMs **[a confirmar]**) |
| Implementação | `java.vm.name` | HotSpot ou OpenJ9 (algumas flags `-XX` são HotSpot-only) |

**Verificação extra de arquitetura sem executar (Windows):** ler o cabeçalho PE de `java.exe` (campo *Machine*: `0x014C` x86, `0x8664` x64, `0xAA64` arm64). Isso permite avisar, sem executar nada, sobre um Java x86 numa máquina x64 ou um Java x64 emulado em Windows on ARM.

**Avisos derivados:**

- **Java 32 bits:** o heap máximo prático fica em torno de 1–1,5 GB no Windows **[a confirmar o limite exato]**. Bloqueie `Xmx` acima disso e avise.
- **Arquitetura diferente do SO:** x64 no Windows ARM roda emulado, e as natives do LWJGL precisam bater com a arquitetura da JVM, não com a do SO. No macOS arm64, uma JVM x64 roda sob Rosetta 2 com desempenho pior.
- **OpenJ9:** flags `-XX:` de HotSpot (GC presets) não se aplicam. Use preset "nenhum" e avise.

### 1.6 Modelo de dados (ilustrativo)

```rust
struct JavaInstall {
    path: PathBuf,            // binário usado para lançar (javaw.exe / java)
    home: PathBuf,            // java.home
    major: u32,               // 8, 17, 21, 25...
    version: String,          // "21.0.5+11"
    vendor: JavaVendor,
    arch: Arch,               // X64 | X86 | Arm64 | Other(String)
    vm: VmKind,               // HotSpot | OpenJ9 | Other
    source: DetectSource,     // Registry | Path | JavaHome | MinecraftRuntime | Managed | Manual | Sdkman ...
    managed: Option<ManagedRuntimeId>,
    validated_at: SystemTime,
    fingerprint: (u64 /*size*/, SystemTime /*mtime*/),
}
```

---

## 2. Versão do jogo → versão do Java

### 2.1 Fonte da verdade: `javaVersion` do version JSON

O *client.json* de cada versão (baixado via `version_manifest_v2.json`) tem:

```json
"javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 }
```

| Faixa (por versão do jogo) | `component` | `majorVersion` |
|---|---|---|
| até 21w18a (inclui todas as ≤ 1.16.5) | `jre-legacy` | 8 |
| 21w19a … 1.18-pre1 (1.17.x) | `java-runtime-alpha` | 16 |
| 1.18-pre1 … 22w17a | `java-runtime-beta` | 17 |
| 22w17a … 24w13a (1.19 – 1.20.4) | `java-runtime-gamma` | 17 |
| 24w14a … 1.21.11 (1.20.5 – 1.21.11) | `java-runtime-delta` | 21 |
| 26.1 Snapshot 1 em diante | `java-runtime-epsilon` | 25 |

Existe também `java-runtime-gamma-snapshot` (17) no manifest de runtimes, usado por alguns snapshots **[a confirmar quais]**.

- O campo `javaVersion` foi introduzido em **20w45a**. A Mojang publicou retroativamente `jre-legacy`/8 nos JSONs de versões antigas servidos pelo piston-meta **[a confirmar para todas as versões antigas]**. **Regra de fallback:** sem `javaVersion` (JSON de terceiros, instâncias importadas, metadados antigos em cache), assumimos **8**.
- **Mod loaders podem restringir mais.** Forge ≤ 1.12.2 (LaunchWrapper) **só funciona em Java 8**: ele faz cast do class loader para `URLClassLoader`, e isso quebra no Java 9+. O metadado do loader deve declarar um conjunto de majors compatíveis, como faz o meta do Prism com `compatibleJavaMajors` **[a confirmar o nome exato do campo no meta do Prism]**. A regra efetiva é a **interseção** entre o requisito do jogo e o do loader.

### 2.2 Regras de compatibilidade (proposta)

Para uma instância com requisito `R` (major) e um Java selecionado de major `J`:

| Situação | Comportamento |
|---|---|
| `J == R` | OK |
| `R == 8` e `J > 8` | **Bloqueia** se houver Forge legado (LaunchWrapper); senão **aviso forte**. Vanilla antigo até roda em Java mais novo em alguns casos, mas não é suportado. |
| `R >= 16` e `J > R` | **Aviso leve** ("geralmente funciona"). Vanilla costuma aceitar Java mais novo, mas mods com ASM/Mixin antigo podem quebrar. |
| `J < R` | **Bloqueia**: a JVM falharia com `UnsupportedClassVersionError`. |
| Arquitetura incompatível com as natives | **Bloqueia** ou oferece o runtime gerenciado correto. |

Deve existir uma opção "Ignorar verificação de compatibilidade do Java" (o Prism tem *Skip Java compatibility checks*). Ela fica desligada por padrão, e ligá-la registra um aviso no log da instância.

### 2.3 Seleção automática

Ordem de preferência quando a instância está em **"Automático"**:

1. Runtime gerenciado pelo Hermes com `major == R` e arquitetura nativa.
2. Java detectado no sistema com `major == R`, arquitetura nativa e vendor conhecido. Entre vários, preferimos o de maior versão de patch.
3. Se não houver nenhum: **oferecer download** com um clique (padrão global: "baixar automaticamente quando necessário" = ligado).

"Automático" é resolvido **a cada lançamento**, não salvo como caminho fixo. Assim, atualizar o runtime gerenciado não quebra instâncias. Já um caminho escolhido manualmente fica fixo, e o launcher avisa se o binário sumir.

### 2.4 Download gerenciado

**Provedor 1 — Mojang (padrão).** É o mesmo runtime que o launcher oficial usa.

- Índice: `https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` (também disponível em `launchermeta.mojang.com`).
- Estrutura: `{ <plataforma>: { <component>: [ { availability, manifest: {sha1,size,url}, version: {name, released} } ] } }`.
- Plataformas observadas: `windows-x64`, `windows-x86`, `windows-arm64`, `linux`, `linux-i386`, `mac-os`, `mac-os-arm64` e `gamecore` (vazia).
- **Lacunas importantes (verificadas em 2026-12-07):**
  - `mac-os-arm64` e `windows-arm64` **não têm** `jre-legacy` (8), `java-runtime-alpha` (16) nem `java-runtime-beta`.
  - `windows-x86` não tem `delta` (21) nem `epsilon` (25).
  - `linux-i386` só tem `jre-legacy`.
  - Não existe plataforma Linux arm64. Linux aarch64 (Raspberry Pi, Asahi) precisa de outro provedor.
- O manifest de cada runtime (`manifest.url`) lista `files: { "<caminho relativo>": { type: "file"|"directory"|"link", executable, downloads: { raw: {sha1,size,url}, lzma?: {...} } } }`. Baixar cada arquivo (preferindo `lzma`, se quisermos economizar banda), verificar o **sha1**, aplicar o bit executável (Unix) e criar os symlinks (`type: "link"`, campo `target`, relevante no macOS e Linux **[a confirmar]**).
- Versão instalada: gravar `version.name` (ex.: `21.0.13.1-1`) num arquivo `.hermes-runtime.json` ao lado.

**Provedor 2 — Eclipse Adoptium (Temurin).** Usado como fallback e para cobrir as lacunas.

- Releases disponíveis: `GET https://api.adoptium.net/v3/info/available_releases` (em 2026-12: LTS 8, 11, 17, 21, 25; mais recente 27).
- Última build: `GET https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={x64|aarch64|x32}&image_type=jre&os={windows|linux|mac|alpine-linux}&vendor=eclipse`.
- Resposta: `binary.package.{link, checksum (sha256), size, name}` (zip/tar.gz) e `binary.installer` (msi/pkg; **não usar**, porque instala no sistema). Também `release_name` e `version`.
- **Lacuna:** **não há Temurin 8 aarch64 para macOS nem para Windows** (consulta à API retornou vazio). Java 8 nativo em Apple Silicon exige Azul Zulu.

**Provedor 3 — Azul Zulu (opcional).** Cobre Java 8 arm64 (macOS/Linux). API de metadados `https://api.azul.com/metadata/v1/zulu/packages/?java_version=8&os=macos&arch=arm&java_package_type=jre&archive_type=zip&latest=true` **[a confirmar parâmetros]**. O Prism oferece Mojang, Adoptium e Azul no seu download de Java **[a confirmar a lista atual]**.

**Layout em disco:**

```
<data>/runtimes/
  mojang/java-runtime-delta/windows-x64/   (conteúdo + .hermes-runtime.json)
  adoptium/21/windows-x64/jdk-21.0.13.1+2-jre/
  azul/8/mac-os-arm64/...
```

**Atualização:**

- Verificar o índice ao iniciar o launcher (no máximo 1×/dia) e antes de lançar uma instância que use runtime gerenciado.
- Atualizações de patch (mesmo major) são **automáticas** por padrão: a nova versão é baixada para um diretório irmão e trocada atomicamente quando nenhuma instância estiver rodando com a anterior. A antiga é apagada depois.
- Nunca atualizar durante o jogo. Nunca mudar o major automaticamente.
- Coleta de lixo: runtimes não referenciados por nenhuma instância (considerando "Automático") podem ser removidos pela UI "Gerenciar Java".

---

## 3. Configurações de execução

### 3.1 Memória (heap)

- **`-Xmx` (máximo)** e **`-Xms` (inicial)**, em MiB na UI. O launcher gera `-Xms{n}m -Xmx{n}m`.
- **Recomendação automática** (heurística nossa, exibida como "Recomendado: X GB" ao lado do slider; não é regra oficial):

| Perfil | Xmx sugerido |
|---|---|
| Vanilla / poucos mods de desempenho (< 20) | 2–4 GB (padrão 4 GB) |
| Modpack leve (20–80 mods) | 4–6 GB |
| Modpack médio (80–200 mods) | 6–8 GB |
| Modpack pesado (> 200 mods, ou shaders + resource packs de alta resolução) | 8–12 GB |

- **Limites:** nunca sugerir mais que ~50% da RAM física, e deixar pelo menos 4 GB livres para SO, GPU compartilhada e launcher. Com G1, não sugerir acima de 12–16 GB: heaps grandes só aumentam o tempo de varredura e escondem vazamentos. Acima disso, sugerir ZGC.
- **Xms padrão:** `min(Xmx, 1024)` MiB para cliente. A regra "Xms = Xmx" das flags de Aikar é pensada para servidores dedicados. Num desktop, reservar o heap inteiro desde o início prejudica o resto do sistema, sobretudo combinada com `AlwaysPreTouch` (ver §3.4).
- **Validações:** `Xms ≤ Xmx`; `Xmx ≥ 512`; `Xmx ≤ RAM física` (bloqueia); Java 32 bits com `Xmx > ~1400` (bloqueia **[a confirmar o limite]**).
- **Contagem de mods** para a heurística: arquivos ativos em `mods/` (sem `.disabled`).

### 3.2 PermGen / Metaspace

- **PermGen** (`-XX:PermSize`, `-XX:MaxPermSize`) só existe até o **Java 7**. O Java 8 ignora com aviso ("support was removed in 8.0"). Em JDKs mais novos a opção foi expirada e gera **"Unrecognized VM option"**, o que impede a JVM de iniciar **[a confirmar a versão exata da expiração; o comportamento no 17 deve ser verificado pelo validador da §3.5]**.
- O Prism aplica o campo PermGen **somente se o Java for < 8**. Faremos igual: o campo **"PermGen (MiB)"** fica **oculto**, a menos que o Java selecionado seja ≤ 7. Padrão: 128 MiB (valor histórico do Prism/MultiMC **[a confirmar]**).
- **Metaspace** (Java 8+) não precisa de ajuste. Não expomos campo; quem precisar usa `-XX:MaxMetaspaceSize` nos argumentos customizados.

### 3.3 Presets de GC

Campo **"Coletor de lixo"** (dropdown). Cada preset é uma lista de flags. O launcher filtra flags por versão e implementação do Java antes de lançar.

| Preset | Flags | Requisito | Quando usar |
|---|---|---|---|
| **Padrão do launcher oficial** (padrão Hermes) | `-XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M` | HotSpot 8+ | Base segura. São os argumentos que o launcher oficial usa por padrão **[a confirmar a lista atual no launcher oficial]**. |
| **G1 (Aikar adaptado para cliente)** | `-XX:+UseG1GC -XX:+ParallelRefProcEnabled -XX:MaxGCPauseMillis=200 -XX:+UnlockExperimentalVMOptions -XX:+DisableExplicitGC -XX:G1NewSizePercent=30 -XX:G1MaxNewSizePercent=40 -XX:G1HeapRegionSize=8M -XX:G1ReservePercent=20 -XX:G1HeapWastePercent=5 -XX:G1MixedGCCountTarget=4 -XX:InitiatingHeapOccupancyPercent=15 -XX:G1MixedGCLiveThresholdPercent=90 -XX:SurvivorRatio=32 -XX:+PerfDisableSharedMem -XX:MaxTenuringThreshold=1` | HotSpot 8+ | Modpacks médios e grandes. Ver adaptações abaixo. |
| **ZGC geracional** | Java 21–22: `-XX:+UseZGC -XX:+ZGenerational`; Java 23: `-XX:+UseZGC` (geracional já é o padrão; `ZGenerational` foi depreciado); Java 24+: `-XX:+UseZGC` (o modo não geracional foi removido) | HotSpot 21+ | Heaps ≥ 8 GB e máquinas com muitos núcleos. Pausas sub-milissegundo, com custo de CPU e memória extras. |
| **Shenandoah** | `-XX:+UseShenandoahGC` (geracional: `-XX:ShenandoahGCMode=generational`, experimental no 24 e de produto no 25 **[a confirmar]**) | OpenJDK com Shenandoah (Temurin, Microsoft e Zulu têm; **Oracle JDK não inclui**) | Alternativa de baixa pausa. Detectar suporte pelo validador da §3.5. |
| **Nenhum** | sem flags | — | Obrigatório para OpenJ9, ou para quem quer controle total via argumentos customizados. |

**Adaptações das flags de Aikar para cliente** (as originais são para servidor Paper):

- **Remover `-XX:+AlwaysPreTouch`** no cliente (ver §3.4).
- **Remover** `-Dusing.aikars.flags=...` e `-Daikars.new.flags=true`, que são marcadores sem efeito.
- **`-XX:G1RSetUpdatingPauseTimePercent=5`** fazia parte da lista original, mas pode estar obsoleta em JDKs recentes por mudanças no refinamento do G1 **[a confirmar em qual JDK]**. Esse é exatamente o tipo de flag que o validador da §3.5 deve pegar. Não a incluímos no preset.
- Para heaps ≥ 12 GB, Aikar sugere `G1NewSizePercent=40`, `G1MaxNewSizePercent=50`, `G1HeapRegionSize=16M`, `G1ReservePercent=15` e `InitiatingHeapOccupancyPercent=20`. O preset pode escalar automaticamente com o `Xmx`.

### 3.4 JIT, caches e pré-toque de memória

| Opção | Efeito | Recomendação |
|---|---|---|
| `-XX:+AlwaysPreTouch` | Toca todas as páginas do heap na inicialização. Elimina page faults durante o jogo. | **Desligado por padrão.** Prós: menos travadas iniciais. Contras: startup mais lento (segundos com Xmx alto) e RAM física comprometida desde o início, o que é ruim num desktop com navegador aberto. Só faz sentido com `Xms = Xmx`. Expor como checkbox avançado. |
| **CDS / AppCDS** | Arquivo de classes pré-processadas, que reduz o startup. JDK 12+ já traz um arquivo CDS padrão para classes do JDK. `-XX:ArchiveClassesAtExit=app.jsa` (JDK 13+), `-XX:SharedArchiveFile=app.jsa`, `-XX:+AutoCreateSharedArchive` (JDK 19+). | **Fora do MVP.** Classes carregadas por class loaders customizados (Fabric/Knot, ModLauncher) têm suporte limitado no CDS. O ganho em modpacks é incerto e o arquivo invalida quando mods mudam. Investigar depois **[a confirmar o ganho real]**. |
| **AOT cache (Project Leyden)** | JDK 24 (JEP 483) e JDK 25 (JEP 514, `-XX:AOTCacheOutput`) **[a confirmar os detalhes]** | Pesquisa futura para instâncias Java 25 (26.1+). |
| `-XX:ReservedCodeCacheSize=` | Tamanho do code cache do JIT. O padrão com compilação em camadas é de ~240 MB **[a confirmar]**. | Não expor. Só via argumentos customizados. Sinal de esgotamento: "CodeCache is full. Compiler has been disabled" no log. Podemos detectar isso no log e sugerir aumento. |
| `-XX:+UseStringDeduplication` | Deduplica Strings no G1 (8u20+). | Opcional. Não incluir por padrão. |
| `-XX:+UseLargePages` / `-XX:+UseTransparentHugePages` | Páginas grandes. | Não expor. Exige configuração do SO (Windows: privilégio "Lock pages in memory"). |

### 3.5 Argumentos JVM customizados e validação prévia

- Campo de texto multilinha **"Argumentos JVM adicionais"**, com tokenização estilo shell (aspas e escapes), salvo como **lista** de tokens, não string.
- **Ordem final** da linha de comando (proposta): `[wrapper] java [memória] [preset GC] [args da instância/grupo/global] [args obrigatórios do launcher: -Djava.library.path, -cp ou -p, ...] mainClass [args do jogo]`. Argumentos do usuário vêm **antes** dos obrigatórios, para não sobrescrever `-Djava.library.path` sem querer **[a confirmar: em caso de propriedade duplicada, a última vence; decidir se permitimos override proposital]**.
- **Bloqueio de flags perigosas ou conflitantes:** `-Xmx`/`-Xms` nos argumentos livres quando o campo de memória está ativo (aviso: "use o campo Memória"); dois coletores ao mesmo tempo (`UseG1GC` + `UseZGC`); `-XX:+IgnoreUnrecognizedVMOptions` (desaconselhado, porque esconde erros); `-cp`/`-classpath`/`-jar` (bloqueio).
- **Validação contra o Java real, antes do lançamento:**
  ```
  java <todas as flags JVM finais> -version
  ```
  Se a JVM terminar com código ≠ 0 e stderr contendo `Unrecognized VM option`, `Error: Could not create the Java Virtual Machine`, `must be enabled via -XX:+UnlockExperimentalVMOptions` ou `Ignoring option ...; support was removed`, exibimos a flag culpada e as ações "Remover flag" e "Lançar mesmo assim".
  - O resultado fica em cache por `(hash das flags, fingerprint do Java)`. Na prática, a validação roda só quando algo muda.
  - Custo: ~100–300 ms. O `-version` não abre janela nem carrega o jogo.
  - Para autocompletar ou documentar flags, `java -XX:+UnlockDiagnosticVMOptions -XX:+UnlockExperimentalVMOptions -XX:+PrintFlagsFinal -version` lista todas as flags `-XX` conhecidas por aquele Java, com tipo e valor. Útil para sugestões na UI.
- **Variáveis que injetam flags escondidas:** `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` e `JDK_JAVA_OPTIONS` (esta última só afeta o lançador `java` 9+). Removê-las do ambiente por padrão. O Prism remove `JAVA_HOME`, `JRE_HOME`, `CLASSPATH` e similares. Se o usuário as definir explicitamente nas variáveis da instância, elas são respeitadas.

### 3.6 Argumentos do jogo

- Campo **"Argumentos adicionais do jogo"**, adicionados ao fim. Uso raro (ex.: `--demo`, flags de mods).
- Bloquear ou alertar para argumentos que o launcher já gera: `--username`, `--uuid`, `--accessToken`, `--gameDir`, `--assetsDir`, `--version`. Senão, o sandbox de diretórios pode ser contornado.

### 3.7 Janela

| Campo | Padrão | Implementação |
|---|---|---|
| Largura × Altura | 854 × 480 (padrão do jogo) | `--width`/`--height`. Em versões 1.13+, só quando a feature `has_custom_resolution` é verdadeira nas regras de `arguments.game`. Nas antigas (`minecraftArguments`), o Prism anexa `--width/--height` diretamente **[a confirmar para alpha/beta]**. |
| Iniciar maximizada | desligado | Não há argumento vanilla. O Prism usa um truque no `options.txt`/*launcher wrapper* **[a confirmar o mecanismo]**. Avaliar se vale a pena. |
| Tela cheia | desligado | Escrever `fullscreen:true` no `options.txt` antes do lançamento (só com o jogo fechado). Também existe `--fullscreen` em versões antigas **[a confirmar]**. |
| Fechar/minimizar o launcher ao iniciar o jogo | "manter aberto" | Opções: manter, minimizar, fechar e reabrir ao sair. |
| Mostrar console/log ao iniciar | desligado; abrir automaticamente em caso de crash | — |

### 3.8 Variáveis de ambiente

- Editor chave/valor por instância (herda do grupo e do global; ver §4).
- O launcher **remove por padrão**: `JAVA_HOME`, `JRE_HOME`, `CLASSPATH`, `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` e `JDK_JAVA_OPTIONS` (§3.5).
- O launcher **define** variáveis para os comandos customizados (§3.9), nos moldes do Prism (`$INST_NAME`, `$INST_ID`, `$INST_DIR`, `$INST_MC_DIR`, `$INST_JAVA`, `$INST_JAVA_ARGS`). Nossa proposta: `HERMES_INST_NAME`, `HERMES_INST_ID`, `HERMES_INST_DIR`, `HERMES_INST_MC_DIR`, `HERMES_INST_JAVA`, `HERMES_INST_JAVA_ARGS`, `HERMES_LAUNCHER_DIR`, e também os nomes `INST_*` para compatibilidade com scripts do Prism.

### 3.9 Comandos pré-lançamento, wrapper e pós-saída

| Campo | Semântica |
|---|---|
| **Pré-lançamento** | Executado antes do Java. Código de saída ≠ 0 **aborta** o lançamento (comportamento do Prism). Timeout configurável (padrão: nenhum, com botão de cancelar). |
| **Wrapper** | Prefixo do comando Java, por exemplo `gamemoderun`, `mangohud`, `prime-run` ou `firejail ...`. O comando final vira `wrapper... java ...`. |
| **Pós-saída** | Executado depois que o processo do jogo termina, com `HERMES_EXIT_CODE` disponível **[proposta]**. |

**Interação com o sandbox:**

- **Padrão:** os três comandos rodam **dentro do sandbox da instância**, com as mesmas restrições de filesystem e rede. Faz sentido: o comando típico (sincronizar mods, fazer backup de `saves/`) trabalha sobre os arquivos da instância, e um modpack importado não deve ganhar execução irrestrita via `instance.json`.
- O **wrapper** fica dentro do sandbox por definição, já que é ele quem executa o Java: `sandbox → wrapper → java`. Ferramentas como `gamemoderun` e `mangohud` precisam de acesso a bibliotecas e sockets do host (D-Bus do GameMode, por exemplo). O perfil de sandbox precisa liberar esses caminhos, ou o wrapper falha silenciosamente **[a detalhar no documento de sandbox]**.
- **Comandos vindos de importação** (mrpack/CurseForge/Prism) **nunca** são aplicados automaticamente. O usuário precisa revisar e aprovar.
- Opção avançada **"Executar comandos fora do sandbox"**, por instância, com aviso explícito e confirmação.
- O shell usado é `cmd /C` no Windows e `sh -c` em Unix. Documentar a diferença de quoting.

### 3.10 GPU dedicada (laptops híbridos)

| SO | Mecanismo | Proposta |
|---|---|---|
| **Windows 10/11** | Preferência de GPU por executável em `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`: valor com nome = caminho completo do `.exe` e dado `GpuPreference=2;` (alto desempenho). É o mesmo que *Configurações → Sistema → Tela → Gráficos* faz. Exports `NvOptimusEnablement`/`AmdPowerXpressRequestHighPerformance` só funcionam no executável principal. Como o processo é `javaw.exe`, eles não se aplicam. | Checkbox **"Preferir GPU dedicada"**, que grava a preferência para o `javaw.exe` do runtime da instância. Efeito colateral: vale para **todo** uso daquele `javaw.exe`. Com runtimes gerenciados (exclusivos do Hermes), isso é aceitável. Os drivers NVIDIA também consultam perfis próprios **[a confirmar a precedência]**. |
| **Linux (Mesa, PRIME)** | `DRI_PRIME=1` | Checkbox "Usar GPU dedicada", que define as variáveis de ambiente (o Prism faz igual). |
| **Linux (NVIDIA proprietário)** | `__NV_PRIME_RENDER_OFFLOAD=1`, `__VK_LAYER_NV_optimus=NVIDIA_only`, `__GLX_VENDOR_LIBRARY_NAME=nvidia` | Mesmo checkbox; detectar o driver NVIDIA e definir as três. |
| **macOS** | O sistema escolhe sozinho (Macs Intel com dGPU). | Não expor. |

No Linux, também expor (como o Prism) **"Usar GameMode"** (wrapper `gamemoderun`) e **"Usar MangoHud"**, ambos desligados e só exibidos se o binário existir.

---

## 4. Herança de configurações

### 4.1 Níveis

```
Global  →  Grupo (opcional)  →  Instância
```

- Cada **seção** (não cada campo) tem um checkbox **"Sobrescrever"** no grupo e na instância. Com ele desmarcado, a seção mostra os valores herdados em modo somente leitura, com a origem indicada ("herdado do grupo *Modpacks*").
- É o modelo do Prism (`OverrideJavaLocation`, `OverrideMemory`, `OverrideJavaArgs`, `OverrideWindow`, `OverrideCommands`, `OverrideConsole` ...), com o nível **Grupo** a mais. O Prism não herda configurações por grupo; para ele, grupos são só organizacionais **[a confirmar no Prism 9/10]**.

### 4.2 Seções

| Seção | Campos |
|---|---|
| Java (instalação) | Java (Automático/caminho), ignorar compatibilidade, baixar automaticamente |
| Memória | Xms, Xmx, PermGen (condicional), AlwaysPreTouch |
| Argumentos JVM | preset de GC, argumentos adicionais |
| Jogo | argumentos do jogo |
| Janela | resolução, maximizada, tela cheia, comportamento do launcher, console |
| Ambiente | variáveis (ver merge abaixo) |
| Comandos | pré, wrapper, pós, executar fora do sandbox |
| Desempenho/GPU | GPU dedicada, GameMode, MangoHud |

### 4.3 Regras de merge

- **Valores escalares:** vence o nível mais específico com "Sobrescrever" ativo.
- **Argumentos JVM adicionais:** modo "Substituir" (padrão) ou "Acrescentar aos herdados". O segundo permite, por exemplo, um global com `-Dfile.encoding=UTF-8` e uma instância com uma flag extra.
- **Variáveis de ambiente:** merge por chave. Um valor vazio explícito **remove** a variável herdada.
- **Persistência:** `instance.json` guarda apenas as seções sobrescritas, para que mudar o global afete todas as instâncias que herdam.

---

# PARTE B — Instâncias

## 5. Criação

### 5.1 Campos do diálogo "Nova instância"

| Campo | Detalhes |
|---|---|
| Nome | Obrigatório e único (case-insensitive). Também gera o nome da pasta, sanitizado: sem `<>:"/\|?*`, sem nomes reservados do Windows (`CON`, `NUL`...), sem ponto ou espaço final. |
| Ícone | Seletor de ícones (§5.4): biblioteca embutida, ícones de modpacks salvos automaticamente, ícones do usuário e "Escolher arquivo…". |
| Grupo | Combo editável (cria grupo novo). |
| Versão do jogo | Lista de `version_manifest_v2.json`. Filtros: **Release**, **Snapshot**, **Beta** (`old_beta`), **Alpha** (`old_alpha`), **Experimentais**. Busca por texto e ordenação por `releaseTime`. |
| Mod loader | Nenhum / Fabric / Quilt / Forge / NeoForge. Mostrar só os que suportam a versão escolhida. |
| Versão do loader | Lista do meta do loader, com a "recomendada" pré-selecionada (estável mais recente). |

Notas:

- **"Experimentais":** o manifest só tem `release`, `snapshot`, `old_beta` e `old_alpha`. Snapshots de 1º de abril aparecem como `snapshot`. Versões experimentais como *Combat Tests* e os *experimental snapshots* da 1.18 **não estão no manifest** e exigiriam uma fonte própria, como o meta do Prism **[a confirmar a cobertura do meta do Prism]**. Proposta: o filtro "Experimentais" fica desabilitado no MVP.
- Endpoints de loaders (para o documento de metadados):
  - Fabric: `https://meta.fabricmc.net/v2/versions/loader/{mc}`
  - Quilt: `https://meta.quiltmc.org/v3/versions/loader/{mc}`
  - Forge: `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml` + `promotions_slim.json`
  - NeoForge: `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge`

  **[a confirmar os caminhos exatos no documento de metadados]**
- Na criação, já resolvemos o requisito de Java (§2) e avisamos se nenhum Java compatível estiver disponível, oferecendo download.

### 5.2 Importação

| Formato | Identificação | Conteúdo relevante |
|---|---|---|
| **Modrinth `.mrpack`** | zip com `modrinth.index.json` | `dependencies` (`minecraft`, `fabric-loader`, `quilt-loader`, `forge`, `neoforge`); `files[]` com `path`, `hashes` (sha1/sha512), `downloads[]`, `env.client`; pastas `overrides/` e `client-overrides/` (esta tem precedência no cliente). |
| **CurseForge zip** | zip com `manifest.json` (`manifestType: "minecraftModpack"`) | `minecraft.version`, `minecraft.modLoaders[{id: "forge-47.2.0", primary}]`, `files[{projectID, fileID, required}]`, `overrides` (nome da pasta). Os downloads exigem a API do CurseForge (chave), e alguns arquivos têm distribuição bloqueada. Nesse caso, guiar o download manual, como o Prism faz. |
| **Prism/MultiMC zip** | `instance.cfg` + `mmc-pack.json` | Converter componentes e configurações compatíveis. **Não** importar comandos customizados sem aprovação (§3.9). |
| **Pasta `.minecraft` solta** | — | Importar como instância "vanilla + mods", tentando inferir a versão. |

Validações de segurança na importação: rejeitar entradas de zip com `..` ou caminhos absolutos (*zip slip*), limitar o tamanho total descompactado e verificar hashes declarados.

### 5.3 Cópia de instância

- Diálogo: novo nome, grupo, e checkboxes **"Copiar mundos"**, **"Copiar screenshots"**, **"Copiar logs/crash reports"** (desligado), **"Copiar contas/servidores"** (`servers.dat`, ligado) e **"Copiar options.txt"** (ligado).
- Usar *reflinks* ou *hardlinks* quando o filesystem suportar (ReFS/Btrfs/APFS clonefile), com fallback para cópia comum. Não fazer hardlink de mundos, que são mutáveis.

### 5.4 Ícones de instância

**Onde o usuário altera:** no selo de lápis sobre a arte do cabeçalho da instância, em "Alterar" no diálogo de nova instância, em Configurações → Geral da instância e no menu de contexto do card ("Alterar ícone…"). Os quatro abrem o mesmo seletor (tela 15 do protótipo).

**Seletor:**

- **Pré-visualização** em três tamanhos reais: cabeçalho (128), card (52) e lista/rail (20–32).
- **Abas:** Todos · Padrão · Modpacks · Meus ícones, com busca por nome.
- **"Escolher arquivo…"** abre o file picker nativo do sistema (no Windows, `IFileOpenDialog` via `rfd`) com filtro PNG/JPG/WebP/GIF. Também aceita arrastar e soltar sobre o seletor ou sobre o card. Imagens não quadradas abrem um recorte simples (arrastar e zoom).
- **"Restaurar ícone do modpack"** aparece quando a instância veio de um modpack.

**Biblioteca de ícones em disco** (`<dados>/icons/`):

| Pasta | Origem | Regras |
|---|---|---|
| `builtin/` | Empacotados com o Hermes (arte própria: blocos em pixel art e símbolos) | Somente leitura, atualizados com o app. |
| `packs/` | **Salvos automaticamente** ao instalar ou atualizar um modpack | Nome `<plataforma>-<projectId>.png`. Atualizados se o ícone do projeto mudar. Nunca apagados enquanto alguma instância os usa. |
| `custom/` | Escolhidos pelo usuário | Nome pelo SHA-256 do conteúdo (deduplicação), com o nome original guardado como metadado. "Gerenciar pasta" abre no explorador. |

A instância referencia o ícone por chave (`icon = "packs/modrinth-5FFgwNNP"`) em `instance.toml`, nunca por caminho absoluto. Assim, exportar ou importar a instância leva o ícone junto no zip.

**Origem do ícone de cada plataforma** (detalhes no `03-integracoes.md`): Modrinth `icon_url` do projeto; CurseForge `logo.thumbnailUrl` / `logo.url` do mod; Technic `logo`/`icon` da API do modpack; FTB a arte "square" do pack; `.mrpack` e zip CurseForge importados de arquivo não trazem ícone garantido, então o launcher tenta pelo hash e projeto e, se não achar, usa o padrão **[a confirmar os campos exatos de cada API]**.

**Processamento seguro:** imagens são entrada não confiável, e o caso Minecraft2Shell mostra que parsers de mídia são superfície de ataque. Por isso:

- A decodificação acontece no launcher, com o crate `image` (Rust puro, sem libpng/libjpeg nativos) e com limites: no máximo 4 MB de arquivo e 4096×4096 pixels de dimensão declarada, checados antes de decodificar. GIF usa só o primeiro quadro.
- O resultado é sempre **re-encodado** como PNG 256×256 sem metadados. O arquivo original nunca é guardado nem exibido.
- SVG e ICO ficam de fora no MVP, porque SVG é um formato complexo (scripts, referências externas) e não acrescenta valor aqui.

---

## 6. Gerenciamento de conteúdo

### 6.1 Mods — leitura de metadados

Ordem de detecção dentro do jar/zip (pode haver mais de um, como em jars multi-loader):

| Arquivo | Loader | Campos que usamos |
|---|---|---|
| `fabric.mod.json` | Fabric (e Quilt, por compatibilidade) | `id`, `version`, `name`, `description`, `authors[]` (string ou `{name}`), `icon` (string ou mapa tamanho→caminho), `depends`/`recommends`/`suggests`/`breaks`/`conflicts`, `environment`, `jars[]` (jar-in-jar), `contact.homepage/sources/issues` |
| `quilt.mod.json` | Quilt | `quilt_loader.id`, `quilt_loader.version`, `quilt_loader.metadata.{name, description, contributors, icon, contact}`, `quilt_loader.depends[]` (string ou objeto com `id`, `versions`, `optional`) |
| `META-INF/mods.toml` | Forge (1.13+) e NeoForge < 20.5 | `[[mods]]`: `modId`, `version`, `displayName`, `description`, `logoFile`, `authors`, `displayURL`. `[[dependencies.<modId>]]`: `modId`, `mandatory` (Forge) ou `type` (NeoForge), `versionRange`, `side`. Quando `version = "${file.jarVersion}"`, ler `Implementation-Version` do `META-INF/MANIFEST.MF`. |
| `META-INF/neoforge.mods.toml` | NeoForge (MC 1.20.5+) | Mesma estrutura. Dependências usam `type = "required"\|"optional"\|"incompatible"\|"discouraged"` **[a confirmar a lista completa]** |
| `mcmod.info` | Forge ≤ 1.12.2 | JSON: array de mods **ou** `{ "modListVersion": 2, "modList": [...] }`. Campos `modid`, `name`, `version`, `mcversion`, `description`, `authorList`, `logoFile`, `url`, `dependencies`. O JSON frequentemente é malformado (vírgulas sobrando, quebras de linha em strings), então o parser precisa ser tolerante. |
| `litemod.json` / `riftmod.json` | LiteLoader / Rift (legado) | Nome e versão apenas **[baixa prioridade]** |

Outros detalhes:

- **Ícone:** extrair do caminho declarado, cachear por hash do arquivo em `<data>/cache/mod-icons/` e redimensionar para 64 px.
- **Cache de metadados:** chave `(nome, tamanho, mtime)`. Abrir centenas de jars a cada abertura da aba é lento.
- **Identificação remota (para atualizar):** Modrinth via `sha1`/`sha512` do arquivo (`POST /v2/version_files`). CurseForge via **fingerprint MurmurHash2** do arquivo sem os bytes de whitespace (`0x09, 0x0A, 0x0D, 0x20`) e `POST /v1/fingerprints` **[a confirmar a semente e a lista de bytes]**.

### 6.2 Mods — operações

| Operação | Implementação |
|---|---|
| Habilitar/desabilitar | Renomear `X.jar` ↔ `X.jar.disabled`, como o Prism. Os loaders ignoram arquivos que não terminam em `.jar`. Tratar o conflito em que existem `X.jar` e `X.jar.disabled` ao mesmo tempo. |
| Remover | Mover para a lixeira do SO (padrão) ou `<instância>/.hermes/trash/`. Nunca apagar direto. |
| Atualizar / trocar versão | Consultar o provedor de origem (registrado em `.hermes/content.json`, ou descoberto via hash). Filtrar por versão do jogo e loader. Baixar para temporário e trocar atomicamente. Manter a versão anterior para "desfazer". |
| Ver dependências | Grafo a partir dos metadados. Marcar dependências **faltando** (obrigatórias sem mod correspondente), **incompatíveis** (`breaks`/`incompatible`) e **opcionais**. Ignorar IDs providos pelo próprio loader (`minecraft`, `java`, `fabricloader`, `forge`, `neoforge`, `quilt_loader`). |
| Abrir pasta / arrastar e soltar | Copiar para `mods/`, detectar duplicatas por `modId` e oferecer substituição. |

Operações de escrita na pasta de mods ficam **bloqueadas enquanto a instância roda**: no Windows o jar fica travado, e em qualquer SO trocar o arquivo sob a JVM é arriscado.

### 6.3 Outros conteúdos

| Tipo | Pasta | Notas |
|---|---|---|
| Resource packs | `resourcepacks/` (`texturepacks/` antes da 1.6.1) | Ler `pack.mcmeta` (`pack.pack_format`, `description`, que pode ser texto JSON/componente) e `pack.png`. Habilitação real fica no `options.txt` (`resourcePacks:[...]`). Recomendação: o launcher só **instala/remove**; a ordem e a ativação ficam no jogo. |
| Shader packs | `shaderpacks/` | Exige Iris (Fabric/Quilt/NeoForge) ou OptiFine. A aba mostra um aviso se nenhum dos dois estiver instalado. Pacotes são zip ou pasta com `shaders/`. |
| Data packs | `saves/<mundo>/datapacks/` | Por mundo. A aba lista mundos → data packs. Ler `pack.mcmeta`. |
| Mundos | `saves/<mundo>/` | Ler `level.dat` (NBT **comprimido gzip**): `LevelName`, `LastPlayed`, `GameType`, `Version.Name`. Ícone: `icon.png`. Ações: **backup** (zip em `<instância>/.hermes/backups/` com rotação N), **exportar** (zip), **duplicar**, **remover** (lixeira). Backup só com a instância fechada, ou avisando sobre inconsistência. |
| Screenshots | `screenshots/` | Galeria com miniaturas; copiar para a área de transferência; abrir pasta. |
| Logs | `logs/latest.log`, `logs/*.log.gz`, `logs/debug.log` | Visualizador com busca e realce de níveis. Ler `.gz` na hora. |
| Crash reports | `crash-reports/crash-*.txt` e `hs_err_pid*.log` (crash da JVM, na raiz do diretório do jogo) | Destacar "Description" e a seção de mods suspeitos. Botão "copiar para suporte". O upload para paste fica a decidir (§10). |

---

## 7. Servidores

### 7.1 Formato do `servers.dat`

- **NBT não comprimido** (confirmado na minecraft.wiki). Raiz: compound com `servers` (lista de compounds).
- Campos de cada servidor:

| Campo | Tipo | Significado |
|---|---|---|
| `name` | String | Nome exibido |
| `ip` | String | Endereço (`host`, `host:porta`, IPv6 entre colchetes) |
| `icon` | String | PNG 64×64 em **Base64, sem o prefixo** `data:image/png;base64,` |
| `acceptTextures` | Byte (0/1) | Resource pack do servidor. **Ausente = perguntar**, 1 = sempre aceitar, 0 = nunca |
| `hidden` | Byte (0/1) | Oculto da lista Multiplayer (adicionado na 1.19 pre1) |
| `acceptedCodeOfConduct` | Int | Hash do código de conduta aceito; ausente se nenhum (adicionado na 1.21.9 / 25w34a) |

- Histórico: `hideAddress` existiu de 12w42a até 1.7.6 (removido); `icon` desde 13w41a; `acceptTextures` desde 1.7.6-pre1.
- O jogo **não** guarda ali o "Conexão direta" (fica em `options.txt` como `lastServer`) nem servidores LAN.
- O jogo mantém um `servers.dat_old` como backup ao salvar **[a confirmar]**.

### 7.2 Operações pelo launcher

- **Adicionar / editar / remover / reordenar.** A ordem da lista NBT é a ordem exibida no jogo.
- **Preservar campos desconhecidos:** ler e gravar via árvore NBT genérica, não por struct fixa, para não perder `acceptedCodeOfConduct` ou campos futuros.
- **Escrita segura:** só com a instância **fechada** (o jogo regrava o arquivo ao mudar a lista e ao atualizar ícones). Gravar em `servers.dat.tmp`, fazer `fsync` e renomear atomicamente, mantendo `servers.dat.hermes-bak`.
- Ao copiar a instância, oferecer cópia do `servers.dat` (§5.3). Futuro: lista de servidores "global" sincronizada entre instâncias, opcional.

### 7.3 Ping de status

**Protocolo moderno (1.7+):**

1. Resolver SRV `_minecraft._tcp.<host>` quando a porta não for explícita. O SRV é um redirecionamento completo: o handshake usa o host e a porta do alvo.
2. Handshake (packet `0x00`): `protocol version` (VarInt; **-1** por convenção ao só pingar), `server address` (String), `port` (u16), `next state = 1`.
3. Status Request (`0x00`, vazio) → Status Response (`0x00`, JSON): `version.{name, protocol}`, `players.{max, online, sample[]}`, `description` (componente de texto), `favicon` (data URI PNG 64×64), `enforcesSecureChat`.
4. Ping Request (`0x01`, Long) → Pong (`0x01`, mesmo Long). A latência é medida aqui.
5. Se o JSON vier inválido, cair para o legado.

**Protocolo legado (pré-1.7):**

| Versões do servidor | Requisição | Resposta |
|---|---|---|
| 1.6 | `FE 01 FA` + plugin message `MC|PingHost` (protocolo, host, porta) | `0xFF` (kick) com string UTF-16BE: `§1\0<protocolo>\0<versão>\0<MOTD>\0<online>\0<máx>` **[a confirmar o separador NUL nesta variante]** |
| 1.4–1.5 | `FE 01` | mesmo formato de 1.6 |
| Beta 1.8–1.3 | `FE` | `0xFF` com `MOTD§online§máx` |

Estratégia: tentar o moderno primeiro, com fallback para o legado em caso de erro, e timeout total de ~5 s por servidor. Os pings rodam **fora do sandbox do jogo** (no processo do launcher), com concorrência limitada (ex.: 8 simultâneos).

Exibição: MOTD com formatação (códigos `§` e componentes JSON), contagem de jogadores, versão, latência e ícone. Avisar quando `version.protocol` não corresponder ao protocolo da instância. A tabela versão → protocolo vem de dados externos **[a definir a fonte]**.

Atualizar o `icon` no `servers.dat` com o favicon obtido é opcional e só com o jogo fechado.

### 7.4 "Entrar direto no servidor"

| Versão | Mecanismo |
|---|---|
| **1.20+ (23w14a)** | `--quickPlayMultiplayer <endereço>`. Também `--quickPlaySingleplayer <pasta do mundo>`, `--quickPlayRealms <id>` e `--quickPlayPath <arquivo de log>`. Em `arguments.game`, esses argumentos são condicionados às features `has_quick_plays_support`, `is_quick_play_singleplayer`, `is_quick_play_multiplayer` e `is_quick_play_realms`. Basta ativar a feature, e o template do JSON insere o argumento. |
| **< 1.20** | `--server <host> --port <porta>`, anexados manualmente aos argumentos do jogo, como o Prism faz. Suportados desde ~1.6 **[a confirmar a faixa exata e se ainda funcionam em 1.20+]**. |
| **Applet/legado (pré-1.6)** | Parâmetros `server`/`port` do applet **[a confirmar; baixa prioridade]** |

Com `--server`, o cliente não resolve SRV em algumas versões antigas **[a confirmar]**. Por isso, o launcher resolve o SRV antes e passa host e porta finais.

UI: botão "Jogar neste servidor" na aba Servidores, opção "Entrar automaticamente em" nas configurações da instância, e atalho de desktop com servidor.

---

## 8. Controles (keybinds)

### 8.1 Armazenamento no vanilla

O `options.txt` fica no diretório do jogo da instância. O formato é uma linha `nome:valor` por opção; o separador é o **primeiro** `:`. Keybinds usam o prefixo `key_` + o ID da ação.

**Formato 1.13+ (desde 17w43a, migração do LWJGL 2 para o 3):**

```
key_key.forward:key.keyboard.w
key_key.attack:key.mouse.left
key_key.pickItem:key.mouse.middle
key_key.smoothCamera:key.keyboard.unknown
```

- Teclado: `key.keyboard.<nome>` (`left.shift`, `keypad.0`, `grave.accent`, `f3`...). O prefixo `key.keyboard.` veio em 17w45a.
- Mouse: `key.mouse.left|right|middle` e `key.mouse.4`, `key.mouse.5`...
- Sem tecla: `key.keyboard.unknown` desde 17w49a (antes: `key.keyboard.-1`).
- Na 26.3 Snapshot 4, códigos válidos mas sem nome passaram de `scancode.###` para `key.keyboard.###`. A wiki também cita mudanças de mapeamento de teclas via SDL na 26.4 **[a confirmar o impacto no formato]**.

**Formato pré-1.13 (LWJGL 2):**

```
key_key.forward:17      (W)
key_key.jump:57         (Espaço)
key_key.sneak:42        (Shift esquerdo)
key_key.attack:-100     (botão esquerdo)
key_key.use:-99         (botão direito)
key_key.pickItem:-98    (botão do meio)
```

- Teclado: códigos de `org.lwjgl.input.Keyboard` (scancodes estilo DirectInput; `0` = sem tecla).
- Mouse: `botão − 100` (esquerdo −100, direito −99, meio −98, botão 4 = −97...). O binding de mouse em Java chegou no 1.8-pre **[a confirmar; a minecraft.wiki cita "números negativos" sem listar os valores]**.
- Versões antigas (alpha/beta inicial) usavam nomes como `key_Forward`, `key_Jump`, renomeados para `key_key.forward` etc. **[a confirmar a versão exata do rename]**.

**Modificadores:**

- O vanilla **não** tem modificadores (combinações) para keybinds.
- **Forge e NeoForge** adicionam `KeyModifier` (`NONE`, `SHIFT`, `CONTROL`, `ALT`). O valor é gravado como `<tecla>:<MODIFICADOR>` quando o modificador não é `NONE`. Linha resultante:
  ```
  key_key.inventory:key.keyboard.e:SHIFT
  ```
  Confirmado no patch do NeoForge (`Options.java.patch`, branch 1.21.x): grava `saveString() + ":" + getKeyModifier()` e, ao ler, faz `split(":")` com `[0]` = tecla e `[1]` = modificador. A grafia `CONTROL` vem da API do Forge. Para Forge (não NeoForge), assumimos o mesmo formato **[a confirmar no código do Forge]**.
- **Fabric** não tem modificadores nativos. Mods como Amecs adicionam os seus, possivelmente em arquivo próprio **[a confirmar]**.

### 8.2 Keybinds vanilla e quando surgiram

Fonte: minecraft.wiki, *Options.txt (Java Edition)*. Os padrões estão no formato 1.13+.

| ID (`key_...`) | Padrão | Desde | Observações |
|---|---|---|---|
| `key.forward` / `left` / `back` / `right` | W / A / S / D | b1.0 | antes `key_Forward` etc. |
| `key.jump` | space | b1.0 | |
| `key.sneak` | left.shift | b1.0 | |
| `key.drop` | q | b1.0 | |
| `key.inventory` | e | b1.0 | |
| `key.chat` | t | b1.0 | |
| `key.attack` | mouse.left | b1.8 | |
| `key.use` | mouse.right | b1.8 | antes `key_Build` |
| `key.playerlist` | tab | b1.8 | |
| `key.pickItem` | mouse.middle | b1.8 | |
| `key.fog` | — | b1.0 | **removido** em b1.8 |
| `key.command` | slash | 1.3.1 | |
| `key.sprint` | left.control | 1.7.2 | |
| `key.screenshot` | f2 | 1.7.2 | |
| `key.togglePerspective` | f5 | 1.7.2 | |
| `key.smoothCamera` | (sem tecla) | 1.7.2 | |
| `key.hotbar.1` … `key.hotbar.9` | 1 … 9 | 1.7.2 | |
| `key.fullscreen` | f11 | 1.7.4 | |
| `key.streamStartStop`, `streamPauseUnpause`, `streamCommercial`, `streamToggleMic` | — | 1.7.x | **removidos** em 15w31a (1.9) |
| `key.spectatorOutlines` | (sem tecla) | 1.8 | |
| `key.swapHands` → `key.swapOffhand` | f | 1.9 → renomeado na 1.16 | ação da mão secundária |
| `key.saveToolbarActivator` | c | 1.12 | criativo |
| `key.loadToolbarActivator` | x | 1.12 | criativo |
| `key.advancements` | l | 1.12 | |
| `key.socialInteractions` | p | 1.16.4 | substituído por `key.otherPlayers` na 26.4 (snapshot) |
| `key.quickActions` | g | 1.21.6 | |
| `key.spectatorHotbar` | mouse.middle | 1.21.9 | |
| `key.toggleGui` | f1 | 1.21.11 | antes era fixo no código |
| `key.toggleSpectatorShaderEffects` | f4 | 1.21.11 | |
| `key.debug.overlay`, `key.debug.modifier` e cerca de 20 `key.debug.*` | f3 + letras | 1.21.11 | ex.: `key.debug.reloadChunk` (a), `showHitboxes` (b), `showChunkBorders` (g), `copyLocation` (c) |
| `key.friends` | o | 26.2 | |
| `key.otherPlayers` | p | 26.4 (snapshot) | |
| `key.repeatRecipeOrTrade` | r | 26.4 (snapshot) | |

Também existem keybinds de 1º de abril (`key.potato`, `key.boss_mode`, `key.decrease_view`, `key.increase_view`). Elas só aparecem nas versões de brincadeira.

### 8.3 Modelo de dados (mapeamento por faixa de versão)

As versões do jogo não seguem semver (`1.21.11`, `26.1`, `24w14a`, `b1.8`). Por isso, as faixas usam a **ordem do manifest** (`releaseTime`), e não comparação de strings. Para versões 1.9+ dá para usar o **DataVersion**, se disponível, mas o `releaseTime` cobre todas.

```rust
/// Catálogo embarcado (TOML/JSON versionado no repositório do Hermes)
struct KeyActionDef {
    id: &'static str,                 // "key.swapOffhand"
    category: &'static str,           // "key.categories.inventory"
    ranges: Vec<KeyActionRange>,      // ID, padrão e formato podem mudar ao longo do tempo
}
struct KeyActionRange {
    since: VersionRef,                // ex.: "1.16" (id de versão do manifest)
    until: Option<VersionRef>,        // exclusivo; None = vigente
    storage_id: &'static str,         // "key.swapHands" na faixa 1.9..1.16
    default: KeyRef,                  // tecla padrão nessa faixa
}

enum KeyRef {
    Unbound,
    Keyboard(KeyName),                // nome canônico (estilo GLFW): "w", "left.shift"
    Mouse(u8),                        // 0=left, 1=right, 2=middle, 3.. extras
}

enum KeyCodec { Lwjgl2Numeric, NamedV1 /* 17w43a+ */, NamedV2 /* 26.3-snap4+, se necessário */ }

struct Binding {
    action: String,                   // storage_id efetivo
    key: KeyRef,
    modifier: Option<Modifier>,       // só Forge/NeoForge
    origin: BindingOrigin,            // Vanilla | Mod { mod_id } | Desconhecido
}
```

- **`KeyCodec`** converte `KeyRef` ↔ texto do `options.txt`. O `Lwjgl2Numeric` precisa de uma tabela LWJGL2 → nome canônico (≈ 130 entradas) e da regra `−100 + botão` para o mouse.
- **Fronteira do codec:** 17w43a. Versões entre 17w43a e 17w49a têm grafias transitórias (`key.keyboard.-1`, nomes sem prefixo). Proposta: **suporte somente leitura** para essas e escrita apenas em releases **[decisão em aberto]**.
- O catálogo é **dado**, não código. Pode ser atualizado sem recompilar o launcher (baixado junto com os metadados).

### 8.4 Detecção de conflitos

- Conflito = duas ações com a mesma `(tecla, modificador)` **no mesmo contexto**. O vanilla trata todas as keybinds como globais e marca em vermelho qualquer duplicata. Algumas duplicatas são intencionais e válidas no próprio vanilla:
  - `key.debug.overlay` e `key.debug.modifier` (ambas F3);
  - `key.spectatorHotbar` e `key.pickItem` (botão do meio, contextos diferentes);
  - `key.debug.copyLocation` e `key.debug.crash` (C, combinadas com F3).
- Proposta: lista de **pares tolerados** no catálogo e três níveis de alerta: **conflito** (vermelho), **conflito tolerado** (cinza, com explicação) e **conflito com mod** (amarelo, porque o Forge/NeoForge tem contextos `IN_GAME`/`GUI` e pode não ser conflito real **[a confirmar]**).
- Teclas reservadas pelo SO (Win, Alt+Tab, Cmd+Q) geram aviso informativo.

### 8.5 Escrita segura do `options.txt`

1. **Só com a instância fechada.** O jogo grava `options.txt` ao mudar opções e ao sair, sobrescrevendo qualquer alteração externa. A UI bloqueia a edição e mostra "Feche o jogo para editar".
2. **Ler e preservar tudo.** Parser de linhas que mantém a ordem, linhas desconhecidas (opções de mods, `key_` de mods, opções futuras) e valores intocados byte a byte. Só as linhas alteradas são reescritas.
3. **Backup:** `options.txt.hermes-bak` (último) e, opcionalmente, rotação em `.hermes/backups/options/`.
4. **Escrita atômica:** temporário → `fsync` → rename.
5. **Codificação:** UTF-8, sem BOM, com quebra de linha `\n` **[a confirmar se o jogo grava `\n` também no Windows; preservar a quebra detectada no arquivo]**.
6. **Arquivo de mods:** o `optionsof.txt` do OptiFine e os arquivos em `config/` não são tocados.

### 8.6 Instância nova sem `options.txt`

O campo `version` (DataVersion) é crítico. Segundo a minecraft.wiki, **se ele estiver ausente, o arquivo é substituído pelos padrões**. Gerar um `options.txt` "parcial", só com keybinds, faria o jogo descartá-lo. Há duas opções:

- **(A) Aplicar após o primeiro lançamento (recomendada para o MVP).** A instância guarda as keybinds desejadas em `.hermes/pending-options.json`. No primeiro lançamento, o jogo cria `options.txt`. Ao fechar, o launcher aplica as pendências (o efeito aparece no 2º lançamento) **[a confirmar a UX: talvez lançar uma vez em modo "preparar" seja pior]**.
- **(B) Gerar com DataVersion correto.** O DataVersion de cada versão está em `version.json` dentro do client jar (`world_version`) **[a confirmar o nome do campo]**. O launcher pode extraí-lo e gerar `version:<n>` + keybinds + `lang`. O jogo então completa o resto com os padrões. Para versões sem DataVersion (pré-15w32a), as linhas ausentes simplesmente recebem os padrões **[a confirmar o comportamento em versões antigas]**.
- **Template global de opções:** o usuário define "keybinds e idioma padrão para novas instâncias" (convertidos pelo codec da versão). É o principal ganho de UX.

### 8.7 Keybinds de mods (futuro)

- **Fabric** (via `KeyBindingHelper`), **Forge** e **NeoForge** registram `KeyMapping`s que o vanilla grava no **mesmo `options.txt`**, com `key_<id>`. Exemplo: `key_key.journeymap.map_toggle_alt:key.keyboard.j`. Ou seja, o editor já os vê como "linhas desconhecidas com prefixo `key_`".
- **Atribuição ao mod:** o prefixo do ID costuma conter o modid, mas isso é convenção, não regra. Melhor varrer os jars e procurar a chave de tradução nos arquivos de idioma.
- **Nomes legíveis:** arquivos de idioma dentro do jar, `assets/<modid>/lang/<locale>.json` (1.13+) ou `.lang` no formato `chave=valor` (pré-1.13, com locale `en_US`). Fallback: `en_us`, depois o próprio ID. Categoria: chave de tradução da categoria (`key.categories.*` ou do mod).
- **Nomes vanilla:** `assets/minecraft/lang/en_us.json` está dentro do client jar; os outros idiomas vêm do asset index (`minecraft/lang/pt_br.json`).
- **Padrões de mods** não ficam no `options.txt` até o primeiro save, e não temos como saber o padrão sem executar o mod. Mostrar "padrão desconhecido" e não oferecer "restaurar padrão" para essas keybinds.

---

## 9. Outras opções do `options.txt`

**Princípio: não duplicar o menu do jogo.** O jogo tem UI própria, validação, migração entre versões e efeitos imediatos. Opções editadas por fora podem ser sobrescritas ou interpretadas de outra forma pela versão. Só expomos o que tem **valor antes do primeiro lançamento** ou **valor entre instâncias**.

| Opção | Expor? | Motivo |
|---|---|---|
| `lang` | **Sim** (no template de nova instância e nas configurações da instância) | O primeiro lançamento já sai no idioma do usuário. Formato: `pt_br` (1.11+) e `pt_BR` (antes) **[a confirmar a versão exata da mudança para minúsculas]**. |
| `fullscreen` | **Sim** (via §3.7) | Já é opção de lançamento. |
| `key_*` | **Sim** (§8) | Principal motivação. |
| `narrator` | Talvez | Evita o narrador ligado por acidente (Ctrl+B) e a tela de onboarding de acessibilidade (`onboardAccessibility`) **[a confirmar o nome e a versão]**. |
| `fov` | **Não** | Está no menu do jogo. Além disso, as fontes divergem quanto ao formato armazenado: a wiki descreve um inteiro de 30–110, mas o código moderno grava o valor normalizado `(graus − 70) / 40` (ex.: `fov:0.0`) **[a confirmar]**. Risco de gravar errado. |
| `guiScale`, `renderDistance`, `maxFps`, `resourcePacks` | **Não** | Menu do jogo. `resourcePacks` tem semântica de ordem e IDs que mudou entre versões. |
| `lastServer` | Não | Interno. |

Recurso alternativo de valor: **"Copiar opções de outra instância"** (seletivo: keybinds / idioma / vídeo / tudo). Copiar não exige interpretar valores, desde que a versão seja igual. Com versões diferentes, só keybinds (via codec) e idioma.

---

## 9.1 Tempo de jogo por instância

**O que exibir (protótipo):**

| Local | Conteúdo |
|---|---|
| Card da biblioteca | Chip com ampulheta e total compacto (`41 h`, `10.532 h`; abaixo de 1 h: `25 min`; nunca jogada: `—`), mais "jogado há …" ao lado. |
| Cabeçalho da Biblioteca | Soma de todas as instâncias visíveis: `11.287 h jogadas`. Respeita o filtro ativo (ex.: só Fabric). |
| Cabeçalho da instância | Bloco de estatísticas: **Tempo jogado** (`41 h 12 min`), **Última sessão** (duração + quando) e **Sessões**. |
| Ordenação | "Ordenar: Tempo jogado" na Biblioteca. A visão em lista ganha a coluna "Tempo jogado". |

Os números usam a formatação do idioma (`10.532 h` em pt-BR, `10,532 h` em en-US). Acima de 100 h, os minutos somem do card mas continuam no cabeçalho da instância.

**Como medir:**

- Uma sessão começa quando o processo do jogo é criado e termina quando ele sai. O launcher mede com relógio monotônico, porque é ele que supervisiona o processo dentro do Job Object. Crashes contam até a saída do processo.
- Sessões com menos de 10 s (crash na inicialização) entram no histórico mas não somam tempo.
- Opção "Contar só com a janela em foco" (desligada por padrão): pausa a contagem quando a janela do jogo perde o foco ou é minimizada.
- Persistência em `instances/<id>/playtime.toml`: `total_secs`, `sessions`, `last_session { start, duration_secs, exit_code }` e um histórico rotativo das últimas 100 sessões. O arquivo é gravado a cada 60 s durante a sessão (escrita atômica), para não perder tempo se o launcher fechar de forma abrupta.
- Ao **duplicar** uma instância, o tempo zera, com a opção "manter histórico". Ao **importar** do Prism/MultiMC, vêm `totalTimePlayed` e `lastTimePlayed` de `instance.cfg` **[a confirmar nomes das chaves]**. Do launcher oficial não há o que importar.
- O tempo nunca sai da máquina (sem telemetria).

---

## 10. Decisões em aberto

1. **Provedor padrão de Java:** Mojang (fiel ao launcher oficial, sem Linux arm64 nem Java 8 arm64) ou Adoptium (mais plataformas, sem Java 8 arm64)? Proposta: Mojang → Adoptium → Azul, nessa ordem, por plataforma.
2. **Runtimes em instâncias com Java 8 em Apple Silicon:** Zulu 8 arm64 nativo ou Mojang `jre-legacy` x64 via Rosetta? As natives do LWJGL 2 não têm arm64, o que talvez **force** x64 + Rosetta **[a confirmar]**.
3. **Herança por grupo:** vale a complexidade no MVP ou fica só Global → Instância?
4. **Preset de GC padrão:** "padrão do launcher oficial" (conservador) ou "G1 Aikar adaptado"? Precisa de benchmark com modpacks reais.
5. **ZGC automático** para `Xmx ≥ 8 GB` e Java 21+? Ou só opt-in?
6. **Validação de flags:** sempre antes do lançamento (com cache) ou só ao salvar as configurações?
7. **Comandos customizados fora do sandbox:** permitir? Com qual nível de confirmação?
8. **GPU dedicada no Windows:** gravar a preferência no registro do usuário afeta o `javaw.exe` globalmente. Aceitável só para runtimes gerenciados?
9. **Keybinds em instância nova:** estratégia A (aplicar após o 1º lançamento) ou B (gerar com DataVersion)?
10. **Suporte a snapshots 17w43a–17w49a** no codec de keybinds (somente leitura?).
11. **Upload de logs e crash reports** (mclo.gs ou similar): privacidade, consentimento e remoção de tokens e caminhos de usuário.
12. **Fonte da tabela versão → protocolo** para o aviso de incompatibilidade no ping.
13. **Lista de servidores global** sincronizada entre instâncias: vale a pena?
14. **Edição com o jogo aberto:** bloquear totalmente, ou permitir com "aplicar ao fechar" (fila de mudanças pendentes)?
15. **Versões experimentais** (Combat Tests etc.): fonte de metadados e suporte.

---

## Anexo A — Campos de UI propostos

### A.1 Configurações da instância → Java

| Seção ("Sobrescrever") | Campo | Tipo | Padrão |
|---|---|---|---|
| Instalação | Java | dropdown: **Automático (recomendado)** / Java detectados (vendor, versão, arquitetura) / Procurar… | Automático |
| | Baixar Java automaticamente quando necessário | checkbox | ligado (global) |
| | Ignorar verificação de compatibilidade | checkbox | desligado |
| | Botões | "Detectar novamente", "Testar", "Gerenciar Java…" | — |
| | Indicador | requisito da versão (ex.: "Requer Java 21") + status ✓/⚠ | — |
| Memória | Memória máxima (Xmx) | slider + campo em MiB, com marca "Recomendado" | recomendado pela heurística (vanilla: 4096) |
| | Memória mínima (Xms) | campo em MiB | `min(Xmx, 1024)` |
| | PermGen (MiB) | campo (visível só para Java ≤ 7) | 128 |
| | Pré-alocar memória (AlwaysPreTouch) | checkbox (avançado) | desligado |
| Argumentos JVM | Coletor de lixo | dropdown: Padrão do launcher oficial / G1 otimizado (Aikar) / ZGC geracional (Java 21+) / Shenandoah / Nenhum | Padrão do launcher oficial |
| | Argumentos JVM adicionais | texto multilinha + modo Substituir/Acrescentar | vazio |
| | Validar argumentos | botão + validação automática antes do lançamento | ligada |
| Jogo | Argumentos adicionais do jogo | texto | vazio |
| | Entrar automaticamente em | nenhum / servidor (endereço) / mundo | nenhum |
| Janela | Largura × Altura | 2 campos | 854 × 480 |
| | Iniciar em tela cheia | checkbox | desligado |
| | Iniciar maximizada | checkbox | desligado |
| | Ao iniciar o jogo, o launcher deve | dropdown: manter aberto / minimizar / fechar e reabrir ao sair | manter aberto |
| | Mostrar console ao iniciar / ao travar | 2 checkboxes | desligado / ligado |
| Ambiente | Variáveis de ambiente | tabela chave/valor (+ ver herdadas) | vazio |
| Comandos | Comando pré-lançamento | texto | vazio |
| | Comando wrapper | texto | vazio |
| | Comando pós-saída | texto | vazio |
| | Executar comandos fora do sandbox | checkbox (avançado, com aviso) | desligado |
| Desempenho | Preferir GPU dedicada | checkbox | desligado |
| | Usar GameMode (Linux) | checkbox | desligado |
| | Usar MangoHud (Linux) | checkbox | desligado |

### A.2 Mods

- **Barra superior:** busca, filtro (todos / ativos / desativados / com atualização / com problemas), "Adicionar arquivo…", "Procurar mods" (Modrinth/CurseForge), "Verificar atualizações", "Atualizar tudo", "Abrir pasta".
- **Colunas da lista:** [checkbox ativo], ícone, nome, versão, autores, mod ID, loader declarado, arquivo, tamanho, origem (Modrinth/CurseForge/local), status (atualização disponível, dependência faltando, incompatível).
- **Painel de detalhes:** descrição, links (homepage, fontes, issues), dependências (obrigatórias / opcionais / incompatíveis, com estado), "Dependente de" (reverso), lista de versões disponíveis com "Trocar para esta versão", ações Ativar/Desativar, Atualizar, Remover, Mostrar no explorador.
- **Ações em lote:** ativar, desativar, remover, atualizar seleção.
- **Estado bloqueado** com a instância em execução.

### A.3 Servidores

- **Lista:** ícone, nome, endereço, MOTD (formatado), jogadores (online/máx), versão, latência, indicador "oculto" e indicador de incompatibilidade de versão.
- **Ações:** Adicionar, Editar, Remover, Mover para cima/baixo (e arrastar), Atualizar status (um/todos), **Jogar neste servidor**, Copiar endereço.
- **Diálogo Adicionar/Editar:** Nome; Endereço; Resource packs do servidor (Perguntar / Sempre / Nunca → `acceptTextures` ausente/1/0); Oculto na lista do jogo (`hidden`).
- **Rodapé:** "Edição disponível apenas com o jogo fechado" quando aplicável; "Copiar servidores de outra instância…".

### A.4 Controles

- **Cabeçalho:** versão da instância e codec detectado (ex.: "Formato 1.13+"), busca, filtro por categoria (Movimento, Jogabilidade, Inventário, Criativo, Multijogador, Diversos, Interface, Depuração, Mods), "Mostrar keybinds de mods".
- **Linhas:** nome traduzido, ID (`key.forward`), tecla atual (botão de captura de tecla/mouse), modificador (só Forge/NeoForge: Nenhum/Shift/Ctrl/Alt), padrão, "Restaurar padrão", indicador de conflito (vermelho/cinza/amarelo) com tooltip listando as ações em conflito.
- **Ações globais:** Restaurar todos os padrões, Importar de outra instância, Aplicar ao template de novas instâncias, Exportar/Importar perfil de controles (arquivo `.json` do Hermes, convertido pelo codec da versão).
- **Estados:** bloqueado com o jogo aberto; "options.txt ainda não existe: as alterações serão aplicadas após o primeiro lançamento" (estratégia A); backup automático indicado ("Último backup: …").

---

## Fontes

- minecraft.wiki — *Options.txt (Java Edition)*: https://minecraft.wiki/w/Options.txt_(Java_Edition)
- minecraft.wiki — *Key codes*: https://minecraft.wiki/w/Key_codes
- minecraft.wiki — *Servers.dat format*: https://minecraft.wiki/w/Servers.dat_format
- minecraft.wiki — *Quick Play*: https://minecraft.wiki/w/Quick_Play
- minecraft.wiki — *Client.json* (javaVersion, features de argumentos): https://minecraft.wiki/w/Client.json
- minecraft.wiki — *Java Edition protocol / Server List Ping*: https://minecraft.wiki/w/Java_Edition_protocol/Server_List_Ping
- wiki.vg (arquivo) — *Game files* (manifest de runtimes Java): https://wiki.vg/Game_Files
- Manifest de runtimes da Mojang (consultado em 2026-12-07): https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json
- Adoptium API v3 (consultada em 2026-12-07): https://api.adoptium.net/v3/info/available_releases e `/v3/assets/latest/{major}/hotspot`
- Prism Launcher — `launcher/java/JavaUtils.cpp` (detecção): https://github.com/PrismLauncher/PrismLauncher/blob/develop/launcher/java/JavaUtils.cpp
- Prism Launcher — `libraries/javacheck/JavaCheck.java`: https://github.com/PrismLauncher/PrismLauncher/blob/develop/libraries/javacheck/JavaCheck.java
- NeoForge — `patches/net/minecraft/client/Options.java.patch` (KeyModifier no options.txt): https://github.com/neoforged/NeoForge/blob/1.21.x/patches/net/minecraft/client/Options.java.patch
- Forge docs — *Key Mappings*: https://docs.minecraftforge.net/en/latest/misc/keymappings/
- OpenJDK JEPs: 439 (ZGC geracional, JDK 21), 474 (geracional como padrão, JDK 23), 490 (remoção do modo não geracional, JDK 24), 404/521 (Shenandoah geracional), 483/514 (AOT cache): https://openjdk.org/jeps/
- Flags de Aikar: https://docs.papermc.io/paper/aikars-flags
