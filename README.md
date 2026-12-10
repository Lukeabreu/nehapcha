# Nehapcha

App de desktop para Windows que identifica o captcha do AION 2, toca um alerta e avisa o celular pareado, o ntfy, o WhatsApp e o Telegram. Pelo celular, o usuário vê o captcha e digita a resposta. O app pausa a macro cadastrada nele antes dessa digitação e permite retomá-la depois.

Feito com Rust, Tauri 2 e Svelte 5. A detecção usa OpenCV. O WhatsApp roda num processo auxiliar em Node (`sidecars/whatsapp`).

## Desenvolvimento

Requisitos:

- Rust 1.90 ou mais novo;
- Node.js 22 e pnpm 10;
- as [dependências do Tauri 2](https://v2.tauri.app/start/prerequisites/) do seu sistema;
- OpenCV 4 ou 5 e LLVM/libclang, que o crate `opencv` usa para gerar as bindings. No macOS: `brew install opencv llvm`. No Windows, defina `OPENCV_INCLUDE_PATHS`, `OPENCV_LINK_PATHS`, `OPENCV_LINK_LIBS` e `LIBCLANG_PATH`; o job `windows` de `.github/workflows/ci.yml` mostra os valores usados no CI.

```sh
pnpm install
npm --prefix sidecars/whatsapp ci && npm --prefix sidecars/whatsapp run build
pnpm tauri dev
```

Verificações:

```sh
pnpm check && pnpm test && pnpm build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
npm --prefix sidecars/whatsapp run typecheck
```

## Releases

As versões seguem [Conventional Commits](https://www.conventionalcommits.org/) e são feitas pelo [release-please](https://github.com/googleapis/release-please):

1. cada push na `main` abre ou atualiza um pull request de release, com o `CHANGELOG.md` e a nova versão em `package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` e `src-tauri/tauri.conf.json`;
2. o merge desse pull request cria a tag `vX.Y.Z` e um rascunho de GitHub Release;
3. no mesmo workflow, o job Windows gera o sidecar, o instalador NSIS assinado para o updater e a sua assinatura (`.sig`); o job de publicação anexa o instalador, o `.sig` e o `latest.json` e publica a release.

Os secrets do repositório `TAURI_SIGNING_PRIVATE_KEY` e `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` assinam o instalador. Um `pnpm tauri:bundle` local também precisa dessas duas variáveis, porque `bundle.createUpdaterArtifacts` está ligado.

O app instalado consulta `releases/latest/download/latest.json`, avisa quando há versão nova e só instala e reinicia depois da confirmação do usuário, na tela Configurações.

## O que não foi verificado

- O uso num Windows real: captura de tela, envio de teclas, hotkey, áudio e instalação. O CI compila, testa e empacota no Windows, mas sem o jogo, sem tela e sem celular.
- O pareamento e o stream com um celular real na rede local.
- O envio real por ntfy, Telegram e WhatsApp.
- A atualização automática de ponta a ponta, que só pode ser testada a partir da segunda release.
