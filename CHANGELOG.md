# Changelog

## [0.2.0](https://github.com/Lukeabreu/nehapcha/compare/v0.1.0...v0.2.0) (2026-12-10)


### Features

* **capture:** capture the primary monitor and let Settings pick one ([7ab34d0](https://github.com/Lukeabreu/nehapcha/commit/7ab34d00cb0996b873592643f97c4cc5fe3bdb48))
* **input:** let Settings choose SendInput or VIIPER ([733b4b7](https://github.com/Lukeabreu/nehapcha/commit/733b4b75ab2763fc1b7d4c8def6fcaa744004f68))
* **mobile:** send the ended session's last frame_id with the control gone ([9915200](https://github.com/Lukeabreu/nehapcha/commit/9915200b9bd3183a4f9c9a5ec5ab4b4da6950e45))
* **ui:** explain next to Repeat that a looping macro needs a delay ([606c5ae](https://github.com/Lukeabreu/nehapcha/commit/606c5ae32fe6d5b2b016e9b3764c06d1caf9c186))


### Bug Fixes

* **audio:** keep a ringing alert when sound settings change ([d551b67](https://github.com/Lukeabreu/nehapcha/commit/d551b672ff464872db305797704e9c4efcb4c718))
* **captcha:** count ids with fetch_add, which every toolchain accepts ([27a3c56](https://github.com/Lukeabreu/nehapcha/commit/27a3c563b6bd63cf5e292c1ffff4b9b36667680e))
* **captcha:** keep session and frame ids unique across detector restarts ([d870bac](https://github.com/Lukeabreu/nehapcha/commit/d870bacf7be56322d9ac89a103d6618b78df2726))
* **config:** write config atomically with a unique, synced temp file ([78b96b6](https://github.com/Lukeabreu/nehapcha/commit/78b96b6b781c31a47aad0f2cd43824142af79dea))
* **macro:** leave Faulted when stopping confirms the input was released ([0d19860](https://github.com/Lukeabreu/nehapcha/commit/0d19860294ff20ecc913b46bca9558b787afceec))
* **macro:** own the macro in AppState so it works without the mobile server ([3596ae3](https://github.com/Lukeabreu/nehapcha/commit/3596ae3555e51a0f03bfa89940e3e6524e28b806))
* **mobile:** click the dialog in screen coordinates and use its controls ([56f9eff](https://github.com/Lukeabreu/nehapcha/commit/56f9eff91a7bc6fc234fdc9fbf19f614e17f6c6c))
* **mobile:** drop the longest-paired device at the 64-device limit ([62f2015](https://github.com/Lukeabreu/nehapcha/commit/62f20153c76561d3a6421b3081f1f3d58c223544))

## 0.1.0 (2026-12-10)


### Features

* initial Nehapcha MVP ([315d9f4](https://github.com/Lukeabreu/nehapcha/commit/315d9f4dae5a88f03804bbc50d838a32c12252d3))


### Bug Fixes

* ignore flat windows when matching the anchor ([42ca6b7](https://github.com/Lukeabreu/nehapcha/commit/42ca6b7fd85f9221eba39348b33816bfb94d9391))
* keep WAV files byte-exact on Windows checkouts ([2c7869a](https://github.com/Lukeabreu/nehapcha/commit/2c7869a0cbab18772945d1c45fcf4ee1a50b9b23))
* satisfy clippy in the Windows capture module ([68b962c](https://github.com/Lukeabreu/nehapcha/commit/68b962cecf0e030bce22cf71176d8b95bb18149a))
