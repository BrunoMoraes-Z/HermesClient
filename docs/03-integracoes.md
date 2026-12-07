# 03 — Integrações externas

> **Projeto:** Hermes Client — launcher de Minecraft: Java Edition para desktop (Rust + GPUI)
> **Fase:** documentação técnica (sem código de aplicação)
> **Escopo deste documento:** todas as integrações com serviços de terceiros: autenticação Microsoft/Xbox/Minecraft, skins e capas, metadados de versões da Mojang, mod loaders, plataformas de conteúdo (Modrinth, CurseForge, Technic, FTB, ATLauncher), atualização de mods, cache, rate limiting e conformidade.
> **Última revisão:** 2026-12-07

Convenções:

- **[a confirmar]** marca informação não documentada oficialmente, obtida de documentação comunitária (minecraft.wiki / antigo wiki.vg), de código-fonte de outros launchers (principalmente Prism Launcher) ou que pode ter mudado. Antes de implementar, valide contra a API real.
- Trechos JSON são ilustrativos, abreviados com `…`.
- "Prism" = Prism Launcher (GPL-3.0). Usamos o comportamento dele como referência, mas **não copiamos código**. Copiar código GPL obrigaria o Hermes a adotar uma licença compatível.

---

## Sumário

1. [Contas Microsoft](#1-contas-microsoft)
2. [Skins e capas](#2-skins-e-capas)
3. [Metadados de versões (Mojang)](#3-metadados-de-versões-mojang)
4. [Mod loaders](#4-mod-loaders)
5. [Plataformas de conteúdo](#5-plataformas-de-conteúdo)
6. [Atualização de mods](#6-atualização-de-mods)
7. [Cache, rate limiting, User-Agent, conformidade e modo offline](#7-cache-rate-limiting-user-agent-conformidade-e-modo-offline)
8. [Tabela resumida de endpoints](#8-tabela-resumida-de-endpoints)
9. [Decisões em aberto](#9-decisões-em-aberto)
10. [Referências](#10-referências)

---

## 1. Contas Microsoft

### 1.1 Visão geral da cadeia

Desde 2020–2022 o Minecraft: Java Edition só autentica contas Microsoft (MSA). As contas Mojang legadas foram migradas e o endpoint Yggdrasil (`authserver.mojang.com`) foi desativado para login. A cadeia completa é:

```
[Usuário] --OAuth 2.0--> Microsoft Identity Platform (Entra ID, tenant "consumers")
      => MSA access_token (+ refresh_token)
  --> Xbox Live user.auth (RPS ticket)          => XBL user token + uhs (user hash)
  --> XSTS authorize (RP = rp://api.minecraftservices.com/) => XSTS token
  --> api.minecraftservices.com/authentication/login_with_xbox => Minecraft access_token (≈24 h)
  --> /entitlements/mcstore                     => posse do jogo
  --> /minecraft/profile                        => UUID, nome, skins, capas
```

O **Minecraft access token** (JWT, `expires_in` = 86400 s) é o que vai para o jogo em `--accessToken`, junto com `--uuid`, `--username` e `--userType msa`.

### 1.2 Registro do aplicativo no Microsoft Entra ID (Azure)

Passos (portal Azure → *Microsoft Entra ID* → *App registrations* → *New registration*):

| Campo | Valor recomendado | Observação |
|---|---|---|
| Supported account types | **Personal Microsoft accounts only** | A documentação comunitária indica que o tenant precisa ser `consumers`. Com `common` ou tenant ID ocorrem erros, e contas corporativas/escolares (Entra ID) não fazem login no Minecraft. |
| Platform | **Mobile and desktop applications** | É um cliente público: **não existe client secret**. Nunca crie nem embuta um secret. |
| Redirect URI | `http://127.0.0.1` e/ou `http://localhost` | Para loopback, a Microsoft aceita qualquer porta em tempo de execução, e a documentação de restrições de redirect URI recomenda `127.0.0.1` em vez de `localhost`. Valide no registro real **[a confirmar]**. |
| Allow public client flows | **Yes** | Obrigatório para o *device code flow*. |
| API permissions | `XboxLive.signin` e `offline_access` | `XboxLive.signin` não aparece como permissão delegada comum do Graph. Ela é solicitada via `scope` em tempo de execução. |

#### 1.2.1 Aprovação obrigatória pela Mojang/Microsoft (ponto crítico)

- Apps Entra ID **criados a partir de maio/2023** precisam de **aprovação manual** para acessar a API do Minecraft. A solicitação é feita no formulário **`https://aka.ms/mce-reviewappid`**, informando *Client ID* e *Tenant ID* (fonte: minecraft.wiki, *Microsoft authentication*; documentação do `minecraft-launcher-lib`; PR do HeliosLauncher).
- Sem aprovação, todo o fluxo Microsoft/Xbox/XSTS funciona, mas `login_with_xbox` retorna **HTTP 403**. Desenvolvedores relatam a mensagem *"Invalid app registration, see aka.ms/AppRegInfo"* (Microsoft Q&A).
- Relatos comunitários citam até ~24 h de propagação **após** a aprovação. Não há SLA público para a análise, que pode levar semanas ou ser negada **[a confirmar]**.
- O Hermes não deve reutilizar client IDs de outros launchers, nem o do Prism (`c36a9fb6-…`, cedido sob os termos da Microsoft Identity Platform) nem o do launcher oficial (`00000000402b5328`, usado por bibliotecas antigas com o fluxo `login.live.com`). Isso viola os termos de uso e pode levar à revogação.
- Durante o desenvolvimento, antes da aprovação: (a) trabalhar com conta offline e mocks de `api.minecraftservices.com`; (b) permitir que desenvolvedores informem um client ID próprio (já aprovado) via variável de ambiente/config de build, nunca hardcoded no repositório público.

> **Consequência para o planejamento:** a aprovação do client ID está no **caminho crítico** do lançamento. Solicite assim que houver nome, site/página do projeto e política de privacidade publicada, que são o mínimo razoável para o formulário **[a confirmar quais campos o formulário exige]**.

### 1.3 Fluxos OAuth 2.0

Endpoints (Microsoft Identity Platform v2, tenant `consumers`):

- Autorização: `https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize`
- Token: `https://login.microsoftonline.com/consumers/oauth2/v2.0/token`
- Device code: `https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode`

**Escopos:** `XboxLive.signin offline_access`. `offline_access` é o que faz o servidor emitir um `refresh_token`. O Prism usa a grafia `XboxLive.SignIn XboxLive.offline_access`. Ambas aparecem na prática, e adotaremos a forma documentada na minecraft.wiki (`XboxLive.signin offline_access`) **[a confirmar se há diferença funcional]**.

#### 1.3.1 Authorization Code + PKCE com loopback (fluxo principal recomendado)

1. Gerar `code_verifier` (43–128 caracteres aleatórios), `code_challenge = BASE64URL(SHA256(verifier))` e `state` aleatório.
2. Subir um servidor HTTP efêmero em `127.0.0.1:<porta livre>`, só no loopback e com timeout de ~5 min.
3. Abrir o navegador do sistema em:
   ```
   GET /consumers/oauth2/v2.0/authorize
     ?client_id=<CLIENT_ID>
     &response_type=code
     &redirect_uri=http://127.0.0.1:<porta>
     &scope=XboxLive.signin%20offline_access
     &code_challenge=<challenge>&code_challenge_method=S256
     &state=<state>
     &prompt=select_account
   ```
   `prompt=select_account` facilita adicionar várias contas.
4. Receber `?code=…&state=…` no loopback, validar `state`, responder com uma página HTML "pode fechar esta aba" e encerrar o servidor.
5. Trocar o código:
   ```
   POST /consumers/oauth2/v2.0/token   (application/x-www-form-urlencoded)
   client_id=…&grant_type=authorization_code&code=…&redirect_uri=…&code_verifier=…&scope=XboxLive.signin offline_access
   ```

**Navegador do sistema vs. webview embutida.** GPUI não tem webview. Embutir uma via `wry` exigiria WebView2/WebKitGTK e acoplamento de janelas. Além disso, a recomendação da IETF (RFC 8252) é usar o navegador do sistema, que aproveita a sessão já autenticada e é mais confiável para o usuário. **Recomendação: navegador do sistema + loopback.** Não usar webview.

#### 1.3.2 Device Code (fluxo alternativo)

Útil quando não há navegador local (SSH, Steam Deck em modo jogo) ou o loopback é bloqueado por firewall/antivírus.

```
POST /consumers/oauth2/v2.0/devicecode   client_id=…&scope=XboxLive.signin offline_access
→ { "device_code": "…", "user_code": "ABCD-EFGH", "verification_uri": "https://www.microsoft.com/link",
    "expires_in": 900, "interval": 5, "message": "…" }

loop a cada `interval` s:
POST /consumers/oauth2/v2.0/token
  grant_type=urn:ietf:params:oauth:grant-type:device_code&client_id=…&device_code=…
  → erro "authorization_pending" (continuar) | "slow_down" (+5 s no intervalo)
  → "authorization_declined" | "expired_token" (abortar) | 200 com tokens
```

A UI mostra o `user_code` grande, com botão "copiar" e link clicável, e QR code opcional. Exige *Allow public client flows* no registro.

**Decisão proposta:** PKCE+loopback como padrão, device code como opção "Entrar em outro dispositivo".

### 1.4 Xbox Live → XSTS → Minecraft

**(a) Xbox Live user token**

```
POST https://user.auth.xboxlive.com/user/authenticate
Content-Type: application/json   Accept: application/json
{
  "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": "d=<MSA access_token>" },
  "RelyingParty": "http://auth.xboxlive.com",
  "TokenType": "JWT"
}
→ { "IssueInstant": "…", "NotAfter": "…", "Token": "<XBL>", "DisplayClaims": { "xui": [ { "uhs": "<userhash>" } ] } }
```

O prefixo `d=` é necessário para tokens obtidos com client ID próprio (Entra).

**(b) XSTS**

```
POST https://xsts.auth.xboxlive.com/xsts/authorize
{
  "Properties": { "SandboxId": "RETAIL", "UserTokens": ["<XBL>"] },
  "RelyingParty": "rp://api.minecraftservices.com/",
  "TokenType": "JWT"
}
→ 200 { "Token": "<XSTS>", "DisplayClaims": { "xui": [ { "uhs": "…" } ] } }
→ 401 { "Identity": "0", "XErr": 2148916233, "Message": "", "Redirect": "https://start.ui.xboxlive.com/…" }
```

Confira se o `uhs` do XSTS é o mesmo do passo (a).

**(c) Login no Minecraft**

```
POST https://api.minecraftservices.com/authentication/login_with_xbox
{ "identityToken": "XBL3.0 x=<uhs>;<XSTS>" }
→ { "username": "<uuid interno, não é o nome do jogador>", "access_token": "<MC JWT>", "token_type": "Bearer", "expires_in": 86400, … }
```

Este endpoint tem rate limit agressivo (HTTP 429 em logins repetidos) **[a confirmar o limite]**. Nunca refazer em loop: use backoff e reutilize o token válido.

**(d) Entitlements (posse)**

```
GET https://api.minecraftservices.com/entitlements/mcstore     Authorization: Bearer <MC token>
→ { "items": [ { "name": "product_minecraft", "signature": "<JWT>" }, { "name": "game_minecraft", "signature": "…" } ],
    "signature": "<JWT>", "keyId": "1" }
```

- `items` vazio indica, em princípio, que a conta não possui o jogo.
- Assinantes do **Xbox/PC Game Pass** podem aparecer com itens diferentes (por exemplo `product_game_pass_pc`/`product_game_pass_ultimate`) ou até com lista vazia, dependendo da época e do tipo de licença **[a confirmar nomes atuais]**. Existe também `/entitlements/license?requestId=<uuid>`, usado pelo launcher oficial **[a confirmar; não documentado]**.
- A resposta é assinada (JWT). Validar a assinatura com a chave pública da Mojang é opcional para um launcher, pois o servidor de sessão valida de qualquer forma.

**(e) Perfil**

```
GET https://api.minecraftservices.com/minecraft/profile     Authorization: Bearer <MC token>
→ 200 { "id": "<uuid sem hífens>", "name": "Jogador", "skins": [ … ], "capes": [ … ] }
→ 404 { "error": "NOT_FOUND", "errorMessage": "…" }  // conta sem perfil Java
```

**Critério de "pode jogar online" (recomendado):** perfil `200` **e** (entitlements não vazios **ou** perfil existente). Na prática, perfil existente é o sinal mais confiável. `404` no perfil com entitlements presentes significa "comprou mas ainda não criou o nome": orientar o usuário a abrir uma vez o launcher oficial/minecraft.net para escolher o nome. Também é possível criar o perfil via `POST /minecraft/profile` com `{"profileName": "…"}` **[a confirmar se vale implementar]**.

### 1.5 Erros XSTS e mensagens amigáveis

| XErr | Significado (comunitário) | Mensagem sugerida (pt-BR) | Ação na UI |
|---|---|---|---|
| 2148916227 | Conta banida do Xbox | "Esta conta Microsoft foi suspensa dos serviços Xbox e não pode entrar no Minecraft." | Link para suporte Xbox |
| 2148916233 | Conta Microsoft sem perfil Xbox | "Sua conta Microsoft ainda não tem um perfil Xbox. Crie um gratuitamente e tente de novo." | Botão para `Redirect` (ou `https://www.xbox.com/live`) |
| 2148916235 | País sem Xbox Live ou bloqueado | "O Xbox Live não está disponível no país/região da sua conta." | — |
| 2148916236 | Verificação de adulto necessária (Coreia do Sul) | "É necessário verificar a idade da conta na página do Xbox." | Link |
| 2148916237 | Verificação de idade (Coreia do Sul) **[a confirmar]** | idem | Link |
| 2148916238 | Conta de menor de 18 anos fora de um grupo Família | "Contas de menores precisam ser adicionadas a um grupo Família Microsoft por um adulto." | Link para `https://account.microsoft.com/family` |
| 2148916262 | Requisição inválida / token XBL expirado | "Falha temporária ao autenticar no Xbox. Tente novamente." | Refazer a partir do refresh MSA |

Notas:

- Segundo a minecraft.wiki, **2148916238 só ocorre com client IDs próprios (Entra)**, não com o do launcher oficial. Para menores, a mensagem deve ser didática: o adulto adiciona a criança à Família e ajusta as permissões de jogos multijogador.
- Outros erros a mapear: `login_with_xbox` → 403 (app não aprovado; **mensagem para o desenvolvedor**, não para o usuário final), 429 (rate limit), 5xx. Rede: DNS/TLS/timeout. OAuth: `invalid_grant` no refresh (sessão revogada ou senha trocada) → pedir novo login.
- Os códigos têm forma decimal (2148916233 = `0x8015DC09`). Logar ambos.

### 1.6 Refresh e ciclo de vida dos tokens

| Token | Validade típica | Estratégia |
|---|---|---|
| MSA access token | ~1 h | Não persistir. Obter via refresh quando necessário. |
| MSA refresh token | Longa duração (consumidor: janela deslizante, até ~90 dias de inatividade) **[a confirmar]**; **rotaciona** a cada uso | **Persistir no keyring**. Sempre substituir pelo novo token retornado. |
| XBL / XSTS | Horas a dias (`NotAfter` na resposta) | Cache em memória. Opcionalmente persistido com `NotAfter`. |
| Minecraft access token | 24 h (`expires_in`) | Persistir (keyring) com `expires_at`. Renovar se faltarem menos de ~1 h para expirar. |

Algoritmo ao lançar o jogo:

1. Se o MC token é válido por pelo menos 1 h (margem), usar.
2. Senão, rodar `refresh_token` → XBL → XSTS → `login_with_xbox` → perfil (o perfil é atualizado oportunisticamente).
3. Se o refresh falhar com `invalid_grant`, marcar a conta como "requer novo login" e oferecer lançar **offline** com o mesmo nome, se a política da seção 1.9 permitir.
4. Sem rede: se ainda houver MC token válido, permitir; senão, oferecer jogo offline (singleplayer). Servidores com `online-mode=true` vão recusar.

Um refresh concorrente por conta: mutex por conta, para não "queimar" o refresh token rotativo em duas requisições simultâneas.

### 1.7 Múltiplas contas

- Modelo: `Account { id local (uuid v4), tipo (MSA | Offline), perfil (uuid MC, nome, skin/capa cache), estado (Ok | Expirada | RequerLogin | SemJogo | Erro), last_used }`. Os segredos ficam **fora** desse arquivo (veja 1.8).
- Uma conta é a **padrão**. Cada instância pode ter uma conta preferida (override), como no Prism.
- Ao adicionar conta, `prompt=select_account` evita reaproveitar silenciosamente a sessão do navegador.
- Deduplicação pelo UUID do perfil MC. Adicionar a mesma conta duas vezes atualiza os tokens existentes.
- Remover conta: apagar segredos do keyring e cache de skins. Opcionalmente orientar a revogar o app em `account.live.com/consent/Manage` **[a confirmar URL]**.

### 1.8 Armazenamento seguro

- Crate `keyring` (Rust): Windows Credential Manager, macOS Keychain, Linux Secret Service (GNOME Keyring/KWallet via D-Bus).
- **Limite de tamanho no Windows:** o blob de uma credencial genérica tem no máximo **2560 bytes** (`CRED_MAX_CREDENTIAL_BLOB_SIZE`). Refresh tokens MSA mais o JWT do Minecraft podem ultrapassar isso juntos. Estratégias:
  1. Uma entrada por segredo (`hermes:<account>:msa_refresh`, `hermes:<account>:mc_token`), cada uma abaixo do limite; **ou**
  2. **(recomendado)** gerar uma chave aleatória de 256 bits guardada no keyring (`hermes:vault-key`) e cifrar com AES-256-GCM/XChaCha20-Poly1305 um arquivo `accounts.vault` com todos os segredos. Funciona igual nos 3 SOs e não sofre com limites de tamanho.
- Linux sem Secret Service (WMs mínimos, Flatpak sem portal): fallback para arquivo cifrado com chave derivada de senha mestra (Argon2id), ou arquivo com permissão `0600` **com aviso explícito na UI**. Nunca silencioso.
- Nunca logar tokens. Mascarar em logs, crash reports e "copiar comando de lançamento".
- Observação: o access token vai para a linha de comando da JVM (`--accessToken`) e fica visível a outros processos do mesmo usuário. É uma limitação do jogo, também presente no launcher oficial. Documentar para o usuário.

### 1.9 Conta offline

**UUID offline:** o servidor vanilla (`online-mode=false`) calcula o UUID como `UUID.nameUUIDFromBytes(("OfflinePlayer:" + nome).getBytes(UTF_8))` do Java, ou seja:

- MD5 dos bytes UTF-8 de `"OfflinePlayer:<nome>"` **sem namespace** (diferente do UUID v3 RFC 4122, que concatena um namespace);
- depois `byte[6] = (byte[6] & 0x0f) | 0x30` (versão 3) e `byte[8] = (byte[8] & 0x3f) | 0x80` (variante IETF).

> Atenção: `Uuid::new_v3(namespace, name)` do crate `uuid` exige namespace e gera **outro** valor. É preciso calcular o MD5 diretamente e ajustar os bits.
> Exemplo de verificação no teste: `OfflinePlayer:Notch` → `b50ad385-829d-3141-a216-7e7d7539ba7f` **[a confirmar com implementação de referência Java]**.

O nome entra exatamente como digitado: maiúsculas e minúsculas mudam o UUID.

**Validação do nome:** `^[A-Za-z0-9_]{3,16}$`, a regra de nomes de contas reais. O jogo aceita outros nomes offline, mas servidores e mods podem quebrar. Política: bloquear fora do padrão, com opção avançada "permitir nome não padrão" acompanhada de aviso.

**Outros parâmetros de lançamento offline:** `--accessToken` com valor fictício (por exemplo `0` ou um UUID aleatório), `--userType legacy` (ou `mojang` em versões antigas) **[a confirmar por faixa de versão]**. Sem skin oficial: o jogo mostra Steve/Alex conforme o hash do UUID.

**Quando permitir offline — escolha e recomendação:**

| Opção | Comportamento | Prós | Contras |
|---|---|---|---|
| A — Livre | Qualquer um cria conta offline | Máxima conveniência | Facilita pirataria. Pode prejudicar a aprovação do client ID e a relação com Mojang/Microsoft e plataformas (CurseForge/Modrinth). Risco reputacional. |
| **B — Como o Prism (recomendada)** | Só é possível adicionar/usar contas offline se existir **ao menos uma conta MSA que possua o jogo** (verificada ao menos uma vez) | Cobre testes de mods, LAN, servidores offline e uso sem internet para quem comprou. Alinhado ao ecossistema. | Usuários sem compra não usam o launcher. Contornável por fork, o que é aceitável. |
| C — Proibido | Sem offline | Máxima conformidade | Ruim para desenvolvedores de mods e uso sem internet |

**Recomendação: B.** Detalhes:

- A posse é verificada ao adicionar a conta MSA e revalidada oportunisticamente. Se a última verificação bem-sucedida tiver mais de N dias (por exemplo 30) e o sistema estiver offline, **continuar permitindo** (não punir quem está sem internet).
- Se a única conta MSA for removida, contas offline existentes ficam **desabilitadas** (não apagadas) até que uma conta com posse seja adicionada.
- Builds de desenvolvimento (feature flag de compilação `dev-offline`) podem liberar offline sem MSA, **nunca** nos binários de release.

---

## 2. Skins e capas

Todas as chamadas usam `https://api.minecraftservices.com` com `Authorization: Bearer <MC token>`.

### 2.1 Endpoints

| Ação | Método e caminho | Corpo | Retorno |
|---|---|---|---|
| Ler perfil (skins e capas) | `GET /minecraft/profile` | — | perfil |
| Trocar skin por **arquivo** | `POST /minecraft/profile/skins` | `multipart/form-data`: `variant=classic\|slim`, `file=<PNG>` (`image/png`) | perfil |
| Trocar skin por **URL** | `POST /minecraft/profile/skins` | JSON `{"variant":"slim","url":"https://…/skin.png"}` | perfil |
| Resetar skin (padrão) | `DELETE /minecraft/profile/skins/active` | — | perfil |
| Ativar capa | `PUT /minecraft/profile/capes/active` | JSON `{"capeId":"<uuid da capa>"}` | perfil. Erro 400 "profile does not own cape" se não possuir |
| Ocultar capa | `DELETE /minecraft/profile/capes/active` | — | perfil |
| Texturas públicas de qualquer jogador | `GET https://sessionserver.mojang.com/session/minecraft/profile/<uuid>` (`?unsigned=false` para assinatura) | — | `properties[name=textures].value` em Base64 → `textures.SKIN.url` (+ `metadata.model = "slim"`), `textures.CAPE.url` |

Resposta de perfil (abreviada):

```json
{
  "id": "069a79f444e94726a5befca90e38aaf5",
  "name": "Notch",
  "skins": [ { "id": "…", "state": "ACTIVE", "url": "http://textures.minecraft.net/texture/<hash>", "variant": "CLASSIC" } ],
  "capes": [ { "id": "…", "state": "INACTIVE", "url": "http://textures.minecraft.net/texture/<hash>", "alias": "Migrator" } ]
}
```

Observações:

- `variant` vai em **minúsculas no envio** (`classic`/`slim`) e vem em **maiúsculas na resposta** (`CLASSIC`/`SLIM`).
- O upload por URL exige que a URL seja acessível publicamente pelos servidores da Mojang. O upload por arquivo é o caminho preferido.
- Rate limits existem (troca de skin e consultas ao session server, este com ~200 req/2 min segundo a wiki) **[a confirmar limite de troca de skin]**. Após trocar a skin, o perfil retornado já reflete a mudança. Não é preciso fazer polling.
- Dentro do jogo, a nova skin só aparece após reconectar ou com cache do jogo expirado. Informar na UI.

### 2.2 Biblioteca local de skins (recurso de UX, inspirado no Prism)

- O usuário mantém uma coleção local (`<data>/skins/<sha1>.png` + `skins.json` com nome, variante, data). Aplicar = upload por arquivo.
- Importar de: arquivo, URL, nome de jogador (via `api.mojang.com/users/profiles/minecraft/<nome>` → UUID → session server) **[a confirmar endpoint de nome→UUID atual: `https://api.mojang.com/users/profiles/minecraft/<name>` ou `https://api.minecraftservices.com/minecraft/profile/lookup/name/<name>`]**.

### 2.3 Cache de texturas

- As URLs `textures.minecraft.net/texture/<hash>` são **endereçadas por conteúdo** (o hash identifica a imagem), portanto são imutáveis. Cache permanente em `<cache>/textures/<hash>.png`, sem revalidação.
- Limpeza LRU por tamanho total (por exemplo 50 MB).
- As requisições ao session server para avatares de terceiros (lista de amigos/servidores, se existir) têm cache de perfil com TTL de ~10 min, respeitando o rate limit.
- Thumbnails (cabeça 2D, corpo frontal) gerados a partir da textura e cacheados por `(hash, tamanho, variante)`.

### 2.4 Validação de PNG antes do upload

| Regra | Detalhe |
|---|---|
| Formato | PNG válido (decodificar com `image`/`png`). Rejeitar APNG ou PNG com dimensões incoerentes. |
| Dimensões | **64×64** (formato moderno, desde 1.8) ou **64×32** (legado, pré-1.8). Outros tamanhos (HD 128×128 etc.) **não** são aceitos pela Mojang **[a confirmar se a API rejeita ou redimensiona]**. |
| Tamanho do arquivo | Manter abaixo de ~24 KB **[a confirmar limite real]**. Recomprimir sem perdas (oxipng) se necessário. |
| Canal alfa | Camada base deve ser opaca (o jogo força opacidade nas regiões base). Avisar se houver transparência na base. A camada overlay pode ter transparência. |
| Variante | O usuário escolhe classic/slim. Heurística de sugestão: se a coluna x=54–55 nas linhas dos braços (região do braço direito 4 px) for totalmente transparente, sugerir **slim** **[heurística, a validar]**. |

**Skins legadas 64×32** (para exibição, o jogo converte para 64×64):

1. Copiar as primeiras 32 linhas para uma tela 64×64.
2. Gerar perna esquerda e braço esquerdo **espelhando** as faces da perna e braço direitos (para as regiões em `y ≥ 48`).
3. Forçar alfa opaco nas regiões base e aplicar o "notch transparency hack" na região do chapéu: se a região do chapéu não tiver nenhum pixel transparente, pixels pretos opacos viram transparentes **[a confirmar regra exata]**.

O launcher pode fazer upload do 64×32 como está (a Mojang aceita) ou converter. Recomendação: **enviar como está** e converter só no preview.

### 2.5 Preview 3D

#### 2.5.1 Geometria do modelo (unidades = pixels da textura)

| Parte | Dimensões (L×A×P) | Origem UV da base (64×64) | Origem UV da overlay |
|---|---|---|---|
| Cabeça | 8×8×8 | (0, 0) | Chapéu (32, 0) |
| Tronco | 8×12×4 | (16, 16) | Jaqueta (16, 32) |
| Braço direito | **4×12×4 (Steve/classic)** ou **3×12×4 (Alex/slim)** | (40, 16) | Manga (40, 32) |
| Braço esquerdo | idem | (32, 48) | Manga (48, 48) |
| Perna direita | 4×12×4 | (0, 16) | Calça (0, 32) |
| Perna esquerda | 4×12×4 | (16, 48) | Calça (0, 48) |
| Capa | 10×16×1 | textura própria 64×32, face frontal em (1, 1) | — |

- Cada caixa usa o layout UV padrão de "box" do Minecraft: topo/fundo na linha superior, e direita/frente/esquerda/trás na linha de baixo, com larguras derivadas de L, A e P.
- **Overlay (2ª camada):** mesma caixa **inflada**, com +0,5 px por lado na cabeça e +0,25 px no tronco, braços e pernas. Renderizar com alpha-test (descartar alfa = 0) e **sem** culling de face traseira, para que as bordas vazadas apareçam corretamente.
- Elytra usa a textura da capa **[fora do escopo da v1]**.
- Opções de UI: girar com arrasto, alternar overlay, alternar capa, alternar classic/slim, pose (braços parados ou levemente abertos), fundo transparente.

#### 2.5.2 Como renderizar em GPUI

GPUI não oferece API 3D nem acesso direto ao device gráfico (o backend interno é Metal no macOS e Blade/Vulkan/DX nas outras plataformas). As opções:

| Opção | Como | Prós | Contras |
|---|---|---|---|
| **A — Rasterizador por software (recomendada)** | Rasterizador mínimo em Rust: ~12 caixas = 72 quads = 144 triângulos, projeção perspectiva/ortográfica, z-buffer, amostragem *nearest* da textura 64×64, alpha-test. Saída: buffer RGBA (por exemplo 256×384 @2x) exibido como imagem no GPUI (`img()` com fonte em memória / `RenderImage`) **[a confirmar a API exata da versão do GPUI usada para imagens dinâmicas]**. | Zero dependências pesadas, determinístico, portátil, testável com snapshot tests (golden PNGs). Custo da ordem de < 1 ms por frame nesse tamanho. Reaproveitável para gerar thumbnails offline. | Implementar o rasterizador (~300–500 linhas). Sem antialiasing (opcional via supersampling 2×). |
| B — wgpu offscreen | Device `wgpu` próprio, renderiza em textura, faz readback para CPU e entrega ao GPUI como imagem | Shaders de verdade, MSAA, fácil de evoluir para elytra/animações | Segundo device GPU no processo. Latência do readback. Mais binário. Pode conflitar com drivers em máquinas fracas. Exagero para 144 triângulos. |
| C — Isométrico 2D | Compor as 3 faces visíveis (frente, lado, topo) com transformações afins na CPU, em ângulo fixo | Muito simples. Ótimo para thumbnails e listas. | Sem rotação livre. Overlay com profundidade fica aproximado. |
| D — Integração com o renderer interno do GPUI | Custom element com primitivas próprias | Teoricamente o mais eficiente | API interna instável. Exigiria fork do GPUI. **Não recomendado.** |

**Recomendação:** **A** para o preview interativo e **C** (ou o próprio A em ângulo fixo) para thumbnails e avatares. Isolar a renderização em um crate `hermes-skin-render` sem dependência de GPUI (entrada: textura + parâmetros; saída: RGBA), o que facilita testes e uma eventual troca para B.

---

## 3. Metadados de versões (Mojang)

### 3.1 Version manifest v2

`GET https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` (o espelho legado `launchermeta.mojang.com` continua respondendo).

```json
{
  "latest": { "release": "…", "snapshot": "…" },
  "versions": [
    { "id": "1.20.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/<sha1>/1.20.1.json",
      "time": "…", "releaseTime": "2023-06-12T…", "sha1": "<sha1 do version JSON>", "complianceLevel": 1 }
  ]
}
```

- `type`: `release`, `snapshot`, `old_beta`, `old_alpha`. Pre-releases e release candidates aparecem como `snapshot`. Experimentais (por exemplo combat tests) não estão no manifest.
- **Mudança de numeração:** desde o fim de 2025 o Java Edition usa versões no formato **ano.drop[.hotfix]** (por exemplo `26.1`, `26.1.1`), com snapshots identificados de forma diferente de `25w14a` **[a confirmar o formato exato dos IDs de snapshot no manifest]**. **Nunca** comparar versões por parsing semântico. Use a **ordem do manifest / `releaseTime`** como fonte de verdade para "mais novo que".
- `sha1` permite verificar o version JSON baixado. `complianceLevel` indica se a versão suporta os recursos de segurança de chat; o launcher oficial usa esse campo para avisos.
- Cache: revalidar com `If-Modified-Since`/`ETag` a cada abertura (no máximo a cada ~10 min). Os version JSONs (endereçados por SHA1) são imutáveis.

### 3.2 Version JSON (campos relevantes)

```json
{
  "id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.main.Main",
  "arguments": { "game": [ "--username", "${auth_player_name}", { "rules": [ … ], "value": [ … ] } ], "jvm": [ … ] },
  "assetIndex": { "id": "5", "sha1": "…", "size": 0, "totalSize": 0, "url": "…" }, "assets": "5",
  "downloads": { "client": { "sha1": "…", "size": 0, "url": "…" }, "server": { … }, "client_mappings": { … } },
  "javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },
  "libraries": [ { "name": "group:artifact:version", "downloads": { "artifact": { "path": "…", "sha1": "…", "url": "…" } }, "rules": [ … ] } ],
  "logging": { "client": { "argument": "-Dlog4j.configurationFile=${path}", "file": { "id": "client-1.12.xml", … } } },
  "minimumLauncherVersion": 21, "releaseTime": "…", "time": "…"
}
```

- **Legado (< 1.13):** `minecraftArguments` (string única) em vez de `arguments`. Bibliotecas nativas usam `natives` + `downloads.classifiers` + `extract.exclude`. Versões modernas (1.19+) trazem nativos como bibliotecas normais com `rules` de SO/arch.
- `rules`: `action` allow/disallow com `os.name` (`windows`/`osx`/`linux`), `os.arch`, `features` (`is_demo_user`, `has_custom_resolution`, `has_quick_plays_support`, `is_quick_play_singleplayer` …).
- `inheritsFrom`: usado por perfis de loaders (Fabric, Quilt, Forge moderno) para herdar a versão vanilla. O launcher faz o *merge* (as bibliotecas do filho vêm antes, `mainClass` do filho tem precedência, argumentos são concatenados).
- Assets: `assetIndex.url` → `objects: { "<path>": { "hash": "<sha1>", "size": n } }` → `https://resources.download.minecraft.net/<hash[0..2]>/<hash>`. Versões muito antigas (`assets: "legacy"`/`"pre-1.6"`) precisam de `virtual`/`map_to_resources` (cópia para `resources/`).
- Bibliotecas: `https://libraries.minecraft.net/`. **Sempre validar SHA1.**
- Log4j: versões afetadas pelo Log4Shell recebem `logging` corrigido no próprio JSON da Mojang. Respeitar esse campo.

### 3.3 Java: `javaVersion` e o runtime manifest da Mojang

- Cada version JSON traz `javaVersion.component` e `majorVersion`. Versões antigas sem o campo usam **Java 8** (`jre-legacy`).
- Componentes conhecidos: `jre-legacy` (8), `java-runtime-alpha` (16), `java-runtime-beta` (17), `java-runtime-gamma` (17), `java-runtime-gamma-snapshot`, `java-runtime-delta` (21). Versões de 2026 podem exigir Java 25 com novo componente (por exemplo `java-runtime-epsilon`) **[a confirmar]**. **Ler sempre do JSON. Nunca hardcodar o mapa.**
- Índice de runtimes:
  `GET https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json`
  (também em `launchermeta.mojang.com`; o hash na URL é fixo há anos, mas é um detalhe interno **[a confirmar estabilidade]**).

```json
{
  "windows-x64": {
    "java-runtime-gamma": [ { "availability": { "group": 1, "progress": 100 },
      "manifest": { "sha1": "…", "size": 0, "url": "https://piston-meta.mojang.com/v1/packages/<sha1>/manifest.json" },
      "version": { "name": "17.0.8", "released": "…" } } ]
  },
  "linux": { … }, "linux-i386": { … }, "mac-os": { … }, "mac-os-arm64": { … },
  "windows-x86": { … }, "windows-arm64": { … }, "gamecore": { … }
}
```

- O `manifest.json` de cada runtime lista `files: { "<path>": { "type": "file"|"directory"|"link", "executable": bool, "downloads": { "raw": {sha1,size,url}, "lzma": {…} }, "target": "…" } }`. Baixar `lzma` quando existir (menor) e descomprimir, validar SHA1 do `raw`, aplicar bit executável e criar symlinks.
- **Lacunas:** a Mojang não publica todos os componentes para todas as plataformas (por exemplo `jre-legacy` em `mac-os-arm64` e Linux ARM). Fallback: **Eclipse Adoptium API** (`https://api.adoptium.net/v3/…`) ou Azul Zulu **[a confirmar endpoints e licenças]**, mais detecção de JVMs já instaladas.

---

## 4. Mod loaders

Princípio: para cada loader o launcher precisa de (1) lista de versões do loader compatíveis com a versão do jogo e (2) um "perfil" (bibliotecas + mainClass + argumentos) para fazer merge com o vanilla.

> **Alternativa estratégica:** o Prism usa seu próprio servidor de metadados normalizados (`https://meta.prismlauncher.org/v1/`, gerado pelo projeto `meta`), que já resolve Forge/NeoForge/Fabric/Quilt/LiteLoader em um formato único. Consumir o meta do Prism pouparia muito trabalho, mas cria dependência de infraestrutura de terceiros sem SLA. **Exigiria pedir autorização** ao time do Prism **[decisão em aberto, seção 9]**. A alternativa é rodar uma instância própria do gerador (o código do `meta` é open source; verificar licença).

### 4.1 Fabric — `https://meta.fabricmc.net`

| Endpoint | Uso |
|---|---|
| `GET /v2/versions/game` | Versões do jogo suportadas (`{version, stable}`) |
| `GET /v2/versions/loader` | Todas as versões do loader (`{separator, build, maven, version, stable}`) |
| `GET /v2/versions/loader/{game_version}` | Loaders compatíveis com a versão do jogo (inclui `intermediary`) |
| `GET /v2/versions/loader/{game_version}/{loader_version}/profile/json` | **Perfil pronto** no formato version JSON (`inheritsFrom`, `libraries` com `url` de Maven, `mainClass`) |
| `GET /v2/versions/intermediary/{game_version}` | Mappings intermediários |

Bibliotecas Fabric vêm com `name` + `url` (Maven base, normalmente `https://maven.fabricmc.net/`). O launcher monta o caminho Maven. SHA1 é opcional e às vezes ausente: baixar o `.sha1` do Maven quando faltar.

### 4.2 Quilt — `https://meta.quiltmc.org`

Mesma forma do Fabric, com prefixo `v3`:

- `GET /v3/versions/game`, `GET /v3/versions/loader`, `GET /v3/versions/loader/{game_version}`
- `GET /v3/versions/loader/{game_version}/{loader_version}/profile/json`

Quilt reaproveita intermediary/hashed mappings e é compatível com a maioria dos mods Fabric.

### 4.3 Forge (MinecraftForge)

| Recurso | URL |
|---|---|
| Promoções (latest/recommended por versão MC) | `https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json` → `{"promos": {"1.20.1-latest": "47.x.y", "1.20.1-recommended": "…"}}` |
| Todas as versões | `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml`. Também existe `https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json`, que agrupa por versão MC **[a confirmar disponibilidade]** |
| Installer | `https://maven.minecraftforge.net/net/minecraftforge/forge/{mc}-{forge}/forge-{mc}-{forge}-installer.jar` |

- O identificador de versão Maven é `{mc}-{forge}` e, em versões antigas, pode ter sufixo de branch (`1.7.10-10.13.4.1614-1.7.10`). **Usar a string exata do maven-metadata.**
- **Moderno (1.13+; installer spec ≥ 1):** o installer contém `install_profile.json` (com `data`, `processors` e `libraries`) e `version.json` (o perfil com `inheritsFrom`). Os **processors** são jars Java que rodam na instalação: binpatch do client, geração de jars SRG/remapeados, extração de mappings (com download do `client_mappings` da Mojang). Cada processor declara `jar`, `classpath`, `args` (com tokens `{DATA}`, `[maven:coord]`), `outputs` (com SHA1 esperado) e `sides` (`client`/`server`). Implicações:
  - Exige **um JVM** na instalação (pode ser o runtime da própria instância).
  - Opção 1 (recomendada para a v1): **executar o installer oficial em modo headless** (`--installClient <dir>`) num diretório fake de `.minecraft` e importar o `version.json` resultante. Simples, porém frágil e lento **[a confirmar flags por versão do installer]**.
  - Opção 2: reimplementar o *runner* de processors (como Prism/HMCL/ATLauncher). Mais controle e cache, mas mais complexo.
- **Legado (< 1.13):**
  - 1.6–1.12.2: installer com `install_profile.json` contendo `install` + `versionInfo` (version JSON com `minecraftArguments`, `mainClass = net.minecraft.launchwrapper.Launch`, `--tweakClass`). Sem processors. As bibliotecas usam o artefato `universal`.
  - ≤ 1.5.2: **jar mod** (patch direto no `minecraft.jar`, removendo `META-INF`) + bibliotecas FML legadas baixadas em tempo de execução (o Prism hospeda espelho em `files.prismlauncher.org/fmllibs/`). Suporte opcional/tardio.
  - Algumas versões antigas têm bibliotecas com URLs mortas (por exemplo scala do `typesafe`). Será necessária uma **tabela de correções** **[levantar caso a caso]**.
- Política: a Forge historicamente pede que downloads passem pelo site com anúncios. Launchers de terceiros baixam do Maven. Ler os termos atuais da Forge antes de publicar **[a confirmar]**.

### 4.4 NeoForge — `https://maven.neoforged.net`

| Recurso | URL |
|---|---|
| Versões (JSON) | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` → `{"isSnapshot": false, "versions": [ … ]}` |
| Metadata Maven | `https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml` |
| Installer | `https://maven.neoforged.net/releases/net/neoforged/neoforge/{v}/neoforge-{v}-installer.jar` |
| 1.20.1 (artefato antigo) | `net/neoforged/forge` com versões `1.20.1-47.1.x` |

**Mapeamento versão NeoForge → versão MC:**

- Até 1.21.x: `MAJOR.MINOR.PATCH` onde `MAJOR.MINOR` = MC sem o "1." (`20.4.x` → 1.20.4; `21.0.x` → 1.21; `21.1.x` → 1.21.1).
- A partir de **26.1** (nova numeração da Mojang): **4 componentes**, onde os três primeiros são a versão MC e o último é o release NeoForge (`26.1.0.10-beta`). Snapshots usam algo como `26.1.0.0-alpha.N+snapshot-M` **[a confirmar formato final]**.
- Sufixo `-beta` = API ainda instável. Mostrar badge na UI.

A instalação usa o mesmo modelo de *installer + processors* do Forge moderno.

### 4.5 LiteLoader (opcional, legado)

- Índice: `http://dl.liteloader.com/versions/versions.json` **[a confirmar disponibilidade; o projeto está abandonado e a URL é HTTP]**.
- Útil só para 1.5.2–1.12.2. Usa `launchwrapper` + tweaker. Prioridade **baixa**, recomendação: **não suportar na v1**.

### 4.6 Listar loaders compatíveis por versão do jogo (fluxo da UI)

1. Usuário escolhe versão MC (por exemplo `1.20.1`).
2. Em paralelo, com cache de 1 h:
   - Fabric: `/v2/versions/loader/1.20.1` → se vazio, Fabric indisponível.
   - Quilt: `/v3/versions/loader/1.20.1`.
   - Forge: filtrar `maven-metadata` por prefixo `1.20.1-` e marcar *recommended/latest* via `promotions_slim`.
   - NeoForge: para 1.20.1, usar o artefato `net/neoforged/forge` (versões `1.20.1-47.1.x`). Para ≥ 1.20.2, filtrar o artefato `neoforge` pelo prefixo derivado da versão MC conforme 4.4 (`1.20.4` → `20.4.`; `26.1` → `26.1.0.`).
3. Mostrar abas por loader com a versão estável mais recente pré-selecionada. Indicar "instável/beta".
4. Para modpacks, a versão do loader vem do manifesto do pack (veja 5.x) e não é escolhida pelo usuário.

---

## 5. Plataformas de conteúdo

### 5.1 Modrinth — API v2

- Base: `https://api.modrinth.com/v2` (staging: `https://staging-api.modrinth.com/v2`).
- **User-Agent obrigatório e identificável.** A documentação classifica `okhttp/4.9.3` como ruim e `github_username/project_name/1.56.0 (contact@…)` como ideal. Um User-Agent genérico aumenta a chance de bloqueio.
- **Rate limit:** 300 req/min por IP (com ou sem token). Cabeçalhos `X-Ratelimit-Limit`, `X-Ratelimit-Remaining`, `X-Ratelimit-Reset` (segundos). Respeitar 429.
- Leitura não exige autenticação. Token (PAT, header `Authorization`) só para escrita ou dados privados. **O Hermes não precisa de token.**

#### 5.1.1 Busca

```
GET /v2/search?query=sodium&limit=20&offset=0&index=relevance
  &facets=[["categories:fabric","categories:quilt"],["versions:1.20.1"],["project_type:mod"],["client_side:required","client_side:optional"]]
```

- `facets` é um **array de arrays**: elementos do array interno são combinados com **OU** e os arrays externos com **E**. Loaders são facetados como `categories:<loader>`.
- Outros facets: `server_side`, `open_source:true`, `license`, `downloads`, `follows`; operadores `!=`, `>=`, `<=` (por exemplo `["downloads>=1000"]`). O Prism usa `disclosure_types!=…` **[a confirmar documentação desse facet]**.
- `index`: `relevance`, `downloads`, `follows`, `newest`, `updated`.
- `project_type`: `mod`, `modpack`, `resourcepack`, `shader`, `datapack` (datapacks também aparecem como versões com loader `datapack`. O Prism trata ambos), `plugin`.
- Tags para montar filtros: `GET /v2/tag/category`, `/v2/tag/loader`, `/v2/tag/game_version`, `/v2/tag/project_type`. Cache de 24 h.

#### 5.1.2 Projetos e versões

- `GET /v2/project/{id|slug}`; em lote `GET /v2/projects?ids=["…","…"]`.
- `GET /v2/project/{id|slug}/version?loaders=["fabric"]&game_versions=["1.20.1"]` (parâmetros como **JSON array url-encoded**).
- `GET /v2/version/{id}`; em lote `GET /v2/versions?ids=[…]`.
- Versão: `version_number`, `version_type` (`release`/`beta`/`alpha`), `loaders`, `game_versions`, `files[]` (`url`, `filename`, `primary`, `size`, `hashes.sha1`, `hashes.sha512`), `dependencies[]`.
- **Dependências:** `{ "version_id": …|null, "project_id": …|null, "file_name": …|null, "dependency_type": "required"|"optional"|"incompatible"|"embedded" }`. Se só houver `project_id`, resolver a melhor versão compatível com (loader, versão MC). `embedded` = já incluído (jar-in-jar), não baixar. `incompatible` = conflito.

#### 5.1.3 Identificação por hash

| Endpoint | Uso |
|---|---|
| `GET /v2/version_file/{hash}?algorithm=sha1\|sha512` | Versão a que pertence o arquivo |
| `POST /v2/version_files` `{"hashes":[…],"algorithm":"sha512"}` | Lote → mapa `hash → version` |
| `POST /v2/version_file/{hash}/update?algorithm=…` `{"loaders":[…],"game_versions":[…]}` | Versão mais recente compatível |
| `POST /v2/version_files/update` `{"hashes":[…],"algorithm":"sha512","loaders":["fabric"],"game_versions":["1.20.1"]}` | **Checagem de updates em lote** → mapa `hash → version mais nova` |

Preferir **sha512** (sha1 é aceito). Agrupar em lotes (por exemplo ≤ 500 hashes por requisição) **[a confirmar limite]**.

#### 5.1.4 Formato `.mrpack`

Arquivo zip com:

```
modrinth.index.json
overrides/              → copiado para a raiz da instância (.minecraft)
client-overrides/       → aplicado depois de overrides, só no cliente
server-overrides/       → ignorar no launcher
```

```json
{
  "formatVersion": 1, "game": "minecraft", "versionId": "1.2.0", "name": "Meu Pack", "summary": "…",
  "files": [ {
    "path": "mods/sodium.jar",
    "hashes": { "sha1": "…", "sha512": "…" },
    "env": { "client": "required", "server": "unsupported" },
    "downloads": [ "https://cdn.modrinth.com/data/AANobbMI/versions/…/sodium.jar" ],
    "fileSize": 123456
  } ],
  "dependencies": { "minecraft": "1.20.1", "fabric-loader": "0.15.11" }
}
```

- `dependencies` aceita: `minecraft`, `forge`, `neoforge`, `fabric-loader`, `quilt-loader`.
- `env.client`: `required` (baixar), `optional` (perguntar ao usuário, marcado por padrão), `unsupported` (não baixar).
- **Segurança:**
  1. Rejeitar `path` absoluto ou com `..` (path traversal), também nas entradas do zip (zip-slip).
  2. Validar `sha1`/`sha512` após o download.
  3. A spec restringe `downloads` a domínios permitidos. O Prism usa a lista `cdn.modrinth.com`, `github.com`, `raw.githubusercontent.com`, `gitlab.com`. Para outros domínios, avisar ou bloquear.
- Exportação de `.mrpack` a partir de uma instância: usar o lookup por hash para preencher `downloads`. Arquivos não encontrados vão para `overrides/`, com aviso de licença.

### 5.2 CurseForge — API "for Studios" (Eternal)

- Base: `https://api.curseforge.com` (`/v1/…`). Autenticação: header **`x-api-key: <chave>`**, **obrigatório**. A chave é obtida em *CurseForge for Studios / console.curseforge.com* mediante formulário e aceitação dos **3rd Party API Terms and Conditions**.
- A chave é **emitida por aplicação**. O Prism comenta no seu build: *"CurseForge requires you to change this if you make any kind of derivative work. This key was issued specifically for Prism Launcher"*. **O Hermes precisa da própria chave.**
- **gameId do Minecraft = 432.**
- **classIds (Minecraft):** `6` Mods, `4471` Modpacks, `12` Resource Packs, `6552` Shaders, `6945` Data Packs, `17` Worlds (os mesmos usados pelo Prism). Consultar `GET /v1/categories?gameId=432&classesOnly=true` para confirmar e descobrir novos.
- **ModLoaderType:** `0` Any, `1` Forge, `2` Cauldron, `3` LiteLoader, `4` Fabric, `5` Quilt, `6` NeoForge.
- **FileReleaseType:** `1` Release, `2` Beta, `3` Alpha. **HashAlgo:** `1` SHA1, `2` MD5.

#### 5.2.1 Endpoints principais

| Endpoint | Uso |
|---|---|
| `GET /v1/mods/search?gameId=432&classId=6&searchFilter=…&gameVersion=1.20.1&modLoaderType=4&sortField=2&sortOrder=desc&index=0&pageSize=50` | Busca. `pageSize` ≤ 50, `index + pageSize ≤ 10.000`. `modLoaderType` exige `gameVersion`. Listas: até 10 categorias, 4 versões, 5 loaders. |
| `GET /v1/mods/{modId}` / `POST /v1/mods` `{"modIds":[…]}` | Projeto(s) |
| `GET /v1/mods/{modId}/files?gameVersion=…&modLoaderType=…` | Arquivos de um projeto |
| `GET /v1/mods/{modId}/files/{fileId}` / `POST /v1/mods/files` `{"fileIds":[…]}` | Arquivo(s) |
| `GET /v1/mods/{modId}/files/{fileId}/download-url` | URL de download (pode falhar se a distribuição for proibida) |
| `GET /v1/mods/{modId}/files/{fileId}/changelog` | Changelog (HTML) |
| `POST /v1/fingerprints/432` (ou `/v1/fingerprints`) `{"fingerprints":[…]}` | **Identificação por fingerprint** → `exactMatches`, `partialMatches`, `unmatchedFingerprints` |
| `POST /v1/fingerprints/fuzzy/432` | Correspondência aproximada (por pasta) |
| `GET /v1/minecraft/version`, `GET /v1/minecraft/modloader?version=…`, `GET /v1/minecraft/modloader/{name}` | Versões MC e loaders conhecidos pelo CF |
| `GET /v1/categories?gameId=432[&classId=…]` | Categorias |

Arquivo (`File`): `id`, `modId`, `displayName`, `fileName`, `releaseType`, `hashes[{value,algo}]`, `fileDate`, `fileLength`, `downloadUrl` (**pode ser `null`**), `gameVersions` (mistura versões MC, loaders e "Client"/"Server"), `dependencies[{modId, relationType}]`, `fileFingerprint` (murmur2), `isServerPack`, `serverPackFileId`.

`relationType`: `1` EmbeddedLibrary, `2` OptionalDependency, `3` RequiredDependency, `4` Tool, `5` Incompatible, `6` Include **[a confirmar enum na doc]**.

#### 5.2.2 Fingerprint (MurmurHash2)

- Algoritmo: **MurmurHash2 32 bits, seed = 1**, calculado sobre os bytes do arquivo **após remover os bytes de whitespace** `0x09` (tab), `0x0A` (LF), `0x0D` (CR) e `0x20` (espaço). Resultado como inteiro **sem sinal** de 32 bits.
- Uso: identificar mods instalados manualmente, reconstruir metadata e checar updates. Enviar em lote.
- **Teste obrigatório:** comparar com `fileFingerprint` de arquivos conhecidos retornados pela API.

#### 5.2.3 `allowModDistribution` e download manual bloqueado

- Autores podem desativar a distribuição por terceiros. Nesse caso `Mod.allowModDistribution = false` e/ou `File.downloadUrl = null`.
- **Não é permitido** contornar, por exemplo montando a URL do CDN `edge.forgecdn.net/files/<id/1000>/<id%1000>/<nome>` manualmente. Isso viola os termos.
- **Fluxo do Prism (a reproduzir):**
  1. Durante a instalação de modpack/mod, coletar todos os arquivos com `downloadUrl == null`.
  2. Mostrar o diálogo "**Mods bloqueados**", com nome do mod, link para a página do arquivo (`{websiteUrl}/download/{fileId}`) e status (✓ encontrado / pendente).
  3. Monitorar a pasta de Downloads do usuário (e pastas extras configuráveis) com *file watcher*. Ao surgir um arquivo, calcular murmur2/SHA1 e casar com os esperados.
  4. Botão "Abrir todos os links no navegador" e "Adicionar pasta…". Aceitar também arrastar e soltar.
  5. Quando todos forem encontrados, copiar (ou mover, opção) para o destino e continuar a instalação. Permitir "continuar sem estes mods", com aviso.
- Consultar `allowModDistribution` **antes** de iniciar o download do pack, para informar o usuário logo no começo.

#### 5.2.4 Formato do modpack (zip)

```
manifest.json
modlist.html        (opcional, informativo)
overrides/          (nome definido por manifest.overrides)
```

```json
{
  "minecraft": { "version": "1.20.1", "modLoaders": [ { "id": "forge-47.2.0", "primary": true } ] },
  "manifestType": "minecraftModpack", "manifestVersion": 1,
  "name": "Pack", "version": "1.0.0", "author": "…",
  "files": [ { "projectID": 238222, "fileID": 4712345, "required": true } ],
  "overrides": "overrides"
}
```

- `modLoaders[].id`: `forge-<ver>`, `neoforge-<ver>`, `fabric-<ver>`, `quilt-<ver>` **[a confirmar prefixo NeoForge em packs de 1.20.1]**.
- Resolver `files` em lote (`POST /v1/mods/files`), determinar a pasta destino pelo `classId` do projeto (mods/, resourcepacks/, shaderpacks/…) e aplicar o fluxo de bloqueados (5.2.3).
- `required: false` = mod opcional desativado por padrão.
- Server packs (`isServerPack`) não interessam ao cliente.

#### 5.2.5 Termos de uso (resumo de pontos que impactam o design) **[ler a versão vigente integralmente]**

- Chave pessoal e intransferível, vinculada ao produto declarado.
- Respeitar `allowModDistribution`. Não redistribuir arquivos nem espelhar o CDN.
- Atribuição: exibir que o conteúdo vem do CurseForge e linkar a página original do projeto/autor.
- Pode haver restrições sobre cache e armazenamento de dados da API e sobre monetização (anúncios) **[a confirmar]**.

### 5.3 Technic Platform

API **não documentada oficialmente**. Referências: código do launcher Technic, Prism e gist comunitário.

| Endpoint | Uso |
|---|---|
| `GET https://api.technicpack.net/search?build=<build>&q=<termo>` | Busca |
| `GET https://api.technicpack.net/trending?build=<build>` | Em alta |
| `GET https://api.technicpack.net/modpack/<slug>?build=<build>` | Detalhes: `name`, `displayName`, `minecraft`, `url` (zip do pack, se não usa Solder), `solder` (URL ou null), `icon`, `logo`, `background`, `platformUrl`… |

- `build`: o Prism envia `build=multimc`. O valor parece ser obrigatório e identifica o cliente. O Hermes deve usar algo próprio (`hermes`) e verificar se é aceito **[a confirmar; possivelmente precisa ser um número de build do launcher oficial]**.

**Solder** (servidor do autor do pack, URL vem do campo `solder`):

- `GET {solder}/modpack/{slug}` → `builds[]`, `recommended`, `latest`.
- `GET {solder}/modpack/{slug}/{build}` → `minecraft`, `java`/`memory` (opcionais), `mods[{name, version, md5, url}]`.
- Cada "mod" Solder é um **zip** extraído na raiz da instância (pode conter `mods/`, `config/`, `bin/modpack.jar`…). Validar MD5.

**Packs sem Solder:** um zip único com a mesma estrutura.

**Detecção de loader (estrutura legada):**

1. Se existir `bin/modpack.jar`:
   - com `version.json` dentro: ler o version JSON (Forge 1.6+ empacotado).
   - sem `version.json`: é **jar mod** (Forge muito antigo). Ler `fmlversion.properties`/`forgeversion.properties` para descobrir as versões.
2. Senão, se existir `bin/version.json`, lê-lo.
3. Senão: vanilla na versão `minecraft` indicada pela API.
4. Ao ler o version JSON, identificar o loader pelas bibliotecas: `net.minecraftforge:forge`/`fmlloader` (Forge), `net.neoforged.fancymodloader` (NeoForge), `net.fabricmc:fabric-loader`, `org.quiltmc:quilt-loader`. A versão MC vem de `inheritsFrom`.

(Lógica equivalente à do `TechnicPackProcessor` do Prism, descrita aqui apenas como comportamento.)

### 5.4 Feed The Beast (FTB)

**Situação de política (importante):** em **8/jun/2023** a FTB pediu e o Prism **removeu o download de packs FTB dentro do launcher**. Segundo o post do Prism, o motivo foi "launchers tentando monetizar packs FTB". Na conversa citada, a FTB afirma que a restrição vale para conteúdo vindo de `modpacks.ch` e que conteúdo de **`api.feed-the-beast.com`** "is OK". O código atual do Prism usa `https://api.feed-the-beast.com/v1/modpacks/public` como base. **A situação é ambígua: obter autorização explícita da FTB antes de implementar download [a confirmar].**

API (não documentada oficialmente; o Apiary antigo cobria `api.modpacks.ch`):

| Endpoint | Uso |
|---|---|
| `GET https://api.feed-the-beast.com/v1/modpacks/public/modpack/{packId}` | Detalhes do pack e lista de versões |
| `GET https://api.feed-the-beast.com/v1/modpacks/public/modpack/{packId}/{versionId}` | Manifesto da versão: `targets[]` (game/modloader com versões), `files[]` (`path`, `name`, `url`, `sha1`, `size`, `clientonly`, `serveronly`, `curseforge{project,file}` quando sem `url`) |
| Busca/listagem (`/modpack/all`, `/modpack/search/{limit}?term=…`, `/modpack/popular/installs/{limit}`) | **[a confirmar no novo domínio]** |

- Arquivos sem `url` e com referência CurseForge são resolvidos pela API CF e podem cair no fluxo de bloqueados (5.2.3), como faz o Prism.
- **Recomendação v1:** implementar apenas **importação de instâncias do FTB App** (pasta de instância com `instance.json` **[a confirmar formato]**), sem download direto. Reavaliar com autorização formal.

**FTB Legacy** (packs antigos, era do launcher FTB 1.x), via CDN `https://dist.creeper.host/FTB2/`:

- `static/modpacks.xml` (packs públicos), `static/thirdparty.xml` (terceiros), `static/<codigo>.xml` (packs privados por código).
- Cada `<modpack>` traz atributos como `name`, `author`, `version`, `mcVersion`, `url` (zip), `dir`, `logo`, `image`, `oldVersions`.
- Instalação: baixar o zip (`…/modpacks/<dir>/<versão com _>/<url>` **[a confirmar padrão de caminho]**), detectar jar mod/`instMods`/Forge legado. A FTB disse "não vamos bloquear o acesso aos packs legados".
- Prioridade **baixa**.

### 5.5 ATLauncher (opcional)

- API: `https://api.atlauncher.com/v1/`. Downloads: `https://download.nodecdn.net/containers/atl/` (constantes usadas pelo Prism).
- Packs são descritos por `Configs.json` por versão (mods, loaders, opcionais, `colours`, *Mod "grouping"*) **[a confirmar estrutura atual e eventual API GraphQL]**.
- Recomendação: **fora da v1**. Na v1, apenas importar instâncias do ATLauncher (`instance.json` na pasta da instância).

### 5.6 Importação de instâncias de outros launchers

| Origem | Indicadores | Mapeamento |
|---|---|---|
| **Prism / MultiMC** | `instance.cfg` (INI) + `mmc-pack.json` (componentes: `net.minecraft`, `net.minecraftforge`, `net.fabricmc.fabric-loader`, `org.quiltmc.quilt-loader`, `net.neoforged`, `org.lwjgl3`) + pasta `.minecraft/` ou `minecraft/`; `mods/.index/*.pw.toml` | Componentes → versão MC + loader. Copiar o diretório do jogo. Reaproveitar `.pw.toml` (6.3). Configs de JVM e memória do `instance.cfg`. Patches customizados (`patches/*.json`): importar com aviso. Também aceitar o **zip de exportação** do Prism. |
| **CurseForge App** | `minecraftinstance.json` na pasta da instância (`baseModLoader`, `gameVersion`, `installedAddons[]` com `addonID` e `installedFile`) | Loader e versão, metadados de mods (projectId/fileId) → gerar `.pw.toml`. **[a confirmar campos]** |
| **Modrinth App** | Perfis em `…/ModrinthApp/profiles/<nome>/`. Metadados em banco SQLite (`app.db`) nas versões atuais **[a confirmar]** | Ler loader e versão do banco (somente leitura) ou pedir ao usuário. Mods via lookup por hash. |
| **ATLauncher** | `instance.json` | **[a confirmar]** |
| **FTB App** | `instance.json` + pasta da instância | **[a confirmar]** |
| **Launcher oficial** | `launcher_profiles.json` + `versions/<id>/<id>.json` | Importar perfis (diretório do jogo, versão, args JVM). Version JSONs de loaders já instalados podem ser reaproveitados. |

Importação sempre **copia** (padrão) ou **referencia** (opção avançada, com aviso). Nunca modifica a origem.

---

## 6. Atualização de mods

### 6.1 Metadata local por arquivo (formato packwiz, como o Prism)

O Prism guarda, para cada recurso, um arquivo TOML no formato **packwiz** em `<pasta-do-recurso>/.index/<slug>.pw.toml` (por exemplo `mods/.index/sodium.pw.toml`, também usado em `resourcepacks/`, `shaderpacks/`). Campos observados no código do Prism:

```toml
name = "Sodium"
filename = "sodium-fabric-0.5.11+mc1.20.1.jar"
side = "client"                                   # client | server | both
x-prismlauncher-loaders = ["fabric", "quilt"]
x-prismlauncher-mc-versions = ["1.20.1"]
x-prismlauncher-release-type = "release"
x-prismlauncher-version-number = "mc1.20.1-0.5.11"
x-prismlauncher-lock-update = false
x-prismlauncher-dependencies = [ { addonId = "P7dR8mSH", type = "required" } ]

[download]
mode = "url"                                      # ou "metadata:curseforge"
url = "https://cdn.modrinth.com/data/AANobbMI/versions/…/sodium-….jar"
hash-format = "sha512"                            # Modrinth: sha512; CurseForge: sha1 (ou murmur2)
hash = "…"

[update.modrinth]
mod-id = "AANobbMI"
version = "…"
# ou:
# [update.curseforge]
# project-id = 394468
# file-id = 4712345
```

**Recomendação para o Hermes:** adotar o **mesmo formato** (packwiz + campos `x-*`). Vantagens: compatibilidade bidirecional com Prism e packwiz (importar e exportar instâncias sem perda) e formato legível e versionável em git. Usar o prefixo `x-hermes-*` para campos próprios e **ler** também `x-prismlauncher-*`. Se o arquivo vier do Prism, preservar os campos desconhecidos ao regravar.

Alternativa considerada: um índice único (`mods.lock.json`/SQLite) por instância. É mais rápido para muitas consultas, mas perde a compatibilidade. **Opção híbrida:** `.pw.toml` como fonte da verdade e cache SQLite por instância para a UI.

### 6.2 Detecção da versão instalada

Para cada arquivo em `mods/` (inclusive `.jar.disabled`, a convenção de desativação do Prism/MultiMC):

1. Se existe `.pw.toml` com `filename` igual e o hash confere: já identificado.
2. Senão, calcular **sha512** (Modrinth), **sha1** e **murmur2** (CurseForge) num único passe de leitura.
3. `POST /v2/version_files` (Modrinth) e `POST /v1/fingerprints/432` (CurseForge), em lote.
4. Gravar `.pw.toml` com o provedor encontrado. Se ambos acharem, preferir **Modrinth** (download sem bloqueios, sem chave), configurável.
5. Não identificados: tratar como "local". Extrair nome, versão e ícone do próprio jar (`fabric.mod.json`, `quilt.mod.json`, `META-INF/mods.toml`, `META-INF/neoforge.mods.toml`, `mcmod.info`) só para exibição.

Cache de hashes por `(caminho, tamanho, mtime)` para não re-hashear a cada abertura.

### 6.3 Checagem de updates

- **Modrinth:** `POST /v2/version_files/update` com os hashes, `loaders` (loader da instância; considerar Quilt aceitando Fabric) e `game_versions` (versão exata da instância). Filtrar pelo canal permitido (release/beta/alpha, configurável por instância e por mod).
- **CurseForge:** `GET /v1/mods/{modId}/files?gameVersion=…&modLoaderType=…` por projeto (ou `POST /v1/mods` para obter `latestFilesIndexes` em lote, mais eficiente **[a confirmar a completude de `latestFilesIndexes`]**). Comparar `fileDate`/`id` com o instalado.
- Respeitar `lock-update = true` (o usuário "fixou" a versão).
- Apresentar lista com versão atual → nova, changelog (Modrinth `changelog` em markdown; CF via endpoint de changelog em HTML, sanitizar) e seleção em massa.
- Frequência: sob demanda, mais uma checagem automática opcional (por exemplo ao abrir a instância, no máximo 1×/dia), sempre em segundo plano.

### 6.4 Troca de versão (atualizar ou rebaixar)

1. Baixar o novo arquivo para um diretório temporário e validar o hash.
2. Transação: mover o antigo para `.hermes/backup/<timestamp>/`, mover o novo para `mods/` e regravar `.pw.toml`.
3. Se o nome do arquivo mudou, remover o antigo (isso faz parte do backup).
4. Rollback em caso de falha. Backups expiram (por exemplo mantém os últimos 5).
5. Não permitir enquanto a instância está em execução (arquivos travados no Windows).

### 6.5 Resolução de dependências e conflitos

- Ao instalar ou atualizar, expandir as dependências `required` recursivamente (Modrinth `dependencies`; CF `relationType = 3`), escolhendo para cada projeto a versão mais recente compatível com (loader, versão MC, canal). Evitar ciclos com um conjunto de visitados.
- Dependência já instalada (mesmo projeto, qualquer versão compatível): não duplicar. Se a dependência exigir uma **versão específica** (`version_id`) diferente da instalada: apontar conflito e oferecer trocar.
- `optional`: listar como sugestão, desmarcada.
- `incompatible`/`Incompatible (5)`: bloquear com explicação ("X é incompatível com Y instalado"), com opção de forçar.
- `embedded`/`EmbeddedLibrary (1)`: ignorar.
- **Cross-platform:** uma dependência CF pode já estar instalada via Modrinth (mesmo mod em outra plataforma). Mitigação: comparar o **mod id interno** do jar (`fabric.mod.json`/`mods.toml`) além do id de projeto. Fabric Loader e (Neo)Forge também validam na inicialização, e o log do jogo é a última linha de defesa.
- Fabric API vs. Quilted Fabric API (QFAPI) em instâncias Quilt: tratar como equivalentes **[regra a definir]**.
- Mostrar um **plano** antes de aplicar (instalar N, atualizar M, conflitos K).

---

## 7. Cache, rate limiting, User-Agent, conformidade e modo offline

### 7.1 User-Agent

Formato único para todas as requisições:

```
HermesClient/<versão> (+https://<site-do-projeto>; <contato>)
```

Sem dados do usuário (nome, e-mail, UUID). O Modrinth exige identificação. Para os demais serviços é boa prática e facilita contato em caso de abuso.

### 7.2 Camada HTTP comum (requisitos)

- Cliente HTTP único (`reqwest` + `rustls`) com pool por host, HTTP/2, timeouts (conexão 10 s, leitura 30 s, downloads grandes com timeout de inatividade em vez de total).
- **Rate limiter por host** (token bucket):
  - `api.modrinth.com`: 300/min, lido dinamicamente de `X-Ratelimit-*`.
  - `api.curseforge.com`: sem limite público **[a confirmar]**. Usar conservadoramente ~10 req/s e preferir endpoints em lote.
  - `api.minecraftservices.com`: baixo. Serializar por conta e nunca repetir login em loop.
  - `sessionserver.mojang.com`: ~200 req/2 min.
- **429/503:** respeitar `Retry-After`. Backoff exponencial com jitter (base 1 s, máximo 60 s, até 5 tentativas). Nada de retry em 4xx (exceto 408/429).
- **Downloads:** paralelismo limitado (por exemplo 8–16 simultâneos no total, 4–6 por host), retomada com `Range` quando suportado, verificação de hash **obrigatória** quando o hash é conhecido e escrita atômica (arquivo `.part` → rename).
- Fila de prioridades: ações da UI (busca) antes de downloads em massa.

### 7.3 Cache

| Recurso | Estratégia | TTL |
|---|---|---|
| Arquivos com hash conhecido (libs, assets, mods, runtimes Java) | **Content-addressed store** global (`<data>/cache/objects/<sha1[0..2]>/<sha1>`), compartilhado entre instâncias. Hardlink ou cópia para a instância. | Permanente (GC por referência) |
| Version manifest, índices de loaders | Disco + `ETag`/`If-Modified-Since` | 10 min – 1 h |
| Version JSON (Mojang), perfis de loader por versão exata | Disco | Imutável |
| Respostas de busca (Modrinth/CF) | Memória (LRU) | 5 min |
| Projeto/versão por id | Disco (SQLite `http_cache`) | 1 h – 24 h |
| Tags e categorias | Disco | 24 h |
| Ícones e imagens de projetos | Disco (LRU por tamanho) | 7 dias |
| Texturas de skin | Disco | Permanente (hash na URL) |

Respeitar `Cache-Control` quando presente. Para o CurseForge, verificar nos termos se há limite de retenção de dados **[a confirmar]**.

### 7.4 Chaves de API e client IDs no binário

**Client ID Microsoft:** é um identificador **público** por definição (cliente público, sem secret). Ele aparece na URL de autorização visível ao usuário. Não há o que esconder. Pode ficar no código ou na config de build. Recomendação: definir via **variável de build** (`HERMES_MSA_CLIENT_ID`), com o valor oficial injetado no CI de release. Forks devem usar o próprio ID (documentar no README, como o Prism faz).

**Chave CurseForge:** tecnicamente é um segredo, mas **qualquer segredo embutido em um app desktop distribuído é extraível** (strings, depurador, proxy MITM com CA própria). Opções:

| Opção | Descrição | Prós | Contras |
|---|---|---|---|
| 1 — Embutida em texto claro (Prism) | Chave no código/config de build | Simples. Precedente amplo (Prism a publica até no repositório). | Extração trivial. Se abusada, a CF revoga e **quebra todos os usuários**. Repositório público expõe a chave. |
| 2 — Embutida ofuscada | Injetada no CI (não no repositório), com XOR/split/ofuscação leve | Evita scraping automático de repositórios/binários e vazamento por fork | Não resiste a análise dedicada (é só fricção) |
| 3 — Proxy próprio | O Hermes chama `api.hermes…/cf/*`, que adiciona a chave no servidor | Chave nunca sai do servidor. Permite rate limit, cache central e rotação sem nova release. | Custo e operação de infraestrutura, ponto único de falha e latência. Pode exigir aval da CF (os termos podem tratar proxies/caches de forma específica) **[a confirmar]**. Os downloads continuam direto do CDN. |
| 4 — Chave do usuário | O usuário cola a própria chave nas configurações | Zero risco para o projeto | UX péssima. Inviável para usuários comuns (pode existir como override avançado). |

**Recomendação:** **Opção 2 na v1** (chave injetada no CI a partir de *secret* do repositório, nunca commitada, ofuscação leve, com override por config para desenvolvedores e forks), mais **plano de rotação** (a chave pode ser atualizada por um endpoint de configuração remota assinado, se a CF permitir). Reavaliar a **Opção 3** se houver abuso ou se a CF recomendar. Antes de decidir, ler os termos e, se possível, **perguntar à CF** qual modelo preferem para apps desktop open source.

Outros:

- **Modrinth:** sem chave.
- **Technic:** parâmetro `build`, sem chave.
- **FTB:** depende de autorização.

### 7.5 Atribuição e conformidade

- Exibir em cada resultado de busca e página de projeto a **plataforma de origem** (logo/nome Modrinth/CurseForge), o **autor** e o link para a página original. Botão "Ver no site".
- Não remover anúncios nem contornar monetização. Downloads do CurseForge só via `downloadUrl` oficial. Respeitar `allowModDistribution`.
- Não hospedar nem espelhar arquivos de terceiros (exceto o cache local do usuário).
- Marca: "Minecraft" é marca da Mojang/Microsoft. Seguir os *Minecraft Usage Guidelines* (não sugerir afiliação oficial; incluir o aviso "NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT." **[a confirmar texto vigente]**).
- Política de privacidade: listar quais serviços são contatados e quais dados são enviados (tokens apenas para Microsoft/Mojang; hashes de arquivos para Modrinth/CF). Necessária também para o formulário de aprovação do client ID.
- Telemetria própria: opt-in, se existir. Nada nesta fase.

### 7.6 Tratamento offline

- Detectar conectividade de forma **passiva**: falhas de rede em requisições reais definem o estado "offline" com retentativa periódica. Não pingar serviços à toa.
- **Lançar instância offline:** possível se todos os arquivos estiverem presentes e verificados (pular checagem de updates e manifest). Conta MSA com token válido → online normal. Token expirado e sem rede → lançar em modo offline com o nome do perfil (singleplayer/LAN) e avisar.
- Busca e loja de conteúdo: mostrar estado "sem conexão" e resultados de cache quando houver.
- Filas de download: pausar e retomar automaticamente quando a rede voltar.
- Skins: o preview usa o cache de texturas. Uploads **não** são enfileirados para depois: sem rede, falham com mensagem clara, porque o upload é uma ação explícita do usuário.

---

## 8. Tabela resumida de endpoints

| Serviço | Método | Endpoint | Auth | Finalidade |
|---|---|---|---|---|
| Microsoft | GET | `https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize` | — | Auth code + PKCE |
| Microsoft | POST | `https://login.microsoftonline.com/consumers/oauth2/v2.0/token` | client_id | Troca de código, refresh, poll do device code |
| Microsoft | POST | `https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode` | client_id | Device code |
| Xbox | POST | `https://user.auth.xboxlive.com/user/authenticate` | RPS `d=<token>` | Token XBL + uhs |
| Xbox | POST | `https://xsts.auth.xboxlive.com/xsts/authorize` | XBL | XSTS (RP `rp://api.minecraftservices.com/`) |
| Minecraft | POST | `https://api.minecraftservices.com/authentication/login_with_xbox` | XSTS | Token MC (24 h) |
| Minecraft | GET | `https://api.minecraftservices.com/entitlements/mcstore` | Bearer MC | Posse |
| Minecraft | GET | `https://api.minecraftservices.com/minecraft/profile` | Bearer MC | Perfil, skins, capas |
| Minecraft | POST | `https://api.minecraftservices.com/minecraft/profile/skins` | Bearer MC | Trocar skin (multipart ou JSON url) |
| Minecraft | DELETE | `https://api.minecraftservices.com/minecraft/profile/skins/active` | Bearer MC | Resetar skin |
| Minecraft | PUT | `https://api.minecraftservices.com/minecraft/profile/capes/active` | Bearer MC | Ativar capa |
| Minecraft | DELETE | `https://api.minecraftservices.com/minecraft/profile/capes/active` | Bearer MC | Ocultar capa |
| Mojang | GET | `https://sessionserver.mojang.com/session/minecraft/profile/{uuid}` | — | Texturas públicas |
| Mojang | GET | `https://piston-meta.mojang.com/mc/game/version_manifest_v2.json` | — | Lista de versões |
| Mojang | GET | `https://piston-meta.mojang.com/v1/packages/{sha1}/{id}.json` | — | Version JSON (URL vinda do manifest) |
| Mojang | GET | `https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json` | — | Runtimes Java |
| Mojang | GET | `https://resources.download.minecraft.net/{hh}/{hash}` | — | Assets |
| Mojang | GET | `https://libraries.minecraft.net/…` | — | Bibliotecas |
| Fabric | GET | `https://meta.fabricmc.net/v2/versions/loader/{mc}` · `…/{mc}/{loader}/profile/json` | — | Versões e perfil |
| Quilt | GET | `https://meta.quiltmc.org/v3/versions/loader/{mc}` · `…/{mc}/{loader}/profile/json` | — | Versões e perfil |
| Forge | GET | `https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json` | — | Recommended/latest |
| Forge | GET | `https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml` | — | Todas as versões |
| Forge | GET | `https://maven.minecraftforge.net/net/minecraftforge/forge/{v}/forge-{v}-installer.jar` | — | Installer |
| NeoForge | GET | `https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge` | — | Versões |
| NeoForge | GET | `https://maven.neoforged.net/releases/net/neoforged/neoforge/{v}/neoforge-{v}-installer.jar` | — | Installer |
| Modrinth | GET | `https://api.modrinth.com/v2/search` | — (UA obrigatório) | Busca com facets |
| Modrinth | GET | `/v2/project/{id}` · `/v2/projects` · `/v2/project/{id}/version` · `/v2/version/{id}` · `/v2/versions` | — | Projetos e versões |
| Modrinth | GET/POST | `/v2/version_file/{hash}` · `/v2/version_files` | — | Lookup por hash |
| Modrinth | POST | `/v2/version_file/{hash}/update` · `/v2/version_files/update` | — | Updates |
| Modrinth | GET | `/v2/tag/{category,loader,game_version,project_type}` | — | Filtros |
| CurseForge | GET | `https://api.curseforge.com/v1/mods/search` | `x-api-key` | Busca (gameId 432) |
| CurseForge | GET/POST | `/v1/mods/{id}` · `/v1/mods` | `x-api-key` | Projetos |
| CurseForge | GET/POST | `/v1/mods/{id}/files` · `/v1/mods/{id}/files/{fileId}` · `/v1/mods/files` | `x-api-key` | Arquivos |
| CurseForge | GET | `/v1/mods/{id}/files/{fileId}/download-url` · `…/changelog` | `x-api-key` | Download e changelog |
| CurseForge | POST | `/v1/fingerprints/432` · `/v1/fingerprints/fuzzy/432` | `x-api-key` | Identificação murmur2 |
| CurseForge | GET | `/v1/categories?gameId=432` · `/v1/minecraft/version` · `/v1/minecraft/modloader` | `x-api-key` | Metadados |
| Technic | GET | `https://api.technicpack.net/search?build=…&q=…` · `/trending?build=…` · `/modpack/{slug}?build=…` | — | Packs **[não oficial]** |
| Solder | GET | `{solder}/modpack/{slug}` · `{solder}/modpack/{slug}/{build}` | — | Builds de pack |
| FTB | GET | `https://api.feed-the-beast.com/v1/modpacks/public/modpack/{id}[/{versionId}]` | — | **[política a confirmar]** |
| FTB Legacy | GET | `https://dist.creeper.host/FTB2/static/{modpacks,thirdparty,<codigo>}.xml` | — | Packs legados |
| ATLauncher | GET | `https://api.atlauncher.com/v1/…` | — | **[fora da v1]** |

---

## 9. Decisões em aberto

| # | Decisão | Opções | Recomendação | Dono / prazo |
|---|---|---|---|---|
| D1 | **Client ID Microsoft**: quando e como solicitar aprovação (`aka.ms/mce-reviewappid`) | Solicitar já / após MVP | **Solicitar já**, com site e política de privacidade mínimos. Está no caminho crítico, com prazo de análise desconhecido. | — |
| D2 | Quem é o "dono" do registro Entra (conta pessoal vs. organização/tenant do projeto) | Pessoal / org | Tenant de uma **organização do projeto**, para não depender de uma pessoa. Documentar quem tem acesso. | — |
| D3 | Plano B se a aprovação for negada ou demorar | Só offline / atrasar lançamento | Lançar beta fechado só para devs com client ID próprio aprovado. **Não** usar IDs de terceiros. | — |
| D4 | **Chave CurseForge**: solicitar, e modelo de proteção | Texto claro / ofuscada via CI / proxy / chave do usuário | Solicitar cedo. **Ofuscada via CI** na v1 + override por config. Avaliar proxy se houver abuso. **Consultar a CF** sobre o modelo preferido e sobre cache. | — |
| D5 | Política de conta offline | Livre / exige MSA com jogo / proibida | **Exige ≥ 1 MSA com posse** (modelo Prism), tolerante a falta de rede | — |
| D6 | Fluxo de login padrão | PKCE loopback / device code / webview | **PKCE + navegador do sistema**, device code como alternativa. Sem webview. | — |
| D7 | Armazenamento de segredos | Uma entrada de keyring por segredo / vault cifrado com chave no keyring | **Vault cifrado** (evita limite de 2560 bytes do Windows) | — |
| D8 | Fonte de metadados de loaders | APIs upstream diretas / meta do Prism / meta próprio | Upstream direto para Fabric/Quilt/NeoForge. Para Forge, avaliar **pedir permissão para o meta do Prism** ou hospedar gerador próprio. | — |
| D9 | Instalação do Forge/NeoForge moderno | Rodar installer oficial headless / reimplementar processors | v1: **installer headless**. v2: runner próprio com cache. | — |
| D10 | Suporte a Forge ≤ 1.5.2 (jar mods), LiteLoader, ATLauncher | Sim / não / depois | **Depois** (fora da v1) | — |
| D11 | FTB | Download via `api.feed-the-beast.com` / só importação | **Só importação** até autorização escrita da FTB | — |
| D12 | Technic: valor do parâmetro `build` | `hermes` / outro | Testar e, se necessário, contatar a Technic | — |
| D13 | Formato de metadata de mods | packwiz `.pw.toml` (compatível com Prism) / índice próprio | **packwiz + `x-hermes-*`**, lendo `x-prismlauncher-*`. Cache SQLite opcional. | — |
| D14 | Provedor preferido quando o mod existe em ambos | Modrinth / CurseForge / pergunta | **Modrinth** por padrão, configurável | — |
| D15 | Renderização do preview de skin | Software / wgpu offscreen / isométrico | **Rasterizador por software** em crate isolado | — |
| D16 | Fallback de Java quando a Mojang não oferece runtime para a plataforma | Adoptium / Zulu / só detecção local | **Adoptium API** + detecção local **[validar licenças]** | — |
| D17 | Lista de domínios permitidos em `.mrpack` | Estrita (spec) / aviso | **Estrita** com override por aviso explícito | — |
| D18 | Aviso de marca e política de privacidade | — | Redigir antes de D1 | — |

---

## 10. Referências

- Minecraft Wiki — *Microsoft authentication* (antigo wiki.vg): https://minecraft.wiki/w/Microsoft_authentication
- Minecraft Wiki — *Mojang API*: https://minecraft.wiki/w/Mojang_API
- Minecraft Wiki — *Game files* / version JSON / *client.json*: https://minecraft.wiki/w/Client.json
- Microsoft — OAuth 2.0 auth code flow: https://learn.microsoft.com/entra/identity-platform/v2-oauth2-auth-code-flow
- Microsoft — Device code flow: https://learn.microsoft.com/entra/identity-platform/v2-oauth2-device-code
- Microsoft — Restrições de redirect URI (localhost/loopback): https://learn.microsoft.com/entra/identity-platform/reply-url
- Microsoft Q&A — "Invalid app registration" / XboxLive.signin: https://learn.microsoft.com/en-us/answers/questions/5768276/
- Formulário de aprovação Minecraft API: https://aka.ms/mce-reviewappid
- minecraft-launcher-lib — Microsoft Login: https://minecraft-launcher-lib.readthedocs.io/en/latest/tutorial/microsoft_login.html
- Modrinth API: https://docs.modrinth.com/api/ · formato mrpack: https://support.modrinth.com/en/articles/8802351-modrinth-modpack-format-mrpack
- CurseForge API: https://docs.curseforge.com/rest-api/ · termos: https://support.curseforge.com/en/support/solutions/articles/9000207405
- Fabric Meta: https://meta.fabricmc.net/ · Quilt Meta: https://meta.quiltmc.org/
- NeoForge — versionamento: https://docs.neoforged.net/docs/gettingstarted/versioning · 26.1: https://neoforged.net/news/26.1release/
- Prism Launcher — remoção do FTB: https://prismlauncher.org/news/ftb-removal
- Prism Launcher — código-fonte (referência de comportamento: `buildconfig/BuildConfig.h`, `CMakeLists.txt`, `launcher/modplatform/*`, `launcher/minecraft/auth/*`): https://github.com/PrismLauncher/PrismLauncher
- Technic Solder: https://github.com/TechnicPack/TechnicSolder · gist comunitário da Platform API: https://gist.github.com/sleeyax/eb6fecd766f127175cd63c3ad42c52c1
- packwiz (formato `.pw.toml`): https://packwiz.infra.link/reference/pack-format/
