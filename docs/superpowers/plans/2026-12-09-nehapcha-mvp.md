# Nehapcha MVP Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Entregar o addon Windows fixo para o captcha do AION 2, com som, app mobile atualizado para WebRTC, WhatsApp, Telegram, digitação mobile e pausa real de um macro interno via backend HID.

**Architecture:** Rust possui detecção, sessões, macro, input, mobile e notificações. Tauri 2 expõe comandos/eventos para Svelte 5. WebSocket permanece para pairing/sinalização e WebRTC para stream/controle; Baileys roda em sidecar Node e os demais canais ficam no Rust.

**Tech Stack:** Rust stable, Tauri 2, Tokio, Svelte 5, TypeScript, Vite, pnpm, Vitest, Testing Library, `image`, `rodio`, `windows-rs`, VIIPER 0.9, Node 22 LTS, Baileys 7, Telegram Bot API.

**Spec:** `docs/superpowers/specs/2026-12-09-nehapcha-design.md`

## Global Constraints

- Novo repositório local `../nehapcha`; não modificar o produto antigo.
- Detector fixo do AION 2; sem catálogo, seleção ou editor de perfis.
- Um macro interno cadastrado, com hotkey configurável como F10; não depender de pausa de G HUB/iCUE.
- Não resolver captcha, usar OCR, automatizar resposta ou prometer indetectabilidade.
- Sem painel desktop de captcha, stream local ou “Go to window”.
- `paired_devices.json` continua compatível para evitar re-pairing; o mobile existente será atualizado para WebRTC. WebSocket somente pairing/sinalização, sem fallback de stream para o app antigo.
- Não copiar código GPL do `abidr/open-ghub`, assets da Logitech ou a identidade G HUB.
- UI em `pt-BR` e `en`, contraste 4.5:1, foco 3:1, teclado e reduced motion.
- Workers não escrevem testes; o orquestrador escreve, integra e executa todos os testes.
- Não executar `git commit`, publicar repositório ou criar release sem pedido explícito.
- Cada task termina com `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `pnpm check` e `pnpm test` quando aplicável.

## Review Focus

- F10 ou captcha durante um delay longo: interromper, liberar input e só depois aceitar digitação; Task 4.
- Pareamento migrado e mobile atualizado: preservar hashes/tópicos sem re-pairing e negociar WebRTC corretamente; Tasks 2, 5, 6 e 7.
- Frame antigo após o usuário digitar: recusar comando stale e nunca atrasar controle atrás de JPEG; Task 5.
- WhatsApp desconectado ou Telegram 429: preservar som/ntfy e não vazar credenciais; Tasks 6 e 7.
- Anchor em tela HiDPI, região flat ou captura minimizada: não produzir falso `Appeared` nem panic; Task 3.

---

### Task 1: Novo repositório, identidade e shell

**Files:**
- Create: `package.json`
- Create: `pnpm-lock.yaml`
- Create: `vite.config.ts`
- Create: `svelte.config.js`
- Create: `tsconfig.json`
- Create: `index.html`
- Create: `src/main.ts`
- Create: `src/App.svelte`
- Create: `src/styles/tokens.css`
- Create: `src/styles/global.css`
- Create: `src/lib/i18n/{index.ts,pt-BR.ts,en.ts}`
- Create: `src/lib/components/{AppShell.svelte,StatusBadge.svelte,Logo.svelte}`
- Create: `src-tauri/{Cargo.toml,build.rs,tauri.conf.json}`
- Create: `src-tauri/src/{main.rs,lib.rs,runtime.rs}`
- Test: `src/lib/i18n/i18n.test.ts`
- Test: `src/lib/components/AppShell.test.ts`
- Test: `src/styles/contrast.test.ts`
- Test: `src-tauri/src/runtime.rs`

**Interfaces:**
- Produces: `RuntimeStatus { version: String, platform: String }` e comando `get_runtime_status()`.
- Produces: `Locale = "pt-BR" | "en"` e `t(key: MessageKey, locale: Locale): string`.
- Produces: cinco rotas `home`, `macro`, `mobile`, `notifications`, `settings`.

- [ ] **Step 1: O orquestrador escreve os testes de contrato**

Testar identidade do runtime, mesmas chaves nos dois idiomas, fallback `pt-BR`, um `main`, navegação por Tab/Enter, ausência de violações axe e contraste dos pares texto/fundo ≥4.5 e foco/fundo ≥3.

- [ ] **Step 2: Executar e confirmar FAIL**

Run: `pnpm test` e `cargo test --manifest-path src-tauri/Cargo.toml runtime`
Expected: FAIL porque o scaffold/contratos ainda não existem.

- [ ] **Step 3: Worker cria o shell e o design system**

Inicializar Git local. Fixar Svelte `^5` e Tauri `^2`, gerar lockfile e configurar `productName: "Nehapcha"` e `com.neha.nehapcha`. Janela inicial 1100×760 e mínima 360×640. Criar logo SVG próprio e usar Inter local.

Tokens iniciais: fundo `#0F1115`, card `#171B22`, texto `#F3F6FA`, muted `#A7B0BE`, primary `#7C3AED`, focus `#67E8F9`, border `#303947`, danger `#FB7185`. Não copiar CSS do Open GHub. Não adicionar testes.

