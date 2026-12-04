'use strict';
/**
 * Deterministic knowledge base builder for the public Telegram responder.
 *
 * Sources are public repository files only: README.md, docs/*.md, CHANGELOG.md,
 * the reviewed Russian release notes in scripts/telegram_release_publisher.py and
 * cudy-monitor/Cargo.toml. No network access, no language model, and no file
 * reads inside the deployed function: the result is committed as JSON.
 *
 * Run: node bot/scripts/build-knowledge-base.js [--check]
 * `--check` exits non-zero when the committed JSON is stale.
 */
const fs = require('node:fs');
const path = require('node:path');

const ROOT = path.resolve(__dirname, '..', '..');
const OUTPUT = path.resolve(__dirname, '..', 'lib', 'knowledge-base.json');
const LIMIT = 420;

// Reviewed topic map. `heading` must exist verbatim in `file`; the answer text
// is taken from that section, so the bot cannot invent facts the docs do not
// contain. Keywords are lowercase stems matched after normalisation.
const TOPICS = [
  { id: 'panel-not-open', file: 'README.md', heading: 'Если панель не открывается',
    keywords: ['не открывается', 'панел', '8237', 'доступ', 'браузер'] },
  { id: 'lan-address', file: 'README.md', heading: 'Если LAN определяется неоднозначно',
    keywords: ['lan', 'адрес', 'ip', 'bind', 'несколько интерфейс'] },
  { id: 'github-download', file: 'README.md', heading: 'Если GitHub Releases недоступен с роутера',
    keywords: ['github', 'скачат', 'wget', 'curl', 'apk', 'файл'] },
  { id: 'panel-update', file: 'README.md', heading: 'Обновление из панели на OpenWrt',
    keywords: ['обновлен', 'панел', 'openwrt', 'apk', 'кнопк'] },
  { id: 'logs', file: 'README.md', heading: 'Журналы и диагностика',
    keywords: ['журнал', 'лог', 'экспорт', 'диагност', 'событ'] },
  { id: 'features', file: 'README.md', heading: 'Возможности',
    keywords: ['возможност', 'функци', 'показыва', 'график', 'cpu', 'памят'] },
  { id: 'compatibility', file: 'README.md', heading: 'Совместимость',
    keywords: ['совместим', 'модел', 'прошивк', 'armv7'] },
  { id: 'privacy-reads', file: 'docs/PRIVACY.ru.md', heading: 'Что читает монитор',
    keywords: ['приватн', 'данн', 'читает', 'телеметр', 'собира'] },
  { id: 'privacy-stores', file: 'docs/PRIVACY.ru.md', heading: 'Что хранится',
    keywords: ['хранит', 'истори', 'памят', 'перезапуск', 'данн'] },
  { id: 'ota-channels', file: 'docs/OPENWRT-OTA-CHANNELS-RU.md', heading: 'Обычный канал (без изменения настроек)',
    keywords: ['канал', 'обновлен', 'стабильн', 'stable', 'обычн'] },
  { id: 'testing-channel', file: 'docs/OPENWRT-OTA-CHANNELS-RU.md', heading: 'Отдельный канал тестирования (явный выбор по SSH)',
    keywords: ['тестов', 'testing', 'канал', 'pre-release', 'сборк'] },
  { id: 'update-stuck', file: 'docs/TROUBLESHOOTING.ru.md', heading: 'Проверка обновления зависает или неуспешна',
    keywords: ['обновлен', 'зависа', 'ошибк', 'проверк', 'неуспеш'] },
  { id: 'temperature-missing', file: 'docs/TROUBLESHOOTING.ru.md', heading: 'Нет температуры или сетевой истории',
    keywords: ['температур', 'датчик', 'сенсор', 'нет данных'] },
  { id: 'services-missing', file: 'docs/TROUBLESHOOTING.ru.md', heading: 'D2K/DoQ/KeenKit «не найдены»',
    keywords: ['d2k', 'doq', 'keenkit', 'не найд', 'сервис', 'служб'] },
  { id: 'wrong-model', file: 'docs/TROUBLESHOOTING.ru.md', heading: 'Монитор показывает неверную модель роутера',
    keywords: ['модел', 'неверн', 'определ', 'назван'] },
  { id: 'after-restart', file: 'docs/TROUBLESHOOTING.ru.md', heading: 'Ошибка после перезапуска',
    keywords: ['перезапуск', 'после рестарт', 'ошибк', 'не запуска', 'автозапуск'] },
  { id: 'access-lan', file: 'docs/INSTALL.ru.md', heading: 'Доступ из локальной сети',
    keywords: ['доступ', 'локальн', 'сеть', 'адрес', 'открыт'] },
  { id: 'mipsel-qa', file: 'docs/OPENWRT-MIPSEL-QA-RU.md', heading: 'Кому подходит',
    keywords: ['mipsel', 'mips', 'mt7621', 'netis', 'n6', 'тест'] }
];

