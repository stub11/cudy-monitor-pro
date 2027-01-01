# Cudy Monitor Pro — Release notes

## 1.3.0 — локальный кандидат, не опубликованный релиз

- Liquid Soft UI / Aurora Dark, восемь адаптивных экранов, фактическая идентификация платформы и доступные раздельные датчики. Собственные CPU, RSS и логический размер запущенного файла Monitor Pro. Недоступные и устаревшие значения не подменяются нулём.
- Наблюдаемые устройства и связи по DHCP/ARP/интерфейсам ядра; данные не объявляются физической топологией или доказательством активности онлайн. Пассивные предупреждения ресурсов и журнала с подтверждённым источником, повторениями и ограничениями; WAN route не означает доступность интернета.
- Доступ без ключа только для подтверждённой Home LAN, опциональная авторизация, защищённые службы, одноразовые подтверждения точной операции и списка ID массового действия. Пакеты — read-only API, без управления произвольными пакетами.
- Локально реализованы подписанные точные update/rollback для отдельно установленного Entware-монитора, включая проверку версии и предыдущего поколения. Native APK/IPK и неподписанные операции не разрешены из браузера. Производственный подписанный выпуск, реальная миграция и аппаратная приёмка пока не выполнены.
- #71: раздельно показываются версия установленного файла, работающего процесса и подписанного канала; при ошибке проверки сведения о релизе сбрасываются. #150: равные независимые hwmon-показания не объединяются, а неизвестные роли не объявляются CPU/Wi-Fi. Обе поправки ещё ожидают аппаратной проверки.
- Для предыдущего снимка фактически собраны ARM64/MIPSEL ELF и локальные unsigned APK; ограниченная MIPSEL-эмуляция и изолированные проверки не означают аппаратную совместимость. Блокировки публикации и стабильный канал 1.2.30 сохранены.

[Подробные заметки кандидата и недостающие функции](docs/RELEASE-CANDIDATE-1.3.0-RU.md).

## 1.2.30 — Службы по умолчанию и пакеты

### Управление службами по умолчанию и логи
- Service control is enabled by default; an explicit `CUDY_MONITOR_SERVICE_ACTIONS=0` or a `0` in `/opt/etc/cudy-monitor/service-actions` turns it off. Same-origin confirmation is still required for every action.
- Service logs now fall back to the platform journal when a service has no log file: Entware services write through `logger`, so the panel filters the system log by unit id or process name. `/opt/<id>/log/` is also searched.
- The log panel distinguishes "no entries for this service in the system journal" from "no log source at all".

### Инвентарь пакетов
- Add `GET /api/packages`: installed Entware packages with their candidate version, plus third-party services and what each says about itself.
- D2K is reported from its own signed release state (`/opt/d2k/state/update.json`): current release, latest release, autoupdate flag and last check result.
- DoQ ships plain binaries without a version string, so the panel reports `null` instead of inventing a version and marks it as not updatable from here.
- Reading is bounded: `opkg` runs with a timeout, output is capped at 300 entries, and no install or upgrade happens from this endpoint.

## 1.2.29 — Исправления страницы служб
- Категории и поиск на странице «Службы» теперь действительно фильтруют таблицу: сигнатура перерисовки учитывает активную категорию и строку поиска.
- Разовые скрипты (например `kmod_config`) в чипах шапки помечаются «Разовый», а не «Остановлен».
- Издатель релизов больше не отдаёт флаг `latest` OpenWrt-релизу: иначе `releases/latest/download/latest.txt` пропадал и OTA переставал видеть обновления.

## 1.2.28 — Диспетчер служб

### Массовые действия
- Add `POST /api/services/bulk/{start,stop,restart}?confirm=N`: start, stop or restart every eligible service in one confirmed operation.
- Protected units, one-shot scripts and services already in the target state are skipped and reported, never silently ignored.
- The count in `confirm` must match the number of affected services, so a blind request cannot stop the router; the batch is capped at 20 services with a 10 s limit each.
- The services page gains three bulk buttons with a confirmation dialog that lists what will change and what will be skipped.
- `GET /api/services` now reports `service_actions_enabled`, so the page draws the correct controls on its first render instead of waiting for a status poll.

