# Roteiro manual de ponta a ponta: MVP

Este roteiro valida o Nehapcha num Windows real com um celular real. Os testes automáticos rodam no macOS e no CI do Windows, mas nenhum deles captura a tela, envia input, toca som num alto-falante ou conversa com um celular. Só este roteiro cobre isso.

Anote o resultado de cada passo na tabela do fim: **OK**, **Falhou** (com o que aconteceu) ou **Não testado** (com o motivo).

## Preparação

### Equipamento

- Um PC com Windows 10 ou 11 x64, com som, num monitor que o detector vai observar.
- Um celular Android ou iOS na **mesma rede local** do PC.
- O checkout deste repositório no PC, para abrir `tools/test-dialog.html`. A página carrega `../assets/daeva-anchor.png`, então as pastas `tools/` e `assets/` precisam estar lado a lado.
- O Bloco de Notas, para ver as teclas que a macro envia.

### Builds

- **Desktop:** o instalador `Nehapcha_X.Y.Z_x64-setup.exe` da última Release (ou o artefato `nehapcha-windows-x64` de um run do CI). Anote a versão.
- **Celular:** uma build do app mobile com WebRTC (repositório `neha-captcha-mobile`, branch `feat/webrtc`). Android: `assembleDebug`. iOS: build de desenvolvimento pelo Xcode.

### Antes de começar

- Feche o app antigo (Neha Captcha), se estiver aberto. Ele usa a mesma porta do pareamento.
- Para testar a migração do pareamento (passo 2), o app antigo precisa estar instalado em `%LOCALAPPDATA%\Programs\Neha Captcha` e já pareado com o celular, e o Nehapcha nunca pode ter rodado nesse usuário (`%APPDATA%\Nehapcha\config.toml` não existe).
- Não use contas, números ou tokens que você não aceite expor a um teste. O WhatsApp é opcional (passo 9).

## 1. Instalação e primeira abertura

1. Rode o instalador. O SmartScreen pode avisar, porque o instalador não tem assinatura Authenticode.
2. Abra o Nehapcha.

Esperado:

- O app abre sem erro de DLL ausente (`opencv_world510.dll`, `MSVCP140.dll`, `MF.dll`).
- O Firewall do Windows pergunta sobre acesso à rede. **Permita em rede privada.** Sem isso, o celular não conecta (TCP do pareamento e UDP do WebRTC).
- `%APPDATA%\Nehapcha` contém `config.toml`, `macro.json` (depois de salvar uma macro), `paired_devices.json`, `notification_channels.json` e `sounds\alert.wav`.
- A tela Início mostra "Monitoramento: Inativo". A tela Configurações mostra a versão instalada.

## 2. Pareamento

### 2a. Migração do app antigo (só se a preparação permitir)

1. Abra o app no celular, que já estava pareado com o app antigo.

Esperado: o celular conecta sem pedir um novo QR. A tela Mobile do desktop lista o aparelho e mostra "Autenticados: 1" e "WebRTC abertos: 1".

### 2b. Pareamento novo

1. Na tela Mobile, clique em "Mostrar QR" e leia o QR com o app do celular.

Esperado:

- O aparelho aparece na lista de Aparelhos.
- "WebRTC abertos" vai a 1 em poucos segundos. O limite de abertura é 3 s; anote o tempo real.
- O QR expira no horário mostrado. "Gerar novo QR" gera outro.

## 3. Macro

1. Na tela Macro, cadastre:
   - hotkey **F10** (clique em "Gravar hotkey" e pressione F10);
   - ações: tecla `A` pressionar, tecla `A` soltar, atraso de **30000 ms**;
   - repetição "Em loop";
   - janela alvo: o título do Bloco de Notas, por exemplo `Sem título - Bloco de Notas`.
2. Salve. Abra o Bloco de Notas.
3. Clique em "Iniciar".

Esperado:

- O estado muda para "Em execução" só depois que o app confirma. O botão fica ocupado enquanto espera.
- Um `a` aparece no Bloco de Notas a cada ~30 s.
- F10 alterna a macro mesmo com outra janela em foco. Atenção: enquanto o Nehapcha está aberto, F10 não chega aos outros programas, o jogo incluído.
- Pelo celular, o botão de macro alterna o estado mesmo sem captcha na tela e com a digitação pelo celular desligada.

## 4. Captcha de teste, som e pausa

1. Na tela Configurações, deixe o som ligado com volume audível. Em Captura, use "Tela" (monitor principal). Salve.
2. Na tela Início, clique em "Iniciar monitoramento".
3. Abra `tools/test-dialog.html` num navegador no monitor principal, com zoom em 100%.
4. Com a macro "Em execução", pressione Alt+D na página para mostrar o diálogo.

Esperado:

- Em até ~1 s, a Início mostra "Captcha: Na tela". A tela não mostra a imagem do captcha.
- O som toca e repete no intervalo configurado.
- A macro passa por "Pausando…" e fica "Pausado". **Nenhum `a` novo aparece no Bloco de Notas** depois disso, nem quando o atraso de 30 s venceria.
- Nenhuma tecla fica presa (teste Shift/Ctrl no Bloco de Notas).
- O celular recebe o alerta e mostra a imagem do diálogo.
- A macro **não volta sozinha** em nenhum momento deste roteiro.

## 5. Resposta pelo celular

1. Na tela Mobile do desktop, ligue "Permitir digitação pelo celular".
2. No celular, digite uma resposta qualquer e confirme.

Esperado:

- A caixa só fica marcada depois que o app confirma.
- O texto aparece no campo do diálogo de teste, e o OK é acionado. A página mostra "Confirmado com N caractere(s)." e esconde o diálogo.
- O desktop registra o fim do captcha ("Captcha: Ausente"), o som para e o celular sai da tela do captcha.
- Com a macro "Em execução" (inicie-a de novo e tente digitar pelo celular sem captcha, ou durante um novo captcha antes da pausa terminar), a digitação é recusada.

