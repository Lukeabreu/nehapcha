# Nehapcha — design aprovado para revisão do MVP

Data: 2026-12-09

## 1. Produto

O **nehapcha** é um addon Windows simples para o captcha do AION 2. Ele:

1. Identifica o captcha do AION 2.
2. Emite um som.
3. Notifica o app próprio já pareado, WhatsApp e Telegram.
4. No app próprio, mostra o captcha e permite ao usuário digitá-lo.
5. Pausa o macro cadastrado no próprio nehapcha antes da digitação mobile e permite retomá-lo depois.

O projeto será totalmente novo, em **Rust + Tauri 2 + Svelte 5**, no repositório local `../nehapcha`. O `neha-captcha` atual é apenas referência de comportamento. Não haverá Graphify no projeto antigo.

## 2. Escopo deliberadamente simples

- Um único detector embutido para o captcha do AION 2.
- Nenhum catálogo de perfis, seleção de perfil ou editor de detector.
- Um macro cadastrado por vez no nehapcha, com hotkey configurável, por exemplo F10.
- O nehapcha é dono desse macro; portanto conhece seu estado e pode confirmar a pausa.
- O usuário sempre lê e responde o captcha; não há OCR nem resposta automática.
- Não há painel desktop com print/stream, página interativa local ou “Go to window”.
- O mobile atual continua funcionando e continua sendo a interface para ver e responder pelo telefone.
- WhatsApp e Telegram enviam alertas, não respostas nem imagens por padrão.

## 3. Limites e riscos

- Não prometer indetectabilidade de HID ou macro.
- Não desenvolver driver de kernel próprio no MVP.
- Não copiar código GPL do `abidr/open-ghub`; usar apenas referência visual e arquitetural.
- Não copiar marcas, fontes comerciais ou assets da Logitech.
- Não publicar repositório ou releases sem pedido explícito.
- O mobile existente será atualizado para WebRTC no mesmo projeto; não é necessário manter compatibilidade de stream com o app antigo.
- Um macro externo controlado apenas por F10 não tem pausa confirmável. O fluxo seguro de digitação usa o macro interno do nehapcha, não G HUB/iCUE.

## 4. Arquitetura

```text
nehapcha/
  src/                       # Svelte 5
  src-tauri/src/
    capture/                 # captura Windows
    detection/               # detector fixo AION 2
    captcha/                 # sessão e eventos
    macro_engine/            # macro único e pausa real
    input/                   # SendInput e VIIPER/HID
    mobile/                  # protocolo v1 e stream
    notifications/           # ntfy, Telegram e hub
    audio/                   # som e volume
    config/                  # configuração e migração
  sidecars/whatsapp/         # Baileys em Node
  assets/
  tests/                     # escritos pelo orquestrador
  docs/
```

O núcleo Rust é o único dono dos estados. O frontend Svelte apenas reflete eventos e envia comandos; não controla input diretamente e nunca recebe segredos depois de salvos.

## 5. Detecção fixa do AION 2

O detector usa internamente o anchor Daeva atual, com os valores já validados:

- Threshold `0.85`.
- Geometria interna `dialog = [-45,-4,250,270]`, `input = [55,149]` e `confirm = [80,244]`.
- Escalas 0.5–2.5, blur sigma 1.2 e matching normalizado.
- Dois hits consecutivos para `Appeared`; três misses para `Gone`.
- Captura por tela ou janela, sem configuração de “perfis”.

Esses valores são detalhes internos do detector, não uma funcionalidade exposta ao usuário. A UI mostra somente se o monitoramento está ativo, se o captcha está presente e eventuais erros de captura.

### Pesquisa de memória/protocolo

Nenhum endereço, offset, ponteiro ou RVA de captcha foi encontrado. Existem os buffs `170001` (`Verified Daeva`) e `170002` (`Unverified Daeva`) em `neha-core/data/buffs.json:1189-1190`, mas ainda não está provado que correspondam ao diálogo aberto. Não entram no MVP.

WinDivert/Npcap ficam para uma fase posterior. Nesse modo futuro, monitor desligado exigirá somente alerta e pausa, sem monitoramento visual ou imagem mobile. Primeiro o MVP aprimora o detector visual e o fluxo já comprovados.

## 6. Macro interno e HID

### 6.1 Macro cadastrado

O usuário cadastra uma sequência simples de teclas, botões de mouse, movimento, delays e repetição. Define uma hotkey, como F10, para iniciar/pausar. Pode limitar a execução a uma janela em foreground.

Não há biblioteca de perfis, gravação automática, scripting ou editor avançado no MVP.

