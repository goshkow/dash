# DASH

Быстрый игровой лаунчер для Windows на Rust и GPUI. Совмещает библиотеку и магазин из Steam, Epic Games и локальных папок в одной библиотеке. Запускайте их прямо с главной, без поиска по разным клиентам.

**[Скачать для Windows x64](https://github.com/goshkow/dash/releases/latest/download/DASH-Setup.exe)** · [Запустить без установки](https://github.com/goshkow/dash/releases/latest/download/DASH.exe) · [Все версии](https://github.com/goshkow/dash/releases)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/home-dark.jpg">
  <img src="docs/home-light.jpg" width="100%" alt="Главная DASH с последними играми">
</picture>

## Библиотека

DASH ищет установленные игры на компьютере при запуске. Разложите их по папкам, перетащите любимые наверх или добавьте локальную игру через «Добавить игру». На странице игры собраны время в игре, достижения, новости и активность друзей, когда эти данные доступны.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/library-dark.jpg">
  <img src="docs/library-light.jpg" width="100%" alt="Библиотека с папками и фильтрами">
</picture>

## Магазин

Один поиск по двум магазинам. Сравнивайте цены в валюте каждой площадки, следите за раздачами и переходите к покупке в нужном клиенте. Цена в каталоге может отличаться от персонального предложения. Итоговую сумму показывает магазин при покупке.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/offers-dark.jpg">
  <img src="docs/offers-light.jpg" width="100%" alt="Временные раздачи, скидки и новинки">
</picture>

## Загрузки

Нажмите на индикатор над профилем, чтобы открыть очередь. Установку и обновления выполняют официальные клиенты. Прогресс и управление зависят от данных и доступных команд клиента.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/tracking-dark.jpg">
  <img src="docs/tracking-light.jpg" width="100%" alt="Очередь загрузок DASH на демонстрационных данных">
</picture>

<details>
<summary>Подключение и данные</summary>

Войдите в нужные клиенты на компьютере. Видимость друзей и достижений зависит от настроек приватности. Для друзей Epic нужна отдельная интеграция Epic Account Services с зарегистрированным продуктом. В стандартной сборке она не настроена.

Настройки хранятся в `%LOCALAPPDATA%\DashLauncher`. Если публичный каталог определил страну неверно, можно задать страны раздельно в `market-<SteamID64>.json`, например `{"steam":"UA","epic":"US"}`. Это влияет только на отображение каталога.

Скриншоты сделаны в демонстрационном режиме. Цены, даты и состояние загрузок приведены для примера.

</details>

<details>
<summary>Сборка из исходников</summary>

Понадобятся Windows x64, актуальный Rust stable, Visual Studio Build Tools с C++ и Windows SDK. Запустите Developer PowerShell с доступными `fxc.exe` и `rc.exe`.

```powershell
cargo test --release --locked --features previews
cargo build --release --locked
./installer/build.ps1
```

Программа появится в `target/release/dash.exe`, установщик в `dist/DASH-Setup.exe`. GitHub Actions проверяет сборку и публикует релиз при отправке тега вида `v0.3.0`.

</details>

[Лицензия MIT](LICENSE) распространяется на код DASH. Права на изображения игр и товарные знаки принадлежат их владельцам.