### Страница «Службы»
- The services page is now a real service manager: a table built from `GET /api/services` with state, PID, uptime, autostart and per-row actions.
- Category chips with counters, a name filter, a refresh button and a per-service log panel.
- Actions cover start, stop, restart and autostart for every discovered service; protected services show a badge and keep only the log button.
- Status polls update the header chips only, so the table the user is looking at is never rebuilt every two seconds.
- The process table gained a caption and column scopes for assistive technology.

### Управление любой обнаруженной службой
- `POST /api/service/<id>/{start,stop,restart}` now works for any discovered service, not only D2K and DoQ; the old `d2k`/`doq` ids keep working.
- Add `POST /api/service/<id>/{enable,disable}`: procd `enable/disable` on native OpenWrt, the executable bit on Entware. Vendor script contents are never edited.
- Add `GET /api/service/<id>/logs?lines=N`: `/opt/var/log/<service>.log` on Entware, `logread -e <service>` on OpenWrt, with the existing redaction; empty and unavailable states are distinct.
- Safety unchanged: one action at a time, same-origin plus `X-Monitor-Action`, 15 s timeout with kill, DoQ keeps its 90 s auto-restore watchdog (script path passed as a positional argument, never interpolated into shell source).
- The monitor itself and SSH can never be stopped, restarted or disabled from the panel; DoQ cannot have autostart disabled. Bulk actions will skip all protected services.

### Обнаружение служб платформы
- Add `GET /api/services`: the list is read from the platform's own init scripts (`/opt/etc/init.d` for Entware, `/etc/init.d` plus `/etc/rc.d` for native OpenWrt) instead of the hardcoded three names.
- Report per service: id, name, description, category, manager, running, state (`running`/`stopped`/`failed`/`oneshot`), autostart, protected flag, PID, process count, RAM, CPU and uptime.
- Read `PROCS`/`DESC`/`ENABLED` from the script header without executing it; a script without `PROCS` is reported as a one-shot task, not as a failed service.
- Mark the monitor itself, SSH access and the DNS resolver as protected so later bulk actions skip them.

### Утверждённые макеты и финальный объём
- Pin the approved dashboard and service-manager mockups in утверждённый приватный макет и текстовая спецификация `docs/APPROVED-UI-SPEC.md` with a SHA-256 manifest.
- Allow binary files in the public-content guard only from that directory and only when they match the manifest.
- Record the ten mandatory final-version requirements and the service-manager design (platform manager, categories, bulk actions, package updates).

### Единый издатель релизов
- Add `.github/workflows/release-publish.yml`: manual channel choice (`testing` by default, or `stable`).
- Refuse to publish outside `main`, off a stale commit, without green exact-head CI, without reviewed release notes, or over an existing tag or release.
- Take assets only from the successful builds of the same commit; validate names, size, ELF architecture and SHA-256.
- Attach `release-digests.txt` (sha256sum format) to every release and keep `latest.txt` compatible with the installer.
- Build workflows no longer create tags or releases themselves; they only build and upload artifacts.
- Add 28 offline tests for the publisher gate (`tests/test-release-publish.py`).

## Unreleased — deterministic support responder (bot only)
- Answer support-topic questions from the reviewed public documentation only; no model and no network fetch.
- Generate `bot/lib/knowledge-base.json` from README/docs/CHANGELOG/release notes and fail CI when it is stale.
- Refuse credential, address, personal-data and "do it for me" requests without repeating user text.
- Say "I do not know" instead of guessing, at most once per topic per 15 minutes; store counters only.
- Add a single kill switch (`public_faq.enabled`) and document the behaviour in `docs/BOT-RESPONDER-RU.md`.

## 1.2.25 — Safe native OpenWrt update preflight
- Check saved LAN panel binding before downloading or replacing a native OpenWrt APK.
- Reject missing or invalid bind settings without disturbing the working installation.
- Preserve SHA-256 verification, exact running-version checks and rollback.
- Extend offline regression tests to enforce the preflight-before-install ordering.