- [ ] **Step 4: O orquestrador valida**

Run: `pnpm install --frozen-lockfile`, `pnpm check`, `pnpm test`, `cargo test --manifest-path src-tauri/Cargo.toml`.
Expected: PASS e shell abre sem erro no host disponível.

### Task 2: Configuração e migração mínima

**Files:**
- Create: `src-tauri/src/config/{mod.rs,model.rs,store.rs,legacy.rs}`
- Test: `src-tauri/src/config/tests.rs`
- Test: `tests/fixtures/legacy/{config.toml,paired_devices.json}`

**Interfaces:**
- Produces: `AppConfig { capture: CaptureConfig, audio: AudioConfig, macro: MacroConfig, mobile: MobileConfig, notifications: NotificationConfig, locale: Locale }`.
- Produces: `ConfigLoad { config: AppConfig, warnings: Vec<ConfigWarning> }` e `load_or_default(path: &Path) -> Result<ConfigLoad, ConfigError>`.
- Produces: `save_atomic(path: &Path, config: &AppConfig) -> Result<(), ConfigError>`.
- Produces: `import_legacy(source: &Path, destination: &Path) -> Result<ImportReport, ConfigError>`.
- Defaults: intervalo 500 ms, 15 fps, hotkey macro `F10`, som repetindo a cada 10 s, ntfy `https://ntfy.sh`.

- [ ] **Step 1: O orquestrador escreve testes de validação**

Cobrir arquivo ausente, TOML inválido, intervalo abaixo de 50 ms, fps acima de 30, volume acima de 100, hotkey inválida e save atômico sem `.tmp` residual. Config não contém tokens WhatsApp/Telegram.

- [ ] **Step 2: O orquestrador escreve testes de migração**

