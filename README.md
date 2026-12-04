# ThodDriver

Отдельная программа ThodHUB для поиска и установки обновлений драйверов из Windows Update и через модуль Driver Booster.

Источник поиска выбирается в интерфейсе: «Оба», «Driver Booster» или «Windows Update». Логика `driver_booster_module.py` полностью перенесена в `src/booster.rs` (сбор устройств, запрос к `worker.php`, скачивание, установка через `dbinst.exe`), при этом поиск и установка через Windows Update, резервное копирование, точка восстановления и установка из папки с INF сохранены.

Программа написана на Rust. ThodHUB устанавливает ZIP и запускает `ThodDriver.exe`; Windows запрашивает права администратора сразу при открытии приложения. В EXE встроена многоразмерная иконка для окна, панели задач и ярлыка.

Диагностический журнал пишется в `THODHUB_DATA_DIR/logs` (по умолчанию `%LOCALAPPDATA%\ThodHUB\Data\thoddriver\logs`); путь и кнопки «Открыть журнал» / «Открыть папку» есть в окне программы. Для проверки без интерфейса: `ThodDriver.exe --diagnose`.

Данные программы хранятся только в `THODHUB_DATA_DIR`: резервные копии — в `backup`, временные состояния задач — в `runtime`.

## Локальная сборка

Нужен Rust stable с MSVC target. Выполните `cargo build --release`. Для выпуска используется GitHub Actions: она собирает оба EXE, формирует ZIP с `manifest.json` в корне, проверяет descriptor и публикует `hub-v0.1.0`.