## 1.2.24 — Safer OpenWrt updater activation
- Distinguish running-process version failures from HTTP health failures after APK updates.
- Explicitly restart the new verified monitor through procd before checking health and process version.
- Add a one-time, pinned updater migration path for older native OpenWrt installations.

## 1.2.23 — GitHub API fallback
- If GitHub's release API responds with HTTP 403, use a fixed project-maintained digest index for native OpenWrt updates.
- Continue to verify official APK downloads against published SHA-256 before installation.

## 1.2.22 — WAN graph and release diagnostics
- Recover the live traffic graph from measured WAN speed while history samples are not yet available.
- Show clearer diagnostic HTTP status when the Entware updater cannot fetch release metadata.


## 1.2.21 — Keep active WAN network graph history
- Always include the default-route WAN interface in bounded graph history, even on routers with many virtual/VLAN interfaces.
- Preserve the 16-interface RAM limit and avoid extra writes to USB.
- Add Rust regression tests for busy systems with more than 30 network interfaces.


## 1.2.20 — Correct system-log source labels on OpenWrt
- Show «Системный журнал (logread)» on native OpenWrt instead of incorrectly mentioning KeeneticOS.
- Hide KeeneticOS-specific ndmc session controls and descriptions on OpenWrt.
- Keep the ndmc/logread selection and optional session details on Entware/Keenetic Ported.
- Add Chromium and WebKit regression tests for both firmware types.


## 1.2.19 — Honest RAM and storage readings
- Show «Нет данных» instead of a misleading 0% when router RAM or storage totals are unavailable.
- Keep circular meters, progress bars, storage summaries and process memory breakdowns consistent with missing measurements.
- Restore actual percentages automatically once valid data resumes.
- Add Chromium and WebKit regressions for missing and recovered values.


## 1.2.18 — Cleaner KeeneticOS system journal
- Hide repetitive KeeneticOS CLI session start/stop noise by default, so useful logs are easier to find.
- Add an explicit checkbox to include all service session records when troubleshooting.
- Filter only known `ndmc` housekeeping messages and retain other disconnect events.
- Keep local IP/MAC addresses visible and continue masking secrets in diagnostic exports.
- Preserve bounded read-only journal access and the existing OpenWrt/Entware architecture.
- Add Rust and browser regression coverage for the opt-in toggle and log message filtering.


## 1.2.17 — Readable KeeneticOS event history and visible network addresses
- Group wrapped KeeneticOS journal lines into logical events and strip terminal control sequences.
- Preserve IPv4, IPv6 and MAC addresses in local diagnostics at the owner's request; continue to mask credentials, emails and secrets.
- Warn explicitly that exported diagnostic reports may contain network addresses.
- Treat reserved documentation-only IPv4 examples as safe in the public-content CI guard.
- Retain the bounded 80-event system log view and read-only `ndmc` / `logread` behavior.
- Expand Rust regression coverage for wrapped log records, console escapes and security-sensitive content.


## 1.2.16 — Keenetic Ported logs and UI reliability
- Prefer the KeeneticOS read-only system journal on Entware/Ported; fall back to `logread` when required.
- Show clearly whether system and update logs are unavailable, empty, or filtered; do not export unavailable log sources as valid reports.
- Use a platform-neutral system-log source label and a readable touch-friendly mobile selector.
- Mark status metrics and network charts stale when the monitor API loses authorization (merged after 1.2.15).
- Add Chromium/WebKit regression coverage for log availability, mobile layout, and 401 recovery.
- Add optional UI-design guidance for development agents, without introducing router runtime dependencies.


## 1.2.15 — Mobile dashboard text and browser compatibility
- Remove an unnecessary separator next to the dashboard connection status on small screens.
- Avoid duplicate Entware platform labels in the header.
- Keep detailed memory and storage readings readable inside mobile KPI tiles, including narrow phone widths.
- Extend real-browser regression checks to validate mobile KPI overflow and status labels.
- Preserve the existing monitoring, API, OpenWrt rollback verification, and router configuration behavior.


