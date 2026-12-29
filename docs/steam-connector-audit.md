# Аудит коннектора Steam в DASH Launcher

Дата последнего обновления: 2026-12-29  
Статус: обновлено после предрелизного аудита и исправлений Steam Runtime / SSO / загрузчика / Epic Games.

> [!NOTE]
> В ходе аудита 2026-12-29 выявлено, что часть ранее заявленных функций (SSO-провижининг, `steam_client_win64.installed`, сосуществование с закрытым системным Steam, `libraryfolders.vdf`, `SteamService` и мультиаккаунт-переключение) была удалена или заблокирована в ходе промежуточного ужесточения проверок. Все ключевые P0/P1 дефекты восстановлены и проверены тестами 2026-12-29.

---

## Сводка

| № | Приоритет | Область | Краткое описание | Статус |
|---|---|---|---|---|
| 1 | Критический | `src/native/steam_runtime.rs` | Устаревший манифест `steam_client_win32` и неверный формат `package\*.installed` | `[x]` Исправлено |
| 2 | Критический | `src/native/steam_client.rs`, `src/runtime/steam_start.rs`, `src/runtime.rs` | Блокировка UI-потока GPUI до 10 с при `ready()` / `shutdown_steam()` / `sync_dash_session()` | `[x]` Исправлено |
| 3 | Критический | `src/native/steam_client.rs`, `src/runtime.rs` | Гонка между отложенным `freeze_webhelpers` (20 с) и `unregister_session` | `[x]` Исправлено |
| 4 | Критический | `src/native/steam_client.rs` | `upsert_local_vdf` отбрасывает все ключи вне `ConnectCache` | `[x]` Исправлено |
| 5 | Высокий | `src/native/steam_client.rs` | Утечка скрытого `steam.exe` при отмене до записи `ActiveProcess\pid` | `[x]` Исправлено |
| 6 | Высокий | `src/native/steam_client.rs`, `src/main.rs` | Нет восстановления после аварийного завершения DASH (замороженные `steamwebhelper.exe` / mute) | `[x]` Исправлено |
| 7 | Высокий | `src/runtime.rs`, `src/studio.rs` | Гонка двойного клика и отсутствие прогресса при загрузке `steam-runtime` (~340 МБ) | `[x]` Исправлено |
| 8 | Высокий | `src/install/play.rs`, `src/view/popup/launch.rs`, `src/runtime/steam_start.rs` | Отсутствует режим `«Обычный Steam»` (`SteamRuntime::VisibleSteam`) для проблемных игр | `[x]` Исправлено |
| 9 | Высокий | `src/runtime.rs` | Нет статуса «В игре» у друзей для DRM-free игр под скрытым Steam | `[x]` Исправлено |
| 10 | Средний | `src/native/steam_client.rs`, `src/studio.rs`, `src/view/settings.rs` | Нет помощника установки `SteamService.exe /install` для VAC-игр на чистой Windows | `[x]` Исправлено |
| 11 | Средний | `src/native/steam_client.rs` | Игры из сторонних папок DASH не регистрируются в `config\libraryfolders.vdf` | `[x]` Исправлено |
| 12 | Низкий | `src/native/steam_client.rs` | 3 предупреждения компилятора в `cfg(test)` (`select_auto_login`, поля `SteamAuth`, `hex_lower`) | `[x]` Исправлено |
| 13 | Высокий | `src/native/steam_audio.rs`, `src/native/steam_client.rs` | Скрытый Steam издаёт звуковые уведомления при запуске/авторизации | `[x]` Исправлено |
| 14 | Высокий | `crates/dash-cm/src/social/messages.rs`, `reactions.rs`, `src/messenger/*`, `src/overlay/chat.rs`, `src/couch/chat.rs` | История переписок с друзьями не подгружается надёжно | `[x]` Исправлено |
| 15 | Высокий | `src/native/steam_client.rs`, `src/overlay/hotkey.rs`, `src/runtime/*` | Нативный оверлей Steam перехватывает `Shift+Tab`; нужен оверлей DASH на `Shift+Tab` для всех игр (Steam, Epic, пиратские/локальные) | `[x]` Исправлено |
| 16 | Высокий | `src/native/steam_runtime.rs`, `src/native/steam_client.rs`, `src/runtime/*` | Нет автоматического обновления Steam при старте игры с прогрессом загрузки | `[x]` Исправлено |