### 6.2 Pausa real

```text
Stopped -> Running -> PausePending -> Paused -> Running
                    \-> Faulted
```

Uma única tarefa Tokio possui fila, timers e scheduler. Cada execução tem uma geração monotônica; comandos antigos são descartados antes de emitir input.

Ao aparecer o captcha ou abrir o teclado mobile:

1. Novas ações do macro são bloqueadas.
2. Delays são cancelados e o trabalho atual para em ponto seguro.
3. A fila é drenada.
4. Todas as teclas e botões rastreados são liberados.
5. Só então o núcleo publica `Paused` e confirma ao mobile.
6. A digitação mobile é aceita com macro `Stopped` ou depois da confirmação `Paused`, sempre com sessão e frame válidos.
7. Retomar exige ação explícita; nunca é automático.

`Faulted` bloqueia macro e digitação quando não é possível confirmar a neutralização.

### 6.3 Backends

Uma trait `InputBackend` separa o motor do transporte:

- **SendInput via windows-rs:** modo sem driver, sujeito a UIPI e bloqueio pelo alvo.
- **VIIPER 0.9 + usbip-win2:** modo HID virtual já validado para digitação no ambiente atual.
- HIDMaestro e RP2040/TinyUSB são experimentos futuros, não dependências do MVP.

O hotkey F10 controla o macro interno pelo núcleo; o backend HID é usado para as ações do macro e para a digitação mobile. Enviar F10 a outro programa não substitui esse controle.

## 7. Mobile e stream

### Compatibilidade obrigatória

O desktop implementa o protocolo v1 atual:

- QR `neha-captcha-pair`, endpoint `/mobile` e pairing por token.
- Handshake `pair`/`auth` e respostas `paired`/`ready`.
- Eventos `captcha` `appeared`, `updated` e `gone`.
- O WebSocket v1 atual serve como referência para pairing e sinalização; o stream migrará para JPEG binário em WebRTC DataChannel.
- Digitação, clique, confirmação e macro toggle com as proteções atuais.
- `push_register`, `push_unregister`, `push_test` e ntfy.
- `macro_toggle` funciona pelo mobile a qualquer momento, inclusive sem captcha ativo e com interação desligada.
- Cópia compatível de `paired_devices.json`, preservando aparelhos pareados.

### Melhoria de latência sem trocar protocolo

- No máximo um frame pendente por telefone.
- Frames antigos descartados antes de codificar; controles nunca descartados.
- Captura e JPEG fora da fila de comandos.
- Sem comparação pixel a pixel para dedup; usar hash ou mudança de captura.
- Métricas internas de idade do frame e fila.
- Qualidade adaptativa sob congestão.

Metas de LAN: 15 fps estáveis, idade p95 até 250 ms e p99 até 400 ms. São metas a medir no Windows, não resultados existentes.

### Nova transporte WebRTC

O usuário escolheu adotar uma transporte melhor, não apenas otimizar WebSocket. O nehapcha terá WebRTC ponto a ponto, sem SFU e sem internet obrigatória:

- Crate Rust `webrtc` no desktop, encapsulada atrás de `PeerTransport` e com versão exata fixada.
- `@livekit/react-native-webrtc` como biblioteca WebRTC no mobile existente, que será atualizado neste MVP; nenhum servidor LiveKit.
- Sinalização SDP/ICE sobre o WebSocket v1 já autenticado, com `features: ["webrtc"]` aditivo no `ready`.
- Canal `control` confiável e ordenado para digitação, cliques, macro e resultados.
- Canal `frames` binário, não ordenado e com `maxRetransmits=0`, para JPEG cru com cabeçalho de 18 bytes.
- ICE host candidates por IP literal em LAN, DTLS automático, sem STUN/TURN.
- Um frame pendente, `bufferedAmount` e descarte antes do encode; controle nunca bloqueado por imagem.
- Abertura falhando após 3 s informa erro e tenta novamente sem desparear; desconexão espera 5 s antes de ICE restart. Não haverá fallback de stream para o app antigo.

JPEG em DataChannel foi escolhido em vez de track H264/VP8 para reduzir buffers e preservar texto. O primeiro teste será loopback desktop; a ponte binária do React Native e o firewall UDP do Windows exigem validação posterior. gRPC continua fora.

## 8. Notificações

Um `CaptchaEvent` alimenta som, ntfy, WhatsApp e Telegram:

```text
CaptchaEvent {
  kind: appeared | gone | test
  session_id
  host_name
  occurred_at_ms
  expires_at_ms
}
```

