# Contrato WebRTC desktop ↔ mobile (v1)

Data: 2026-12-10. Fonte única para a Task 6 (desktop, Rust) e a Task 7 (mobile, React Native). Se o código e este documento divergirem, o documento vale; mudanças exigem acordo do orquestrador.

## 1. Papéis e transporte

- Desktop (nehapcha) é sempre o **offerer** e cria os dois DataChannels. Mobile é o **answerer**.
- O WebSocket `/mobile` continua para pairing (`pair`/`paired`), autenticação (`auth`/`ready`), erros de handshake (`error`) e sinalização (`webrtc_*`). **Nada mais trafega no WebSocket.**
- Stream e comandos trafegam somente nos DataChannels. Não há fallback de stream nem de comandos pelo WebSocket.
- `iceServers: []`. Sem STUN, TURN, SFU ou servidor LiveKit. DTLS automático.
- Desktop gera somente host candidates IPv4 (loopback apenas quando configurado para testes/loopback) e não usa mDNS. O desktop ignora, sem derrubar a sessão, candidatos remotos que não consiga usar (IPv6, `.local`, malformados).

## 2. Sinalização (WebSocket, JSON texto)

Todas as mensagens têm `"v": 1`. Campos desconhecidos são ignorados pelos dois lados.

1. Desktop → mobile, `ready` ganha o campo aditivo `"features": ["webrtc"]`. Os demais campos de `ready` não mudam.
2. Mobile → desktop: `{"type":"webrtc_ready","v":1,"caps":{"binary_dc":true}}`.
   Pode ser reenviado a qualquer momento para pedir uma conexão nova (ex.: app voltou ao foreground). O desktop fecha a PeerConnection anterior desse cliente e cria outra.
3. Desktop → mobile: `{"type":"webrtc_offer","v":1,"pc_session":7,"sdp":"...","sdp_type":"offer","ice_restart":false}`.
   - `pc_session` (u64) identifica a PeerConnection e cresce a cada PeerConnection nova do desktop.
   - ICE restart reutiliza a mesma PeerConnection: mesmo `pc_session`, `"ice_restart": true`.
4. Mobile → desktop: `{"type":"webrtc_answer","v":1,"pc_session":7,"sdp":"..."}`.
5. Nos dois sentidos: `{"type":"webrtc_ice","v":1,"pc_session":7,"candidate":{"candidate":"candidate:...","sdpMid":"0","sdpMLineIndex":0}}`.
   Fim da coleta: `"candidate": null`.
6. Desktop → mobile: `{"type":"webrtc_error","v":1,"pc_session":7,"reason":"open_timeout"}`.
   `reason` ∈ `open_timeout | failed | closed | unsupported | internal`. O mobile mostra o erro; o pareamento nunca é apagado por isso.

Mensagens com `pc_session` diferente da PeerConnection atual são descartadas em silêncio pelos dois lados. Sinalização nunca contém token, resposta de captcha ou tópico de push. Não registrar SDP completo em logs.

## 3. DataChannels

Criados pelo desktop antes de `createOffer`, negociados in-band (DCEP); o mobile os recebe em `ondatachannel`.

| label | ordered | confiabilidade | conteúdo |
|---|---|---|---|
| `control` | true | confiável (sem `maxRetransmits`/`maxPacketLifeTime`) | texto UTF-8, um objeto JSON por mensagem |
| `frames` | false | `maxRetransmits: 0` | binário: cabeçalho de 18 bytes + JPEG |

A sessão está aberta quando os **dois** canais estão `open`.

## 4. Canal `control`

Mobile → desktop: os mesmos comandos JSON do protocolo v1 de hoje, com os mesmos campos e validações (`RelayGuard`, `session_id` opcional que, se presente, deve coincidir, faixa `placed_since..=frame_id`, TTL, foco, estado do macro):
`answer`, `click`, `drag`, `focus_input`, `confirm`, `text`, `key`, `macro_toggle`, `push_register`, `push_unregister`, `push_test`, e o novo `{"type":"ping","t":<número>}`.

Desktop → mobile: `state`, `result`, `push`, `waiting`, `captcha` e o novo `{"type":"pong","t":<mesmo t>}`.

- `captcha` no `control` tem os mesmos campos do v1 **sem** `image`: `{"type":"captcha","event":"appeared","session_id":3,"frame_id":120,"profile":"daeva","width":250,"height":270,"interactive":true,"expires_at":1790000120000}`; `gone` é `{"type":"captcha","event":"gone","session_id":3,"frame_id":131,"interactive":true}`, onde `frame_id` é o último `frame_id` da sessão que terminou (nunca 0; o campo falta quando a sessão não teve frame).
- Ao receber o `gone` do `control`, o mobile limpa a sessão, mas guarda como pendente o frame exibido ou pendente cujo `frame_id` seja maior que o `frame_id` do `gone`: ele já é da sessão seguinte e é aplicado quando o `appeared` dela chegar (regra da seção 5). Sem o campo `frame_id`, o `gone` limpa tudo, como antes.
- `appeared` e `gone` vão no `control`. Frames `updated` vão só no `frames`.
- Ao abrir a sessão, o desktop envia no `control`, nesta ordem: `state` atual e o snapshot (`waiting` ou `captcha` `appeared` da sessão ativa, com `interactive` atual). Em seguida envia no `frames` o JPEG mais recente da sessão ativa, se existir. O registro do cliente para broadcasts e a leitura do snapshot acontecem na mesma seção crítica do estado de sessão (mesma regra de `register_client` hoje).