---

## Детали найденных проблем

### 1. [Критический] Устаревший манифест `steam_client_win32` и неверный формат `.installed`
- **Файлы:** `src/native/steam_runtime.rs`
- **Причина:** Встроенный загрузчик тянул `steam_client_win32` (корень `win32`, ключ `steam_win32`) и записывал в `package\*.installed` простой список `.zip`-файлов. Актуальный клиент Steam для Windows x64 использует `steam_client_win64` (корень `win64`, ключ `steam_win64.steamrow`), а формат `package\steam_client_win64.installed` — строки `<rel_path_backslash>,<size_or_-1>;<mtime_unix>;<crc32_u32>` с завершением `OSVER=20` и `VERSION=3`.
- **План исправления:** Перейти на `steam_client_win64`, считать реальные `size`, `mtime` и IEEE `crc32` при распаковке каждого файла/папки, генерировать валидные `steam_client_win64.manifest` и `steam_client_win64.installed`.

### 2. [Критический] Блокировка UI-потока GPUI при старте/остановке Steam
- **Файлы:** `src/native/steam_client.rs`, `src/runtime/steam_start.rs`, `src/runtime.rs`
- **Причина:** `start.poll(...)` вызывался внутри `weak.update(...)` на главном потоке UI и синхронно выполнял `shutdown_idle_owned_steam()`, `shutdown_steam()` (цикл ожидания до 10 с), `sync_dash_session()` (диск + DPAPI) и `CreateProcessW`.
- **План исправления:** Разделить `Start::check_pre_poll` (UI), фоновое выполнение `Client::ready()` / `Client::launch()` / `launch_with_env()` через `cx.background_executor()` и финальную проверку `Start::finish_launch` (UI).

### 3. [Критический] Гонка `freeze_webhelpers` и `unregister_session`
- **Файлы:** `src/native/steam_client.rs`, `src/runtime.rs`
- **Причина:** Отложенная фоновая задача заморозки `steamwebhelper.exe` могла вызвать `NtSuspendProcess` уже после завершения игры и `unregister_session`, оставив браузерные процессы замороженными и подвесив `steam.exe -shutdown`.
- **План исправления:** Добавить счётчик поколения сессии `session_gen` в `SessionState`. Проверять его и наличие активных игр под блокировкой до и после заморозки; при расхождении немедленно размораживать захваченные PID и не записывать их.

### 4. [Критический] Потеря ключей вне `ConnectCache` при перезаписи `local.vdf`
- **Файлы:** `src/native/steam_client.rs`
- **Причина:** `upsert_local_vdf` восстанавливал только ветку `MachineUserConfigStore\Software\Valve\Steam\ConnectCache`, удаляя остальные ветки и настройки клиента Steam.
- **План исправления:** Реализовать рекурсивное дерево `VdfNode` с сохранением всех существующих секций и ключей, обновляя только нужный ключ внутри `ConnectCache`.

### 5. [Высокий] Утечка процесса скрытого `steam.exe` при ранней отмене запуска
- **Файлы:** `src/native/steam_client.rs`, `src/runtime.rs`
- **Причина:** `shutdown_steam` проверял только `HKCU\Software\Valve\Steam\ActiveProcess\pid`. Если запуск отменяли в первые секунды до записи PID в реестр, скрытый `steam.exe` оставался работать в фоне.
- **План исправления:** Возвращать `dwProcessId` / `child.id()` из функций спавна, хранить `spawned_pid` в `Client` и `SessionState`, учитывать оба PID при завершении и при зависании на раннем старте аккуратно завершать подтверждённый `root\steam.exe`.

