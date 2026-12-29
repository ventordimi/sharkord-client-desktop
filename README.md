# Sharkord client desktop

Русский · [English](README.en.md)

Клиент [Sharkord](https://github.com/Sharkord/sharkord) для Windows 10, 11 и Linux: все серверы в одном
окне. Rust и Tauri 3, без Electron. Версия для Android:
[sharkord-client-mobile](https://github.com/ventordimi/sharkord-client-mobile).

## Что умеет

- **Демонстрация экрана на Windows** без жёлтой рамки, со звуком выбранной программы или всего, кроме
  самого Sharkord.
- **Личные сообщения** всех серверов в одном списке. Аккаунты одного человека можно связать.
- **Горячие клавиши** поверх любых программ, в том числе push-to-talk.
- **Уведомления** в теме приложения, ответить можно прямо в карточке.
- **Шумоподавление**, которое убирает и чужие голоса (DPDFNet).
- **Вход восстанавливается сам** после перезапуска сервера. Пароль не хранится.
- **SOCKS5-прокси** у каждого сервера свой, голос тоже идёт через него.
- **Плагины** и темы Sharkord работают сразу на всех серверах.
- **Перенос** серверов и настроек на телефон и обратно: по QR-коду или зашифрованным файлом.

## Установка

Файлы лежат в [релизах](https://github.com/ventordimi/sharkord-client-desktop/releases).

- **Windows:** `Sharkord-setup-x64.exe` или `Sharkord-portable-x64.zip`, он хранит данные рядом с собой.
- **Arch Linux:** `sudo pacman -U sharkord-client-bin-*.pkg.tar.zst`
- **Другой Linux:** распаковать `Sharkord-linux-portable-x64.tar.gz` и один раз запустить `./get-chromium.sh`.

## Сборка

GitHub Actions собирает каждый коммит в `main`, тег `v*` публикует релиз. Вручную на Ubuntu 24.04 с Rust
и Node 22, нужные пакеты перечислены в `.github/workflows/build.yml`:

```bash
(cd ui && npm ci)
scripts/package.sh          # Windows
scripts/package-linux.sh    # Linux
```

Тесты: `npm --prefix ui test`, затем `cargo test --workspace`.

## Лицензия

[MIT](LICENSE). Что взято из Sharkord, написано в [ui/vendor/README.md](ui/vendor/README.md).