## 5. Canal `frames`

Cada mensagem binária: cabeçalho de 18 bytes **big-endian** seguido do JPEG cru. (Os campos somam 18 bytes; 18 é múltiplo de 3, então o base64 do JPEG começa exatamente no caractere 24 do base64 da mensagem inteira, o que evita decodificar e recodificar o JPEG no JS.)

| offset | tamanho | campo |
|---|---|---|
| 0 | u8 | `kind`: 1 = appeared, 2 = updated, 3 = gone |
| 1 | u8 | `flags`: 0 (reservado; o receptor ignora bits desconhecidos) |
| 2 | u16 | `width` |
| 4 | u16 | `height` |
| 6 | u32 | `frame_id` |
| 10 | u64 | `captured_unix_ms` (relógio do desktop) |
| 18 | … | JPEG (vazio quando `kind = 3`) |

- Mensagem com menos de 18 bytes, `kind` desconhecido ou `kind` 1/2 sem JPEG é descartada pelo receptor.
- `frame_id` cresce monotonicamente entre sessões durante a vida do processo desktop (o `appeared` da sessão N+1 tem `frame_id` maior que qualquer frame da sessão N). Numa `pc_session` nova o mobile zera o estado de frames.
- `kind = 3` (gone) leva no `frame_id` o último `frame_id` da sessão que terminou (nunca 0), `width`/`height` 0 e nenhum JPEG. Como `frames` não é ordenado, o mobile só limpa a imagem com um gone binário cujo `frame_id` seja maior ou igual ao `frame_id` do `appeared` atual; o `gone` do `control` sempre limpa a sessão, e com `frame_id` preserva como pendente um frame mais novo que ele (seção 4).
- Não há ponteiro do PC (`pointer`) neste protocolo: o desktop nunca o envia; o mobile mostra só o próprio marcador de toque.
- O desktop não envia frame cujo `frame_id` passe de `u32::MAX` ou cujas dimensões passem de `u16::MAX` (conta como drop).
- O mobile associa frames à sessão do último `captcha` `appeared` do `control`: exibe um frame somente com sessão ativa e `frame_id` maior ou igual ao `frame_id` do `appeared` e maior que o último exibido. Um frame que chegue antes do `appeared` fica pendente (um só) e é aplicado se cumprir a regra quando o `appeared` chegar. `gone` limpa a imagem conforme a regra do `kind = 3` acima.
- Comandos do mobile usam o `frame_id` do frame exibido e o `session_id` do `appeared`.

## 6. Fila, backpressure e tamanho

- Desktop: no máximo um frame pendente por cliente. Só envia o próximo quando `bufferedAmount` do `frames` estiver abaixo do limite (evento buffered-amount-low); antes disso o frame pendente é substituído pelo mais novo.
- Se nenhum cliente com `frames` aberto pode receber frame, o desktop não codifica JPEG (descarte antes do encode) e conta drop.
- A mensagem do `frames` precisa caber no max-message-size negociado. Se não couber, o desktop reduz a qualidade JPEG (88 → 75 → 60); se ainda não couber, descarta e conta drop.
- `control` nunca espera por `frames`.

## 7. Tempos e reconexão (desktop conduz)

- Abertura: se os dois canais não abrirem em 3 s após a oferta, o desktop envia `webrtc_error` `open_timeout`, fecha a PeerConnection e faz nova oferta com `pc_session` novo. Novas tentativas: imediata, depois 3 s, 6 s, 12 s, máximo 30 s; zera quando abrir.
- `disconnected`: espera 5 s; se continuar, faz ICE restart (mesmo `pc_session`, `ice_restart: true`). `failed`: `webrtc_error` `failed` e PeerConnection nova.
- WebSocket fechado: o desktop fecha a PeerConnection do cliente. O mobile reconecta o WS com o token salvo e reenvia `webrtc_ready`.
- Nada disso altera `paired_devices.json`. Depois de reabrir, o snapshot da seção 4 é reenviado: nenhum `gone` congelado ou imagem antiga presa.

## 8. Comandos recebidos fora do lugar

- Desktop: depois de `auth`, comandos v1 recebidos pelo WebSocket recebem `{"type":"result","status":"use_webrtc"}` e não executam nada.
- Mobile: comando sem `control` aberto falha visivelmente na UI; nunca é enviado pelo WebSocket.
- Desktop sem `features: ["webrtc"]` no `ready`: o mobile mostra que o desktop precisa ser atualizado.