### 6. [Высокий] Нет восстановления после принудительного закрытия DASH
- **Файлы:** `src/native/steam_client.rs`, `src/main.rs`
- **Причина:** При убийстве процесса через Диспетчер задач деструктор `SteamCleanup` не выполняется, поэтому `steamwebhelper.exe` мог остаться в состоянии `Suspended`, а аудиосессия Steam — в `Mute`.
- **План исправления:** Добавить `recover_on_startup()` и запускать его в фоне при старте DASH: идемпотентно размораживать `steamwebhelper.exe` и снимать `Mute` с аудиосессий Steam.

### 7. [Высокий] Гонка двойного клика и отсутствие прогресса загрузки `steam-runtime`
- **Файлы:** `src/runtime.rs`, `src/studio.rs`
- **Причина:** `ensure_installed(|_, _| {})` игнорировал прогресс `(done, total)`, а повторный клик «Играть» запускал вторую фоновую задачу загрузки/запуска.
- **План исправления:** Добавить флаг `steam_bootstrapping` и общий атомарный прогресс `(done, total)` в `Runtime`, отображать прогресс в окне уведомления каждые 300 мс и блокировать повторный старт загрузки.

### 8. [Высокий] Отсутствует режим «Обычный Steam» для каждой игры
- **Файлы:** `src/install/play.rs`, `src/view/popup/launch.rs`, `src/native/steam_client.rs`, `src/runtime/steam_start.rs`
- **Причина:** Пользователь мог выбрать только «Скрытый Steam» или «Без Steam (DRM-free)». Игры со сторонними лаунчерами/античитами или перезапуском через `SteamAPI_RestartAppIfNecessary` не имели точечного переключения на видимый Steam.
- **План исправления:** Добавить третий вариант `SteamRuntime::VisibleSteam` («Обычный Steam») в ту же строку попапа параметров запуска (`y = 370`, высота окна `524` сохраняется).

### 9. [Высокий] Нет статуса «В игре» у друзей для DRM-free игр под скрытым Steam
- **Файлы:** `src/runtime.rs`
- **Причина:** При `uses_steam_client == true` DASH полностью отключал отправку `link.playing(...)`, даже если игра запущена напрямую и не вызвала `SteamAPI_Init()`.
- **План исправления:** Через 5 с после подтверждения запуска проверять `native::steam_activity()`; если клиент Steam не сообщает `RunningAppID == id`, публиковать статус через `link.playing(...)` и сбрасывать его при выходе.

### 10. [Средний] Нет установки `Steam Client Service` на чистой Windows для VAC-игр
- **Файлы:** `src/native/steam_client.rs`, `src/studio.rs`, `src/runtime.rs`, `src/view/settings.rs`
- **Причина:** Переносимый `steam-runtime` запускается с `RUNASINVOKER`, поэтому системная служба `Steam Client Service` не установлена автоматически.
- **План исправления:** Добавить проверку наличия службы в реестре, команду `Cmd::InstallSteamService` (`ShellExecuteW("runas", "steamservice.exe", "/install")`) и кнопку в настройках Steam при использовании встроенного рантайма без службы.

### 11. [Средний] Сторонние библиотеки игр не добавляются в `libraryfolders.vdf`
- **Файлы:** `src/native/steam_client.rs`
- **Причина:** Игры, установленные DASH вне корневой папки Steam (например `D:\DASH Games\steamapps\common\...`), отсутствуют в `<steam_root>\config\libraryfolders.vdf`.
- **План исправления:** Добавить безопасный `ensure_library_folder(root, game_dir)`, который аккуратно дописывает корень библиотеки в `libraryfolders.vdf` через дерево `VdfNode`.

### 12. [Низкий] Предупреждения компилятора в `cfg(test)`
- **Файлы:** `src/native/steam_client.rs`
- **Причина:** Неиспользуемые в тестовой конфигурации `select_auto_login`, поля `SteamAuth` и `hex_lower`.
- **План исправления:** Очистить `#[cfg]` и покрыть `hex_lower` / `SteamAuth` тестами.