function read(relative) {
  return fs.readFileSync(path.join(ROOT, relative), 'utf8').replace(/\r\n/g, '\n');
}

function section(markdown, heading) {
  const lines = markdown.split('\n');
  const wanted = heading.trim();
  let index = -1;
  for (let i = 0; i < lines.length; i += 1) {
    const match = /^(#{1,6})\s+(.*?)\s*$/.exec(lines[i]);
    if (match && match[2] === wanted) { index = i; break; }
  }
  if (index < 0) throw new Error(`heading not found: ${heading}`);
  const level = /^#+/.exec(lines[index])[0].length;
  const body = [];
  for (let i = index + 1; i < lines.length; i += 1) {
    const match = /^(#{1,6})\s/.exec(lines[i]);
    if (match && match[1].length <= level) break;
    body.push(lines[i]);
  }
  return body;
}

function clean(lines) {
  const kept = [];
  for (const line of lines) {
    const value = line.trim();
    if (!value) { kept.push(''); continue; }
    if (value.startsWith('```')) continue;                     // fences only
    if (/^!\[/.test(value)) continue;                          // images
    if (/^\|?\s*:?-{2,}/.test(value)) continue;                // table separators
    if (/^\|/.test(value)) {
      // A table row becomes one readable sentence instead of raw pipes.
      const cells = value.replace(/^\|/, '').replace(/\|$/, '')
        .split('|').map((cell) => cell.trim()).filter(Boolean);
      if (cells.length) kept.push(cells.join(' — ') + '.');
      continue;
    }
    kept.push(value.replace(/^-\s+\[[ xX]\]\s*/, ''));
  }
  return kept.join('\n')
    .replace(/\[([^\]]+)\]\(([^)]+)\)/g, '$1 ($2)')
    .replace(/\*\*|`/g, '')
    .replace(/^[-•]\s+/gm, '')
    .replace(/[ \t]+/g, ' ')
    .replace(/\n{2,}/g, '\n')
    .trim();
}

function excerpt(text, limit = LIMIT) {
  const flat = text.replace(/\s*\n\s*/g, ' ').trim();
  if (flat.length <= limit) return flat;
  const cut = flat.slice(0, limit);
  const stop = Math.max(cut.lastIndexOf('. '), cut.lastIndexOf('! '), cut.lastIndexOf('? '));
  if (stop > limit * 0.55) return cut.slice(0, stop + 1).trim();
  const space = cut.lastIndexOf(' ');
  return cut.slice(0, space > 0 ? space : limit).trim() + '…';
}

function releaseNotes() {
  const source = read('scripts/telegram_release_publisher.py');
  const start = source.indexOf('RELEASE_NOTES_RU = {');
  if (start < 0) throw new Error('RELEASE_NOTES_RU block not found');
  const end = source.indexOf('\n}\n', start);
  if (end < 0) throw new Error('RELEASE_NOTES_RU block is not terminated');
  const notes = {};
  let version = null;
  const body = source.slice(start, end).split('\n');
  if (body[0].trim() !== 'RELEASE_NOTES_RU = {') throw new Error('unexpected notes header');
  for (const raw of body.slice(1)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    let match = /^"(\d+\.\d+\.\d+)":\s*\[$/.exec(line);
    if (match) {
      if (notes[match[1]]) throw new Error(`duplicate release notes: ${match[1]}`);
      version = match[1];
      notes[version] = [];
      continue;
    }
    if (line === '],' || line === ']') { version = null; continue; }
    match = /^(".*"),?$/.exec(line);
    if (match && version) { notes[version].push(JSON.parse(match[1])); continue; }
    throw new Error(`unexpected RELEASE_NOTES_RU line: ${line.slice(0, 48)}`);
  }
  const versions = Object.keys(notes);
  if (versions.length < 5) throw new Error('too few reviewed release notes');
  for (const name of versions) {
    if (!notes[name].length) throw new Error(`empty release notes: ${name}`);
    if (!notes[name].every((item) => typeof item === 'string' && item.trim())) {
      throw new Error(`invalid release note text: ${name}`);
    }
  }
  const sorted = {};
  for (const name of versions.sort(compareVersions)) sorted[name] = notes[name];
  return sorted;
}

function compareVersions(a, b) {
  const left = a.split('.').map(Number);
  const right = b.split('.').map(Number);
  for (let i = 0; i < 3; i += 1) {
    if (left[i] !== right[i]) return right[i] - left[i];
  }
  return 0;
}

function sourceVersion() {
  const cargo = read('cudy-monitor/Cargo.toml');
  const match = /^version = "(\d+\.\d+\.\d+)"$/m.exec(cargo);
  if (!match) throw new Error('Cargo.toml version not found');
  return match[1];
}

function build() {
  const documents = new Map();
  const topics = TOPICS.map((topic) => {
    if (!documents.has(topic.file)) documents.set(topic.file, read(topic.file));
    const text = excerpt(clean(section(documents.get(topic.file), topic.heading)));
    if (!text) throw new Error(`empty section: ${topic.file}#${topic.heading}`);
    if (/[\w.+-]+@[\w-]+\.[\w.]+|bot\d{6,}:|ghp_[A-Za-z0-9]{10,}/.test(text)) {
      throw new Error(`possible secret in ${topic.file}#${topic.heading}`);
    }
    return {
      id: topic.id,
      source: `${topic.file}#${topic.heading}`,
      keywords: topic.keywords.slice().sort(),
      text
    };
  });
  const notes = releaseNotes();
  return {
    schema: 'cudy-monitor-pro/public-knowledge-base/1',
    sources: [
      'README.md', 'docs/*.md', 'CHANGELOG.md',
      'scripts/telegram_release_publisher.py (RELEASE_NOTES_RU)', 'cudy-monitor/Cargo.toml'
    ],
    version: sourceVersion(),
    topics,
    releases: {
      latest: Object.keys(notes)[0],
      notes
    }
  };
}

function serialize(data) {
  return JSON.stringify(data, null, 2) + '\n';
}

module.exports = { build, serialize, TOPICS, OUTPUT };

if (require.main === module) {
  const text = serialize(build());
  if (process.argv.includes('--check')) {
    const current = fs.existsSync(OUTPUT) ? fs.readFileSync(OUTPUT, 'utf8') : '';
    if (current !== text) {
      console.error('knowledge-base.json is stale: run node bot/scripts/build-knowledge-base.js');
      process.exit(1);
    }
    console.log('knowledge-base.json is up to date');
  } else {
    fs.writeFileSync(OUTPUT, text);
    console.log(`wrote ${path.relative(ROOT, OUTPUT)}`);
  }
}