- Um alerta `appeared` por sessão.
- Não enviar eventos expirados.
- Um canal lento ou quebrado não bloqueia os demais.
- Não incluir resposta nem imagem do captcha.
- Logs nunca contêm tokens, respostas ou URLs com segredos.

### Canais

- **App próprio/ntfy:** comportamento atual preservado. O desktop também permite criar e administrar canais ntfy sem depender do nosso mobile: gera tópico privado `neha-<32 hex>`, mostra link `ntfy://<servidor>/<tópico>` e QR para assinar em qualquer dispositivo. HTTP adiciona `?secure=false`. O usuário pode copiar, abrir, rotacionar e testar o canal; o teste não confirma automaticamente que alguém assinou. Canais independentes ficam em `notification_channels.json`, com tópicos mascarados na UI e fora dos logs. Pareamentos e tópicos existentes continuam funcionando.
- **Telegram:** Bot API diretamente no Rust; respeitar `retry_after` em 429.
- **WhatsApp:** Baileys oficial em sidecar Node empacotado pelo Tauri; QR/pairing, reconexão e armazenamento privado. É não oficial, pode quebrar e pode causar bloqueio da conta; nunca será o único canal.

## 9. Som

- Alerta próprio incluído no app.
- Escolher outro arquivo de som.
- Volume de 0 a 100.
- Testar e parar.
- Repetição configurável; padrão atual de 10 s e `0` para tocar uma vez.
- WAV obrigatório; MP3/OGG somente se o backend escolhido suportar.

## 10. UI/UX

Direção: **Minimalism & Swiss Style**, dark, densa e atualizada por eventos. Não usar 3D. Referência visual: `abidr/open-ghub`, sem copiar código ou identidade G HUB.

- Fundo grafite `#0F1115`, cards `#171B22`, texto `#F3F6FA`.
- Acento violeta `#7C3AED` e foco ciano `#67E8F9`.
- Inter local, ícones SVG próprios/de biblioteca aberta, sem emoji como ícone.
- `pt-BR` e `en` desde o início, seguindo Windows com fallback `pt-BR`.
- Contraste 4.5:1, foco 3:1, teclado, labels, reduced motion e alvos mínimos 24×24 CSS px.

### Telas

1. **Início:** monitoramento, captcha presente, macro e conexões; nenhuma imagem do captcha.
2. **Macro:** sequência cadastrada, hotkey e estado real.
3. **Mobile:** QR, aparelhos e conexão; sem incorporar o stream no desktop.
4. **Notificações:** app/ntfy, WhatsApp, Telegram, teste e saúde. A área ntfy cria canais no desktop e mostra link/QR de assinatura, sem exigir o app próprio.
5. **Configurações:** som, volume, captura, idioma, privacidade e logs.

## 11. Configuração e migração

- Configuração não secreta em `%APPDATA%\Nehapcha`; logs/cache em `%LOCALAPPDATA%\Nehapcha`.
- Importar do app atual apenas configurações ainda aplicáveis, som escolhido e `paired_devices.json`.
- Não importar catálogo de perfis: o detector AION 2 já é embutido.
- Origem instalada atual: `%LOCALAPPDATA%\Programs\Neha Captcha`; portable: ao lado do exe.
- Nunca escrever na origem nem compartilhar `paired_devices.json` ao vivo.
- Não desinstalar nem encerrar o app antigo automaticamente; impedir operação simultânea com aviso.
- Tokens em Windows Credential Manager/DPAPI, nunca devolvidos ao frontend.
- Sem telemetria.

## 12. Entrega e verificação

O MVP entrega detector fixo, som, mobile atualizado para WebRTC, macro interno com pausa real, SendInput/VIIPER, ntfy, WhatsApp, Telegram e as cinco telas. WebSocket permanece para pairing e sinalização; não há fallback de stream para o app antigo. Melhorias avançadas ficam para depois.

Workers não escrevem testes. O orquestrador escreve e executa testes para:

- Detector fixo, escalas, dois hits e três misses.
- Pausa, cancelamento, geração antiga, teclas liberadas e `Faulted`.
- Digitação mobile bloqueada até `Paused`.
- Compatibilidade v1 e preservação dos pareamentos.
- Um frame pendente, drop do mais antigo e controles preservados.
- Debounce, TTL, isolamento de falhas e sanitização das notificações.
- Som, volume, i18n, teclado, contraste e acessibilidade.
- Build e cenário ponta a ponta no executável Windows, usando diálogo de teste e cliente mobile, não o jogo.

Se Windows não estiver disponível, essa parte ficará explicitamente não verificada; sucesso no macOS não será apresentado como validação do addon Windows.
