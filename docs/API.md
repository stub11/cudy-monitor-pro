# HTTP API монитора

Версия документа: 1, 2026-12-04. Описывает **текущий** контракт (без версии в ответах).
После введения `schema_version` (план P0) документ будет обновлён и получит раздел `/api/v2`.

Базовый адрес по умолчанию: `http://127.0.0.1:8237`. Служба слушает только loopback или приватный
IPv4-адрес; запросы не из приватных сетей отклоняются с `403` и текстом `LAN only`.

## Общие правила

- Формат ответов — JSON (`Content-Type: application/json`), кроме `/` и `/health` (HTML и текст).
- Ошибки: `{"error": "<краткое описание>"}` с соответствующим кодом.
- Соединение закрывается после каждого ответа (`Connection: close`).
- Заголовки запроса читаются до `\r\n\r\n`, лимит 8192 байта; NUL-байт в заголовках → отказ.
- Query-параметры поддерживаются только у `/api/logs` и `/api/network-history`; остальные
  эндпоинты с `?…` отвечают `404`.
- Если включена авторизация, токен требуется для всех эндпоинтов, кроме `/`, `/health`,
  `/api/auth/status` и `/api/auth/enable`. Сравнение токена — constant-time.
- `POST`-действия дополнительно требуют same-origin: `Host` совпадает с локальным адресом,
  `Origin: http://<host>` (для сервисных действий — обязателен), а для `auth/*` и `update/apply`
  ещё и заголовок `X-Monitor-Action` с ожидаемым значением.
- Управление службами по умолчанию выключено (`CUDY_MONITOR_SERVICE_ACTIONS=1` или файл
  `/opt/etc/cudy-monitor/service-actions` со значением `1`; в нативном APK всегда выключено).

## Эндпоинты

### `GET /` и `GET /index.html`
Встроенная страница панели (HTML, `include_str!`). Кэширование не задаётся.

### `GET /health`
`text/plain` → `ok`. Используется внешними проверками, авторизации не требует.

### `GET /api/status`
Основной снимок состояния. Поля:

| Поле | Тип | Единица | Примечание |
|---|---|---|---|
| `model`, `platform` | string | — | модель устройства и платформа (`KeeneticOS`/`OpenWrt`) |
| `version` | string | — | версия монитора |
| `cpu` | number | % | средняя загрузка по всем ядрам |
| `cores` | array `{id,usage}` | % | `usage=0` при первом замере |
| `cpu_mhz` | number | МГц | `0`, если частота недоступна |
| `load_average` | array[3] \| null | — | 1/5/15 мин; `null`, если `/proc/loadavg` недоступен |
| `temps` | array `{name,c}` | °C | `name` содержит префикс источника (`thermal:`, `hwmon:`, `rci:`) |
| `mem_total`, `mem_used` | number | MiB | `mem_used=0`, если нет `MemAvailable` |
| `mem_cached`, `mem_htop_used` | number \| null | MiB | `null`, если данных нет |
| `mem_available` | number \| null | MiB | `null`, если данных нет |
| `disk_total`, `disk_used` | number | MiB | `0`, если ФС не найдена |
| `disk_mount` | string | — | путь монтирования или текст вида `/overlay unavailable` |
| `uptime` | number | с | из `/proc/uptime` |
| `network` | array `{name,rx,tx}` | байт/с | `lo` исключён; при сбросе счётчиков `0` |
| `wan_iface` | string \| null | — | интерфейс основного IPv4-маршрута |
| `wan_route_status` | string | — | `ok` / `missing` / `ambiguous` |
| `connections`, `connections_max` | number | — | **только conntrack**, не число TCP-сессий |
| `processes` | array `{name,pid,cpu,mem}` | % / MiB | top-32 по RSS |
| `services` | array | — | `{name,detected,installed,pid,ram_mb,cpu_pct,uptime_sec,processes}` |
| `service_actions_enabled` | bool | — | разрешены ли действия со службами |
| `update_mode` | string | — | режим обновления (`entware`/`apk`/…) |
| `auth_enabled` | bool | — | включена ли авторизация панели |
| `monitor_rss_mb` | number | MiB | память самого монитора |