## 1.2.11 — Browser update origin fix
- Fixes the `origin mismatch` error when applying a native OpenWrt APK update from the local web panel.
- Reuses the same first-party request policy for the login and update actions, including privacy-conscious browsers that omit `Origin`.
- Adds regression tests for authorized same-origin updates and rejection of foreign websites.

## 1.2.10 — Authorization origin compatibility
- Fixes optional panel authorization when a LAN browser suppresses the `Origin` header on a same-origin POST.
- The panel now sends an explicit first-party origin header for privileged actions; mismatched origins remain blocked.
- Adds unit and API regression tests for the missing-Origin case and hostile origins.

## 1.2.9 — Logs and diagnostics
- Adds selectable read-only log sources: monitor events, system logread, and volatile native updater log.
- Adds search, source refresh, and local TXT export; exports are filtered and capped before reaching the browser.
- Adds best-effort redaction of addresses and possible credentials, with a warning to inspect exports before sharing.
- Adds regression tests for log source routing and sensitive-value masking.

## 1.2.8 — In-panel native OpenWrt updates and optional access key
- Adds browser-initiated updates of the Cudy Monitor Pro native APK, restricted to GitHub Releases and verified SHA-256 digests, with a best-effort rollback and health check.
- Adds optional key-based authorization for all API endpoints; defaults to OFF and is configurable from the Settings page.
- Keeps the panel LAN-bound; requires same-origin confirmation before privileged operations.
- Retains the SSH one-command installer and prevents general OpenWrt package upgrades.

## 1.2.7 — OpenWrt update guidance
- Native OpenWrt APK now identifies itself to the browser as a separate update mode.
- Replaces the misleading generic updater failure with a clear copyable SSH command and GitHub releases link.
- Keeps one-click browser-side package installation disabled because the LAN dashboard has no authentication.
- Adds native-specific HTTP/API tests and safe fallback clipboard copying.

## 1.2.6 — WAN auto/manual controls
- Add one-tap return to default-route WAN after manually selecting a network interface.
- Clearly display whether the WAN view is automatic or manual, including missing or ambiguous routes.
- Add browser regression coverage for manual-to-auto switching and fix duplicate RAM comparison class attributes.
- Keep router network settings unchanged.

## 1.2.5 — Active WAN route detection
- Detect default IPv4 route interface from the kernel's main routing table; select by lowest metric and treat equally ranked different interfaces as ambiguous.
- Follow the detected WAN in the dashboard without hard-coded interface names; retain deliberate manual selection and reset the chart on route changes.
- Expose WAN route evidence in the status API; no claim of Internet connectivity or policy-routing verification.
- Add routing fixtures, mock-browser WAN data, and status API smoke checks.

## 1.2.4 — CM Aurora telemetry lessons
- Distinguish stale dashboard data from live readings after HTTP/API failures; pause live network visualization until a valid status poll returns.
- Expose htop-like used RAM and MemAvailable separately while retaining the existing memory metric/API for compatibility.
- Display a memory comparison in the UI and add Linux meminfo regression tests.
- Keep service management disabled by default; no router-side configuration or unrelated service changes.

## 1.1.0 — Aurora dashboard
- First implementation of Aurora visual design: responsive cards, clearer navigation and spacious desktop charts.
- Show real local service status chips from the existing API; no fabricated metrics.
- Add improved focus styling, reduced-motion support and mobile viewport checks.
- Preserve existing APIs and disabled-by-default service controls.
- Harden standalone installer rollback and Entware tool detection.

## 1.0.4 — OTA and HTTP reliability
- Correct update availability: only versions strictly newer than the installed release are offered.
- Reject malformed version metadata instead of showing a false update prompt.
- Read HTTP request headers across multiple TCP reads, supporting segmented packets.
- Reject malformed or oversized header blocks (8 KiB limit).
- Add regression tests and a dedicated pull-request CI job for Rust, shell and UI syntax.
- No changes to service management defaults, D2K, DoQ, router configuration, or external networking.