## 6. Retomada explícita

1. Clique em "Retomar" na tela Macro, ou pressione F10, ou use o botão de macro do celular.

Esperado: a macro volta a "Em execução", e os `a` voltam a aparecer no Bloco de Notas.

## 7. Rede ruim, reconexão e ausência de fallback

1. **Atraso:** com o diálogo visível, afaste o celular do roteador ou aplique atraso e perda de pacotes UDP no PC (por exemplo, com uma ferramenta como o clumsy).
   - Esperado: a imagem no celular pode congelar ou pular quadros, mas sempre mostra o quadro mais recente. Os comandos (digitação, macro) chegam em ordem ou falham de forma visível. A digitação nunca acontece com a macro "Em execução".
2. **Reconexão:** desligue e religue o Wi-Fi do celular. Depois, feche e reabra o Nehapcha.
   - Esperado: o celular reconecta sozinho nos dois casos, **sem novo pareamento**. Com um captcha ativo, a imagem volta em seguida.
3. **Sem fallback:** bloqueie o UDP do Nehapcha no Firewall do Windows (regra de saída e entrada para o `nehapcha.exe`, só UDP) e reconecte o celular.
   - Esperado: o celular mostra um erro de WebRTC e nenhuma imagem. O app **não** volta ao stream antigo pelo WebSocket. O pareamento continua válido. Remova a regra no fim.
4. **App antigo:** se houver uma build antiga do app mobile, sem WebRTC, conecte-a.
   - Esperado: ela não recebe stream e indica que precisa ser atualizada.
5. **Sessões seguidas:** mostre e esconda o diálogo de teste várias vezes seguidas, com poucos segundos entre elas.
   - Esperado: cada novo captcha aparece no celular. Ponto conhecido em aberto: se a primeira imagem da sessão nova chegar antes do fim da anterior, o celular pode ficar em "Waiting for the picture…" até o próximo quadro. Anote se acontecer.

## 8. Notificações ntfy e Telegram

1. **Celulares (ntfy):** com o celular pareado e alertas remotos ligados, clique em "Testar" na seção de celulares.
   - Esperado: o celular recebe a notificação. O tópico aparece mascarado na tela.
2. **Canal ntfy do desktop:** crie um canal, clique em "Mostrar QR" e assine o canal com o app oficial do ntfy no celular. Clique em "Testar".
   - Esperado: a notificação chega ao app do ntfy. "Copiar link" copia um link `ntfy://…`. Depois de "Girar tópico", a assinatura antiga deixa de receber alertas, e o QR antigo some.
3. **Telegram** (opcional, com um bot de teste): salve o token, clique em "Verificar", informe o chat ID e clique em "Testar".
   - Esperado: a mensagem chega. A tela só mostra "salvo", nunca o token. O token não aparece em `%APPDATA%\Nehapcha`; ele fica no Gerenciador de Credenciais do Windows.
4. Mostre o diálogo de teste com todos os canais ligados.
   - Esperado: cada canal recebe **um** alerta por captcha, só com texto (sem imagem e sem resposta). Um canal quebrado (por exemplo, um token do Telegram inválido) aparece como "Com erro" e não atrasa os outros.

## 9. WhatsApp (opcional)

A integração não é oficial e pode levar ao bloqueio da conta. Só faça este passo com um número que você aceite arriscar.

1. Clique em "Parear por QR" e leia o QR com o WhatsApp.
2. Informe um destinatário, salve e clique em "Testar".

Esperado: o estado vai a "Funcionando", e a mensagem chega. "Sair" desconecta, e o estado de autenticação fica só em `%APPDATA%\Nehapcha\whatsapp-auth`.

## 10. Revogação

1. Na tela Mobile, clique em "Revogar" no aparelho.

Esperado: o celular desconecta e precisa de um novo QR. Ponto conhecido em aberto: um comando que o celular já tinha enviado antes da revogação ainda pode ser executado.

## 11. Atualização automática

Só é possível quando existe uma Release mais nova que a instalada.

1. Com a versão anterior instalada, abra o app.
   - Esperado: um aviso discreto informa a nova versão, com o botão "Ver atualização".
2. Em Configurações, clique em "Instalar e reiniciar…" e confirme.
   - Esperado: o app pede confirmação antes, baixa com progresso, fecha, instala e abre de novo na versão nova. As configurações, a macro e o pareamento continuam lá.

## 12. Encerramento

1. Pare a macro e o monitoramento. Feche o app.

Esperado:

- O processo `nehapcha.exe` e o `whatsapp-sidecar.exe` terminam.
- Nenhuma tecla fica presa.
- Não há arquivos de log com tokens, respostas, tópicos ou imagens em `%APPDATA%\Nehapcha`.

## Resultados

| Passo | Resultado | Observações |
|---|---|---|
| 1. Instalação e primeira abertura | | |
| 2a. Migração do pareamento | | |
| 2b. Pareamento novo (tempo de abertura do WebRTC) | | |
| 3. Macro, F10 e botão do celular | | |
| 4. Captcha de teste, som e pausa | | |
| 5. Resposta pelo celular | | |
| 6. Retomada explícita | | |
| 7.1 Atraso | | |
| 7.2 Reconexão | | |
| 7.3 Sem fallback | | |
| 7.4 App antigo | | |
| 7.5 Sessões seguidas | | |
| 8. ntfy e Telegram | | |
| 9. WhatsApp | | |
| 10. Revogação | | |
| 11. Atualização automática | | |
| 12. Encerramento | | |

Versão do desktop: ______ · Windows: ______ · Celular e sistema: ______ · Data: ______