**Честность данных (текущее ограничение):** одновременно используются три механизма —
`null`, ноль и отсутствие поля. Ноль может означать как реальное значение, так и «нет данных»
(`cpu_mhz`, `disk_*`, `connections`, `mem_used`, `cores[].usage`, `rx/tx` после сброса счётчиков).
Отдельного `sampled_at` нет, поэтому зависший сэмплер неотличим от свежих данных.
Исправление — план P0.

### `GET /api/history`
История ресурсов, RAM, шаг 10 с, до 1080 точек (3 часа).

```json
{"interval_sec":10,"max_points":1080,"points":[[<sec>,<cpu>,<ram>,<temp>,<cpu_temp>,<wifi_temp>]]}
```

`<sec>` — секунды от старта процесса. Температуры могут быть `null`.

### `GET /api/network-history?iface=<name>`
История интерфейса, шаг 2 с, до 150 точек (5 минут).

```json
{"interface":"eth2.4","interval_sec":2,"max_points":150,"points":[[<sec>,<rx>,<tx>]]}
```

`rx`/`tx` — **байты в секунду**. Без параметра используется `eth2.4` (историческое поведение,
план P2 — убрать жёсткое имя). При сбросе счётчиков интерфейса история очищается.

### `GET /api/logs?source=<monitor|system|updates>[&include_cli_sessions=1]`
- `monitor`: `{"source":"monitor","max_events":80,"events":[[<sec>,<msg>]]}`
- `system`, `updates`: `{"source":…,"max_events":80,"redacted":true,"available":<bool>,"events":[[0,<msg>]]}`

Лимит — 80 событий, системный журнал читается через `logread -l 100`, файл обновлений — до 16 КиБ.
Неизвестный `source` → `400`. У системных записей метка времени сейчас `0` (план P3).

### `GET /api/service/action-status`
`{"action":null}` или `{"action":{"id","name","verb","state","detail"}}`, где `state` —
`running` / `verified` / `failed`.

### `POST /api/service/{d2k|doq}/{start|stop|restart}`
Только шесть точных пар; иначе `404`. Ответ `202 {"status":"started"}`; для `doq/stop`
дополнительно `auto_restore_sec: 90` (автоматический запуск через 90 секунд).
Коды: `403` (origin/выключенные действия), `409` (занято), `503` (скрипт недоступен).
Скрипт запускается без shell, с таймаутом 15 с и `kill`, результат проверяется по смене PID.

### `GET /api/auth/status`
`{"enabled":<bool>}` — доступно без токена.

### `POST /api/auth/enable`
Включает авторизацию, возвращает `{"enabled":true,"key":"<64 hex>"}` — ключ показывается один раз.
Требует same-origin и `X-Monitor-Action: auth-enable`. `409`, если уже включена.

### `POST /api/auth/disable`
Отключает авторизацию. Требует действующий токен, same-origin и `X-Monitor-Action`.

### `GET /api/update/check`
`{"latest","current","running","available","restart_required"}`.
`502` — некорректные метаданные обновления, `503` — проверка недоступна.

### `POST /api/update/apply`
Запускает обновление, `202 {"status":"started"}`. Требует same-origin и `X-Monitor-Action: apply`.
`403`/`409`/`500`/`503` при отказе, занятости или ошибке запуска.

## Коды ответов

| Код | Значение |
|---|---|
| 200 | успех |
| 202 | действие принято и выполняется асинхронно |
| 400 | неверный параметр (например, `source`) |
| 403 | не приватный адрес, неверный origin, отключённые действия или неверный токен |
| 404 | неизвестный путь или недопустимая пара служба/действие |
| 409 | действие уже выполняется или состояние не позволяет |
| 500 | внутренняя ошибка запуска |
| 502 | некорректные внешние метаданные |
| 503 | зависимость недоступна (скрипт, файл токена, проверка обновлений) |

## Известные ограничения (план исправления)

1. Нет `schema_version` и версии API — P0.4.
2. Нет `sampled_at` — P0.3.
3. Ноль вместо `null` для части метрик — P0.2.
4. Нет `/api/storage` со списком разделов — P2.1.
5. Нет сетевых адресов, шлюза, DNS, DHCP-клиентов и TCP-соединений — P2.2.
6. Нет серверных фильтров журналов и реальных метк времени — P3.1.
7. Нет `/api/settings` — настройки интерфейса хранятся в браузере — P3.5.
8. При повреждённом файле токена авторизация молча отключается — P0.5.
