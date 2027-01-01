# Monitor Pro: own resources and confirmed resource health

Additive fields of `GET /api/status`; no new mutating endpoint or permission. Existing `monitor_rss_mb` remains the compatible alias of the sampled RSS. JSON null means no sufficiently fresh/valid measurement; numeric zero is a measured zero.

## `monitor_resources`

- `cpu_pct`: Monitor's own process delta (`/proc/self/stat` user+system ticks divided by aggregate `/proc/stat` ticks), percent of all system CPU capacity. It is not per-core percent and excludes child-process CPU. No valid delta yet → `warming`; counter reset/invalid → `invalid`; missing source → `unavailable`.
- `rss_mb`: process `VmRSS` in MiB from `/proc/self/status`, not virtual memory, entire router memory or children. Missing/invalid values are null.
- `disk_bytes`: logical bytes of the running executable, obtained by metadata on `/proc/self/exe`; `disk_scope=running_executable_logical_bytes`. Not allocated block count, whole package, shared dependencies, logs, or configuration. `package_bytes`, `data_bytes`, `logs_bytes` are explicitly null pending a verified installation ownership manifest. Display as binary size, never total installation footprint.
- `sample_age_sec`, `quality.{cpu,rss,disk}`, `source.{cpu,rss,disk}`: read-only evidence. `quality` is `ok|warming|invalid|unavailable|stale`; stale when sampler age exceeds six seconds. Ages and alert timestamps use seconds relative to monitor process start, not wall-clock assertions.

## `alerts`

`{availability, sample_age_sec, checks:{cpu,ram,storage,dns,wan,logs}, items:[...]}`. Availability applies only to the three implemented resource checks: `ok` = all three currently valid, `partial` = some valid, `unavailable` = none valid. DNS/WAN/system-log checks are explicitly `unavailable`; a route or absent probe never proves connectivity or a fault. No external traffic or log-derived incident inference is performed in this slice.

Each alert has stable `id`/`kind` (`high_cpu|high_ram|high_storage`), `severity=warning`, `source`, `title`, `detail`, `state`, `since_sec`, `updated_sec`, `count`, and `evidence:{value_pct,trigger_pct:90,recovery_pct:85}`. Cause is not asserted. Resource incidents require two valid observations ≥90%; recovery requires two valid observations ≤85%; intermediate values retain state. Missing/invalid/stale data does not produce a new incident or recovery, and a previously active incident becomes `unconfirmed`. `count` is number of confirmed episodes for the same kind during this process lifetime. Each kind has a single retained current/last incident; repeated samples update, never append duplicates. The recovered event's last confirmation timestamp is frozen until a new event confirms.

CPU and RAM use existing sampler (~2 seconds); storage uses cached `df -Pk` observation at most every 10 seconds, with a 750 ms child deadline. `df` ratio uses raw KiB before display rounding; fresh valid `disk_pct` is exposed and used by the overview, not substituted for stale data. Storage is unavailable after a failed observation or stale after 25 seconds; global sampler stale invalidates all sampled fields. No directory walk or USB writes. `OwnResources` stores fixed state under 256 bytes; `Alerts` under 1 KiB (unit-tested), max three JSON items. Source reads and bounded `df` happen outside the state mutex; existing `/api/status` no longer invokes a new `df` child on each browser poll. Physical-router CPU and memory overhead still require measurement on ARM64/MIPSEL.