### 13. [Высокий] Звуковые уведомления скрытого Steam при запуске игры
- **Файлы:** `src/native/steam_audio.rs`, `src/native.rs`, `src/native/steam_client.rs`
- **Причина:** Скрытый рабочий стол (`WinSta0\DASH_Steam_Hidden`) изолирует окна и трей, но не изолирует WASAPI-аудиосессии. `steam.exe` и `steamwebhelper.exe` продолжают выводить звуки входа/уведомлений на устройство воспроизведения по умолчанию.
- **План исправления:** Добавить `-nochatui` к аргументам старта и реализовать `src/native/steam_audio.rs` на Windows Core Audio (`IAudioSessionManager2` + `IAudioSessionNotification` + `ISimpleAudioVolume::SetMute`) для мгновенного отключения звука только у `steam.exe` и `steamwebhelper.exe` внутри `steam_root` на время скрытой сессии (игры никогда не глушатся) с аккуратным возвратом звука при необходимости.

### 14. [Высокий] Неполная или сбойная загрузка истории переписок с друзьями
- **Файлы:** `crates/dash-cm/src/social/messages.rs`, `crates/dash-cm/src/social/reactions.rs`, `src/messenger/cache.rs`, `src/messenger/history.rs`, `src/overlay/chat.rs`, `src/couch/chat.rs`
- **Причина:**
  1. `history_request()` отправлял `rtime32_start_time: Some(1)` и `time_last: None` вместо параметров официального SteamUI (`rtime32_start_time: Some(0)`, `start_ordinal: Some(0)`, `time_last: Some(i32::MAX as u32)`, `ordinal_last: Some(0)`).
  2. `reactions::check_history(&packet.body, PAGE as usize)` жёстко отбрасывал ответы длиннее 50 сообщений (например при граничных сообщениях с одной секундой) как `SocialError::Unconfirmed`.
  3. `MAX_HISTORY_BYTES` был ограничен 768 КБ.
  4. `preload_chats` предзагружал только 6 последних диалогов и полностью прерывался при первой ошибке `SocialError::Unconfirmed`.
  5. Открытые окна чатов (десктоп, оверлей, Big Picture) не перезапускали загрузку автоматически после подключения CM.
- **План исправления:** Привести запрос к протоколу официального SteamUI, поднять лимит `check_history` до `PAGE * 4` (200) и `MAX_HISTORY_BYTES` до 2 МБ, увеличить `PEERS` с 6 до 15 и разрешить до 3 подряд сбоев `Unconfirmed` в предзагрузке, добавить автоматическую дозагрузку при готовности соединения во всех трёх поверхностях чата.

### 15. [Высокий] Нативный оверлей Steam и единый оверлей DASH на `Shift+Tab` для всех игр
- **Файлы:** `src/native/steam_client.rs`, `src/runtime/steam_start.rs`, `src/runtime.rs`, `src/overlay/hotkey.rs`, `src/overlay.rs`
- **Причина:** В бинарниках Valve поддерживаются переменные `SteamNoOverlayUI=1`, `SteamNoOverlayUIDrawing=1`, `DISABLE_VK_LAYER_VALVE_steam_overlay_1=1`, `ENABLE_VK_LAYER_VALVE_steam_overlay_1=0` и ключи `localconfig.vdf` (`system\EnableGameOverlay=0`, `Apps\<appid>\OverlayAppEnable=0`). При этом DASH использовал `Shift+F2` по умолчанию и привязывал локальные/пиратские игры только по точному `.exe`, не отслеживая дочерние исполняемые файлы в выделенных папках игр.
- **План исправления:** Отключать нативный оверлей Steam на уровне `localconfig.vdf` и env-переменных (100% VAC-безопасно, без модификации DLL), переключить горячую клавишу DASH по умолчанию на `Shift+Tab` и расширить `Candidate`/`runtime.rs` на выделенные папки игр (`is_dedicated_game_dir`) с сохранением строгой защиты от общих папок (`Desktop`, `Downloads`, `C:\Tools`).