Assertar cópia byte a byte de `paired_devices.json`, importação de som e somente campos ainda suportados. Não importar `profiles/`, logs, debug, update nem `installed.flag`. Origem permanece inalterada; origem igual ao destino é recusada.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml config::tests`
Expected: FAIL por ausência do módulo.

- [ ] **Step 4: Worker implementa modelos, store e importador**

Usar Serde/TOML, defaults e warnings por campo. Origem instalada `%LOCALAPPDATA%\Programs\Neha Captcha`; portable explícito. Destino `%APPDATA%\Nehapcha`. Copiar, nunca mover nem compartilhar arquivos. Não implementar segredos nem testes.

- [ ] **Step 5: O orquestrador valida**

Run: `cargo test --manifest-path src-tauri/Cargo.toml config::tests` e clippy.
Expected: PASS.

### Task 3: Detector AION 2, eventos e som

**Files:**
- Create: `src-tauri/src/capture/{mod.rs,windows.rs}`
- Create: `src-tauri/src/detection/{mod.rs,geometry.rs,matcher.rs,watcher.rs}`
- Create: `src-tauri/src/captcha/{mod.rs,session.rs}`
- Create: `src-tauri/src/audio/{mod.rs,player.rs,repeater.rs}`
- Create: `assets/daeva-anchor.png`
- Create: `assets/alert.wav`
- Test: `src-tauri/src/detection/tests.rs`
- Test: `src-tauri/src/captcha/tests.rs`
- Test: `src-tauri/src/audio/tests.rs`
- Test: `tests/fixtures/detection/*.png`

**Interfaces:**
- Produces: `Frame { width, height, gray, captured_at_ms }` e `trait CaptureSource { fn grab(&mut self) -> Result<Frame, CaptureError>; }`.
- Produces: `Match { x, y, scale, score }` e `trait Matcher { fn best_match(..., prefer_scale: Option<f32>) -> Option<Match>; }`.
- Produces: `PresenceEvent::{Appeared,Gone}` após respectivamente 2 hits e 3 misses.
- Produces: `CaptchaEvent { kind, session_id, host_name, occurred_at_ms, expires_at_ms }`.
- Produces: `trait AudioOutput { play(path, volume), stop() }` e `AlertAudio::{on_event,test,stop}`.

- [ ] **Step 1: O orquestrador cria fixtures e testes do detector**

Usar o anchor Daeva atual em scales 0.5, 1.0 e 2.5. Assertar threshold 0.85, coordenada dentro de 2 px, scale refinada dentro de 0.05, região central 60%, score não finito como zero, frame vazio e anchor maior que a região sem panic. A geometria fica privada em `geometry.rs`.

- [ ] **Step 2: O orquestrador testa sessões e som**

Com fakes, cobrir sweep 0.5–2.5, três escalas por tick, preferência pela última scale, dois hits/três misses, sessão incremental, TTL 120000 ms, captura com erro e restart após 3 s. Som: volume 0–100, `Appeared` inicia, update não reinicia, `Gone` para, repetição 10 s e arquivo ausente sem panic.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml detection`, `captcha` e `audio`.
Expected: FAIL pelas interfaces ausentes.

- [ ] **Step 4: Worker implementa detector e eventos**

Matching numericamente equivalente a GaussianBlur sigma 1.2 + `TM_CCOEFF_NORMED`, refinamento `[-0.1,-0.05,0.05,0.1]` e rejeição fora de ±1.001. Isolar a biblioteca atrás de `Matcher`. Implementar captura de monitores e PrintWindow por título com DPI awareness; janela minimizada retorna erro recuperável.

- [ ] **Step 5: Worker implementa áudio**

Usar `rodio`, volume `volume / 100`, thread própria e shutdown explícito. WAV obrigatório; outros formatos somente se habilitados e verificados. Copiar os assets pertencentes ao projeto atual como baseline inicial. Não adicionar testes.

- [ ] **Step 6: O orquestrador valida e mede**

Run: `cargo test --manifest-path src-tauri/Cargo.toml` e clippy.
Expected: PASS; registrar tempo de sweep no hardware disponível sem tratá-lo como benchmark Windows.

### Task 4: Input HID e macro interno com pausa real

**Files:**
- Create: `src-tauri/src/input/{mod.rs,model.rs,send_input.rs,viiper.rs}`
- Create: `src-tauri/src/macro_engine/{mod.rs,model.rs,engine.rs,scheduler.rs}`
- Test: `src-tauri/src/macro_engine/tests.rs`
- Test: `src-tauri/src/input/tests.rs`

**Interfaces:**
- Produces: `MacroAction::{Key,MouseButton,MouseMove,Delay}` e `MacroDefinition { hotkey, actions, repeat, target_window }`.
- Produces: `MacroState::{Stopped,Running,PausePending,Paused,Faulted}`.
- Produces: `trait InputBackend` com key/mouse down/up, move, `release_all()` e `health()`.
- Produces: `MacroEngine::{start,pause,resume,state}`; `pause()` retorna ack somente após fila parada e `release_all()` concluído.
- Produces: `MobileInputGate::typing_allowed(state: MacroState) -> bool` verdadeiro em `Stopped` ou `Paused`; `Stopped` é seguro porque o scheduler não possui trabalho ativo.

- [ ] **Step 1: O orquestrador escreve testes de transição**

Cobrir F10, delay cancelável, fila limitada, geração antiga descartada no dequeue e antes do evento, release de todas as teclas/botões, resume explícito e ausência de resume automático.

- [ ] **Step 2: O orquestrador testa falhas e o gate**

Backend falhando em `release_all` ou timeout produz `Faulted`; typing permanece bloqueado em `Running`, `PausePending` e `Faulted`; `Stopped` e `Paused` liberam. Um erro de health não altera estado para Running.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml macro_engine` e `input`.
Expected: FAIL pelas interfaces ausentes.

- [ ] **Step 4: Worker implementa engine e backends**

Uma tarefa Tokio possui scheduler/fila/timers. Implementar SendInput via `windows-rs` e VIIPER 0.9 via cliente Rust. Neutralização e shutdown chamam `release_all`. Sem driver novo, scripting, macro externo ou testes escritos pelo worker.

- [ ] **Step 5: O orquestrador valida**

Run: `cargo test --manifest-path src-tauri/Cargo.toml macro_engine`, `input` e clippy.
Expected: PASS, incluindo stress de 100 pausas durante delays sem input posterior ao ack.

### Task 5: Mobile v1, stream e digitação protegida

**Files:**
- Create: `src-tauri/src/mobile/{mod.rs,protocol.rs,pairing.rs,devices.rs,server.rs,stream.rs,relay.rs}`
- Test: `src-tauri/src/mobile/protocol_tests.rs`
- Test: `src-tauri/src/mobile/server_tests.rs`
- Test: `src-tauri/src/mobile/stream_tests.rs`
- Test: `tests/fixtures/mobile/v1/*.json`

**Interfaces:**
- Consumes: `CaptchaEvent`, `Frame`, `InputBackend` e `MobileInputGate`.
- Produces: `MobileService` com pairing QR, endpoint `/mobile` e servidor Tokio WebSocket.
- Produces: `PairedDevices::{load,save_atomic,pair,authenticate,push_topics}` preservando o formato atual.
- Produces: `LatestFrameQueue` com um frame por cliente e fila de controle separada.
- Produces: `RelayGuard::validate(session_id,frame_id,macro_state,foreground)` antes de qualquer input.

- [ ] **Step 1: O orquestrador cria golden tests v1**

Derivar fixtures dos testes atuais `tests/test_mobile.py`. Cobrir QR `neha-captcha-pair`, pair/auth, paired/ready, captcha appeared/updated/gone, push register/unregister/test, macro toggle, imagem base64 e status de erro. Nenhum campo obrigatório atual pode desaparecer.

- [ ] **Step 2: O orquestrador testa stream e relay**

Cobrir um frame pendente, drop antes de JPEG, controle nunca descartado, hash de dedup, TTL e isolamento entre clientes. Digitação/clique são recusados em frame stale, sessão antiga, janela sem foco, macro não pausado e `Faulted`. Clipboard/foco são restaurados nos caminhos locais aplicáveis. `macro_toggle` é testado sem captcha ativo e com interação desligada, confirmando que funciona a qualquer momento.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml mobile`
Expected: FAIL por ausência do servidor/contratos.

- [ ] **Step 4: Worker implementa protocolo e pairing**

Porta preferida 8765 com fallback efêmero, tokens hash SHA-256, QR expirando em 300 s e escrita atômica de devices. Esta task preserva o protocolo de referência para pairing/sinalização; Tasks 6 e 7 migram o stream mobile para WebRTC.

- [ ] **Step 5: Worker implementa stream e relay**

Captura/JPEG fora da fila de controle, latest-frame-only e métricas internas de idade. Ao abrir captcha ou teclado, aguardar `MacroEngine::pause`; só então ativar input mobile. Retomada primeiro fecha/drena entrada mobile. Não criar relay HTTP local nem testes.

- [ ] **Step 6: O orquestrador valida**

Run: `cargo test --manifest-path src-tauri/Cargo.toml mobile` e suíte completa.
Expected: PASS; teste de carga com frames lentos nunca atrasa `macro_toggle` ou digitação autorizada atrás de imagens.

### Task 6: WebRTC desktop e sinalização

**Files:**
- Create: `src-tauri/src/mobile/{webrtc.rs,webrtc_protocol.rs,webrtc_transport.rs}`
- Modify: `src-tauri/src/mobile/{mod.rs,protocol.rs,server.rs}`
- Create: `tools/webrtc-loopback.html`
- Test: `src-tauri/src/mobile/webrtc_tests.rs`

**Interfaces:**
- Consumes: WebSocket v1 autenticado, `CaptchaEvent`, `Frame`, `LatestFrameQueue` e `MacroEngine`.
- Produces: `trait PeerTransport` para isolar a crate WebRTC e permitir troca posterior sem alterar o restante.
- Produces: `features: ["webrtc"]` aditivo no `ready` e mensagens `webrtc_ready`, `webrtc_offer`, `webrtc_answer` e `webrtc_ice`.
- Produces: `control` confiável/ordenado e `frames` binário não ordenado com `maxRetransmits=0`.
- Produces: cabeçalho de 18 bytes `kind:u8,flags:u8,width:u16,height:u16,frame_id:u32,captured_unix_ms:u64` seguido do JPEG.
- Produces: erro visível e nova tentativa após 3 s na abertura, ICE restart após 5 s desconectado e pareamento preservado; sem fallback de stream para o app antigo.

- [ ] **Step 1: O orquestrador escreve testes de sinalização e cabeçalho**

Cobrir `features`, SDP offer/answer, ICE até null, campos aditivos ignoráveis pelo mobile antigo e encode/decode do cabeçalho com endian explícito. Nenhuma credencial ou resposta de captcha entra na sinalização.

- [ ] **Step 2: O orquestrador escreve testes loopback e reconexão**

Conectar dois peers locais: `control` preserva ordem e entrega comandos; `frames` entrega JPEG binário e não bloqueia controle. Simular fila, perda e timeout: um frame pendente, drop antes do encode, erro visível e nova oferta sem apagar paired_devices e sem `gone` congelado.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml webrtc`
Expected: FAIL pelos módulos ausentes.

- [ ] **Step 4: Worker implementa WebRTC e sinalização**

Usar crate `webrtc` com versão exata fixada, sem STUN/TURN ou SFU. Host candidates IPv4 literais, DTLS automático e SDP/ICE no WS autenticado. Implementar trait `PeerTransport`, canais e reconexão. O mobile será alterado na Task 7; não escrever testes.

- [ ] **Step 5: Worker implementa harness local**

`tools/webrtc-loopback.html` mede tempo até primeiro frame, idade do JPEG e RTT. O harness fica em loopback, não no painel do app e não vira relay local de produção.

- [ ] **Step 6: O orquestrador valida**

Run: `cargo test --manifest-path src-tauri/Cargo.toml webrtc`, suíte completa e o harness loopback.
Expected: controle e JPEG passam, reconexão preserva pareamento e nenhum teste depende de internet. Firewall UDP Windows e ponte binária React Native serão validados na Task 7.

### Task 7: Migrar o mobile existente para WebRTC

**Files:**
- Modify: `../neha-captcha-mobile/package.json`
- Modify: `../neha-captcha-mobile/package-lock.json`
- Create: `../neha-captcha-mobile/src/net/webrtc.ts`
- Create: `../neha-captcha-mobile/src/protocol/webrtc.ts`
- Modify: `../neha-captcha-mobile/src/net/connection.ts`
- Modify: `../neha-captcha-mobile/src/protocol/messages.ts`
- Modify: `../neha-captcha-mobile/src/screens/CaptchaScreen.tsx`
- Modify: `../neha-captcha-mobile/src/state/captchaReducer.ts`
- Test: `../neha-captcha-mobile/src/net/webrtc.test.ts`
- Test: `../neha-captcha-mobile/src/protocol/webrtc.test.ts`

**Interfaces:**
- Consumes: mensagens `webrtc_ready`, offer/answer/ICE, canais `control` e `frames` da Task 6.
- Produces: `WebRtcClient` com `connect`, `sendControl`, `onFrame`, `onControl`, `close` e estados de conexão.
- Produces: parser do cabeçalho binário de 18 bytes e render do JPEG, mantendo frame_id/session_id para RelayGuard.
- Produces: reconexão com erro visível e nova oferta; WebSocket somente pairing/sinalização, sem stream antigo.

- [ ] **Step 1: O orquestrador escreve testes Jest de protocolo e cliente**

Cobrir oferta/resposta/ICE, ordem do controle, cabeçalho big/little-endian definido pelo desktop, JPEG grande, frame truncado, sessão/frame stale e reconexão. PeerConnection é fake; testes não usam internet nem SFU.

- [ ] **Step 2: O orquestrador testa a tela e os comandos**

`CaptchaScreen` renderiza o frame novo, mantém digitação/macro no `control`, mostra erro de conexão e não volta ao stream WebSocket. ntfy, pareamentos e credenciais ficam preservados.

- [ ] **Step 3: Executar e confirmar FAIL**

Run em `../neha-captcha-mobile`: `npm test -- --runInBand webrtc`
Expected: FAIL pelos módulos/contratos ausentes.

- [ ] **Step 4: Worker implementa o cliente WebRTC**

Adicionar `@livekit/react-native-webrtc` com versão exata, `iceServers: []`, dois DataChannels e sinalização no WS autenticado. Implementar reconexão e métricas de idade/RTT. Não adicionar LiveKit server, STUN/TURN ou fallback de stream. Não escrever testes.

- [ ] **Step 5: Worker integra render e controles**

Usar `control` para text/key/click/drag/macro/result e `frames` para JPEG binário. Medir a ponte nativa→JS; se usar base64 nela, documentar custo e otimizar com caminho nativo sem dupla conversão quando necessário. Não alterar desktop nesta task.

- [ ] **Step 6: O orquestrador valida mobile e ponta a ponta**

Run: `npm test -- --runInBand`, `npm run lint`, TypeScript e builds Android/iOS disponíveis. Testar com o desktop loopback e depois dispositivo real em LAN, medindo idade p95 de frame e comandos. Se dispositivo/build nativo não estiver disponível, declarar o que ficou sem verificação.

### Task 8: Hub de eventos, ntfy e Telegram

**Files:**
- Create: `src-tauri/src/notifications/{mod.rs,hub.rs,ntfy.rs,ntfy_channels.rs,telegram.rs,secrets.rs}`
- Test: `src-tauri/src/notifications/tests.rs`

**Interfaces:**
- Consumes: `CaptchaEvent`.
- Produces: `trait Notifier { fn name(); async fn notify(event); async fn health(); }`.
- Produces: `NotificationHub::publish(event)` com uma entrega por canal e `appeared` por sessão.
- Produces: Telegram `sendMessage`, retry de 429 com `retry_after` e erros sanitizados.
- Produces: `NtfyChannels::{create,rotate,load,save_atomic,subscribe_url}` com canais independentes do mobile, tópicos `neha-<32 hex>` e persistência `notification_channels.json`.
- Produces: link `ntfy://<host>/<topic>` com `?secure=false` em HTTP, texto para copiar e dados para QR no desktop.

- [ ] **Step 1: O orquestrador testa hub e ntfy**

Cobrir um alerta por sessão, evento `gone` sem push, TTL expirado, um canal lento sem bloquear outro e compatibilidade com `tests/test_push.py`. Nenhuma imagem ou resposta entra no payload. Testar criação/rotação de canais ntfy independentes do mobile, URL `ntfy://host/topic`, `?secure=false` em HTTP, persistência atômica, tópicos mascarados e ausência deles nos logs. O teste de envio não afirma que existe assinante.

- [ ] **Step 2: O orquestrador testa Telegram e segredos**

Com servidor HTTP fake: sucesso, 400, 401, 403 e 429 com backoff. Assertar que logs e erros não contêm token nem URL `bot<TOKEN>`. Tokens ficam em Windows Credential Manager/DPAPI e nunca são devolvidos ao frontend.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml notifications`
Expected: FAIL pelas interfaces ausentes.

- [ ] **Step 4: Worker implementa hub e canais**

Entrega assíncrona independente, health por canal e ntfy atual preservado. Implementar criação/rotação e store de canais ntfy no desktop, link/QR sem depender do app próprio. Telegram usa cliente HTTP Rust sem logar URL com segredo. Não usar credenciais reais nem escrever testes.

- [ ] **Step 5: O orquestrador valida**

Run: `cargo test --manifest-path src-tauri/Cargo.toml notifications` e clippy.
Expected: PASS.

### Task 9: WhatsApp com sidecar Baileys

**Files:**
- Create: `sidecars/whatsapp/package.json`
- Create: `sidecars/whatsapp/package-lock.json`
- Create: `sidecars/whatsapp/src/{index.ts,baileys.ts,ipc.ts,store.ts}`
- Create: `src-tauri/src/notifications/whatsapp.rs`
- Create: `src-tauri/src/notifications/sidecar.rs`
- Modify: `src-tauri/tauri.conf.json`
- Test: `src-tauri/src/notifications/whatsapp_tests.rs`

**Interfaces:**
- Produces: IPC JSON Lines com comandos `pair`, `send`, `health`, `shutdown` e eventos `qr`, `ready`, `disconnected`, `sent`, `error`.
- Produces: `WhatsAppNotifier` implementando `Notifier`.
- Sidecar nunca recebe imagem ou resposta de captcha.

- [ ] **Step 1: O orquestrador testa IPC e lifecycle**

Com sidecar fake: QR, ready, send, reconexão não fatal, logout sem loop, timeout, processo morto e shutdown. Um erro nunca expõe auth state nem bloqueia Telegram/ntfy.

- [ ] **Step 2: O orquestrador testa armazenamento e payload**

Auth state fica em diretório privado do usuário, fora do repo; payload contém somente texto do alerta e host. Número/grupo é validado antes do envio; evento expirado não chega ao sidecar.

- [ ] **Step 3: Executar e confirmar FAIL**

Run: `cargo test --manifest-path src-tauri/Cargo.toml whatsapp`
Expected: FAIL por ausência do sidecar.

- [ ] **Step 4: Worker implementa sidecar e adapter Rust**

Node 22 LTS, pacote oficial Baileys 7 e lockfile. Empacotar como `externalBin` Tauri. Implementar adapter persistente próprio, QR/pairing code, fila curta e reconexão apenas quando não for logout. Não fazer login, enviar mensagens reais nem escrever testes.

- [ ] **Step 5: O orquestrador valida sem credenciais**

Run: `cargo test --manifest-path src-tauri/Cargo.toml whatsapp`, `npm --prefix sidecars/whatsapp ci` e check TypeScript.
Expected: PASS com sidecar fake; nenhuma conta real é necessária.

### Task 10: Cinco telas e verificação ponta a ponta

**Files:**
- Modify: `src-tauri/src/lib.rs`
- Create: `src-tauri/src/app_state.rs`
- Create: `src/lib/api.ts`
- Create: `src/lib/stores/runtime.ts`
- Create: `src/routes/{Home.svelte,Macro.svelte,Mobile.svelte,Notifications.svelte,Settings.svelte}`
- Create: `tools/test-dialog.html`
- Test: `src/routes/*.test.ts`
- Test: `tests/e2e/mvp.md`

**Interfaces:**
- Produces: comandos de config, detector, macro, mobile e notificações definidos pelas tasks anteriores.
- Produces: eventos Tauri `captcha://event`, `macro://state`, `mobile://state`, `notification://health` e `audio://error`.

- [ ] **Step 1: O orquestrador testa as telas com API mock**

Home mostra status sem imagem; Macro só muda após evento Rust; Mobile mostra QR/conexão sem stream incorporado; Notifications testa canais sem revelar segredos e cria link/QR ntfy no desktop sem depender do app próprio; Settings controla som, volume, captura e idioma. Cobrir teclado, labels, erros junto ao campo e reduced motion.

- [ ] **Step 2: O orquestrador escreve o roteiro E2E**

Cenário: importar pareamento, cadastrar macro com F10 e delay longo, iniciar macro, abrir diálogo de teste, receber som e notificações fake, aguardar `Paused`, digitar pelo cliente mobile, confirmar, retomar explicitamente e verificar fila/stream sob atraso. Validar oferta WebRTC, JPEG binário e reconexão sem perder o pareamento e sem fallback para o stream antigo.

- [ ] **Step 3: Executar testes JS e confirmar FAIL**

Run: `pnpm test -- Home Macro Mobile Notifications Settings`
Expected: FAIL pelas telas ausentes.

- [ ] **Step 4: Worker integra app e implementa as telas**

Conectar todos os serviços em `AppState`. UI usa eventos, nunca estado otimista. Não incluir painel de captcha, relay local, seleção de perfis, OCR ou resposta automática. Não adicionar testes.

- [ ] **Step 5: O orquestrador executa os checks completos**

Run: `pnpm check`, `pnpm test`, `pnpm build`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` e `cargo test --manifest-path src-tauri/Cargo.toml`.
Expected: todos PASS.

- [ ] **Step 6: O orquestrador verifica Windows e mobile**

Run em Windows: `cargo tauri build`; executar `tests/e2e/mvp.md` no artefato, com SendInput e VIIPER, e testar o mobile atualizado para WebRTC pareado por migração.
Expected: detector, som, pausa real, digitação, ntfy e canais fake funcionam no artefato. Se Windows ou telefone não estiver disponível, declarar exatamente o que ficou sem verificação.

- [ ] **Step 7: O orquestrador revisa os diretórios**

Run: `git status --short` nos repositórios novo e antigo.
Expected: sem logs, auth state, tokens, frames ou build outputs fora de `.gitignore`; nenhum commit/publicação sem autorização.