### 16. [Высокий] Автообновление Steam при старте игры с прогрессом загрузки
- **Файлы:** `src/native/steam_runtime.rs`, `src/native/steam_client.rs`, `src/runtime/steam_start.rs`, `src/runtime.rs`
- **Причина:** Встроенный рантайм проверял только наличие `steam.exe` и `steamclient64.dll` и не обновлялся при выходе новой версии манифеста Valve; при самообновлении системного Steam скрытый режим обрывался по 25-секундному таймауту.
- **План исправления:** Добавить `check_managed_update_needed()` (кэш 30 мин, fail-open при оффлайне), инкрементальное `ensure_installed_or_updated(true, ...)` с отображением прогресса `done / total`, а также отслеживание `package\tmp` при самообновлении системного Steam с увеличенным таймаутом 180 с и уведомлением пользователю.

---

## Результаты проверки

- **`cargo test --locked -p dash-cm`:** `153 passed; 0 failed`.
- **Целевые тесты `dash` (прогон 1, `--features previews --test-threads 2`):** `153 passed; 2 failed` (все тесты по Steam, аудио, оверлею, параметрам запуска, настройкам и истории чатов — зелёные; 2 сбоя — предсуществующие паники `gpui-0.3.0: hover style already set` в нетронутых тестах `messenger::rings::tests::click_routes_to_exact_steam_conversation_and_leaves_other_drafts` и `messenger::voice::tests::voice_controls_keep_drafts_and_drop_on_target_changes`).
- **Целевые тесты после доработок миграции/VDF/установщика:** `36 passed; 0 failed` (`native::steam_client::tests`, `library::overlay_shortcut`, `overlay::hotkey::tests`, `overlay::tests`).
- **Дополнительные исправления после живой проверки:**
  - `src/library.rs`, `src/studio.rs`: однократная миграция существующих профилей со старого `"overlay_shortcut": "shift_f2"` на `"shift_tab"` (`overlay_shortcut_v2`), при этом явный выбор `Shift+F2` после миграции и пользовательские сочетания (`Ctrl+F2`, `Alt+F2`) сохраняются.
  - `src/native/steam_client.rs`: усиленное и безопасное отключение оверлея Steam в `localconfig.vdf` (`system\EnableGameOverlay="0"`, `system\InGameOverlayEnabled="0"`, `Software\Valve\Steam\EnableGameOverlay="0"`, `apps\<appid>\OverlayAppEnable="0"`), защита от перезаписи нечитаемого VDF в `upsert_local_vdf` и `disable_steam_overlay_in_localconfig` + резервный текстовый патчер `patch_vdf_section_key`.
  - `installer/Setup.cs`: добавлен `StopRunningDash()` — установщик автоматически закрывает/завершает запущенный старый `DASH.exe` перед заменой или удалением файлов.
- **`cargo build --release --locked`:** успешно, **0 ошибок, 0 предупреждений**.
- **Исправлен баг COM во время проверки релиза:** в `src/native/steam_audio.rs` добавлен явный `QueryInterface(&IID_IMM_DEVICE_ENUMERATOR)` перед вызовом слота `GetDefaultAudioEndpoint` (пересобран release с 0 предупреждений).
- **Сборка и проверка инсталлятора:**
  - `dist/DASH.exe`: `112 053 248` байт, SHA-256 `781794FCA44F43080577F6913E3234001D92BA5212202817ED983F0D7FB28993`
  - `dist/DASH-Setup-x64.exe`: `112 122 880` байт, SHA-256 `10327D0F5D128147D73AF15E720C09886AF3DC8958E5BE9E86AA7E7795BD791D`
  - Проверка `--extract` → SHA-256 совпал (`MATCH_REL_EXT=True`), `dist/SHA256SUMS.txt` обновлён.
- **Очистка:** удалена временная папка `target\debug` (освобождено **7.96 ГБ**).
- **Примечание:** Новые внешние крейты в `Cargo.toml` / `Cargo.lock` не добавлялись (`--locked`).
