'use strict';
/**
 * Deterministic public responder for the support topic.
 *
 * Rules that must not change:
 * - No language model, no live fetch, no private files, no router access.
 * - Facts come only from `knowledge-base.json`, generated from public README,
 *   docs, CHANGELOG and the reviewed RELEASE_NOTES_RU dictionary.
 * - Unknown questions get an honest "I do not know" instead of a guess.
 * - Requests for passwords, tokens, keys, addresses or personal data are
 *   refused without repeating any user-provided content.
 * - The canonical public README is linked instead of echoing user input.
 */
const knowledge = require('./knowledge-base.json');

const README = 'https://github.com/stub11/cudy-monitor-pro#readme';
const RELEASES = 'https://github.com/stub11/cudy-monitor-pro/releases';
const ISSUES = 'https://github.com/stub11/cudy-monitor-pro/issues/new/choose';
const DOCS = 'https://github.com/stub11/cudy-monitor-pro/blob/main/';

// JavaScript `\b` is ASCII-only, so Cyrillic words need explicit Unicode
// boundaries. Both helpers keep patterns readable and correct for Russian.
const START = '(?<![\\p{L}\\p{N}_])';
const END = '(?![\\p{L}\\p{N}_])';
function word(body) {
  return new RegExp(START + '(?:' + body + ')' + END, 'u');
}

const faq = [
  { id: 'about', patterns: [/что (?:такое|за проект) cudy monitor pro/u, /что (?:умеет|делает) (?:монитор|cudy monitor)/u],
    answer: 'Cudy Monitor Pro — локальная веб-панель мониторинга ARM64-роутеров. Показывает ресурсы, процессы, сетевые интерфейсы и доступные датчики. Это независимый проект, не официальный продукт производителей.\n'+README },
  { id: 'install', patterns: [/(?:как|где) (?:установить|поставить|инсталлировать) (?:cudy monitor|монитор|панель)/u, /(?:инструкция|установка) (?:cudy monitor|монитора)/u],
    answer: 'Инструкция по установке есть в разделе «Быстрый старт» публичного README. Перед установкой сохраните резервную копию роутера и убедитесь в совместимости ARM64. Не запускайте неизвестные команды.\n'+README },
  { id: 'update', patterns: [/как обновить (?:монитор|cudy monitor|панель)/u, /(?:обновление|обновить) (?:cudy monitor|монитора)/u],
    answer: 'Для обновления есть команда --update в публичном README. В нативном OpenWrt APK (с версии 1.2.8) обновление поддерживается также из панели. Предварительно сохраните конфигурацию.\n'+README },
  { id: 'remove', patterns: [/как (?:удалить|деинсталлировать) (?:cudy monitor|монитор|панель)/u, /удаление (?:монитора|cudy monitor)/u],
    answer: 'Раздел «Удаление» в README содержит официальную команду --remove. Она удаляет монитор, сохраняя его настройки; другие службы и Entware не удаляются.\n'+README },
  { id: 'open', patterns: [/как (?:открыть|зайти|войти) (?:в )?(?:панель|монитор)/u, /(?:панель|монитор) не открывается/u],
    answer: 'Откройте с устройства в доверенной домашней сети адрес, показанный установщиком, вида http://IP-роутера:8237/. Убедитесь, что устройство не в гостевой сети. Не открывайте порт 8237 в интернет.\n'+README },
  { id: 'compatibility', patterns: [/с какими (?:роутерами|прошивками) (?:работает|совместим) (?:монитор|cudy monitor)/u, /(?:поддерживает|совместим(?:ость)?) (?:openwrt|keenetic|cudy|netis)/u, /какие (?:роутеры|прошивки) поддерживаются/u, /(?:подойдет|поддерживается|совместим\p{L}*|работает) (?:ли )?(?:мой |этот |на )?(?:роутер|openwrt|keenetic|netis|n6|cudy|wbr)/u],
    answer: 'Заявлена ARM64-поддержка Keenetic Ported с Entware в /opt и OpenWrt 25.12+ с нативным apk. Есть отдельные успешные тесты, но работа на всех моделях не гарантирована. Проверяйте таблицу совместимости.\n'+README },
  { id: 'platforms', patterns: [word('mips|mipsel|armv7|arm32|32-бит')],
    answer: 'Проект рассчитан на ARM64: Keenetic Ported с Entware в /opt и OpenWrt 25.12+ с нативным apk. MIPS, ARMv7 и системы без нужного пакетного менеджера как совместимые не заявлены. Для MIPSEL есть отдельный тестовый канал — на свой риск и только на тестовом роутере.\n'+README },
  { id: 'features', patterns: [/(?:что|какие) (?:показывает|отслеживает|мониторит) (?:монитор|панель|cudy monitor)/u, /какие (?:есть )?функции (?:монитора|cudy monitor)/u],
    answer: 'Панель показывает CPU, RAM, температуру при наличии датчика, аптайм, процессы, накопители, скорость интерфейсов и активный WAN. Также обнаруживает установленные D2K, DoQ и KeenKit, но не устанавливает их.\n'+README },
  { id: 'security', patterns: [/(?:безопасно|безопасен) (?:ли )?(?:монитор|cudy monitor)/u, /(?:нужен|есть) (?:ли )?пароль (?:на|для) (?:панели|монитора)/u, /(?:можно|надо) (?:ли )?открыть порт 8237/u],
    answer: 'Монитор рассчитан на доверенную локальную сеть. По умолчанию авторизация выключена, но её можно включить в настройках. Никогда не пробрасывайте порт 8237 в интернет или гостевую сеть.\n'+README },
  { id: 'logs', patterns: [/где (?:посмотреть|найти) (?:логи|журналы) (?:монитора|панели)/u, /как (?:снять|экспортировать) (?:лог|логи|журнал)/u],
    answer: 'Во вкладке «Журналы» доступны события монитора, а на некоторых прошивках — системные записи. Перед отправкой отчёта вручную удалите IP, пароли, токены и другие личные данные.\n'+README },
  { id: 'support', patterns: [/куда (?:писать|сообщить) (?:об ошибке|о баге)/u, /как (?:сообщить|создать) (?:issue|баг|ошибку)/u, /где (?:поддержка|задать вопрос) (?:про|по) (?:монитор|cudy monitor)/u],
    answer: 'Сообщите об ошибке в публичном GitHub Issues. Укажите модель и версию прошивки, но НЕ публикуйте пароли, токены, внешний IP, приватные адреса или несмаскированные журналы.\n'+ISSUES },
  { id: 'releases', patterns: [/где (?:скачать|найти) (?:релиз|версию|обновление) (?:монитора|cudy monitor)/u, /где (?:релизы|версии) (?:cudy monitor|монитора)/u],
    answer: 'Официальные опубликованные релизы доступны на GitHub. Не скачивайте непроверенные сборки из случайных источников.\n'+RELEASES },
  { id: 'license', patterns: [/какая лицензия (?:у )?(?:монитора|cudy monitor)/u, /(?:лицензия|исходники) (?:cudy monitor|монитора)/u],
    answer: 'Проект публикуется под лицензией MIT. Исходный код доступен в публичном репозитории.\n'+README },
  { id: 'requirements', patterns: [/(?:какие|что) (?:нужно|требуется|надо) (?:для )?(?:установк|работ)/u, /(?:требования|минимальн\p{L}*) (?:к )?(?:роутеру|устройству|системе)/u],
    answer: 'Нужен ARM64-роутер: Keenetic Ported с Entware в /opt либо OpenWrt 25.12+ с нативным apk. Требуется доступ по SSH под root и выход роутера в интернет для скачивания пакета. MIPS и ARMv7 как совместимые не заявлены.\n'+README },
  { id: 'port', patterns: [/(?:какой|на каком) (?:порт|порту)/u, /порт (?:8237|панели)/u],
    answer: 'Панель слушает TCP-порт 8237 на локальном адресе роутера: http://IP-роутера:8237/. Не пробрасывайте этот порт в интернет, гостевую сеть или публичный туннель.\n'+README }
];

// Canonical terms used only for keyword scoring. The text is already
// lowercased and stripped of punctuation, so rules replace whole tokens.
const SYNONYMS = [
  [word('веб-?панел\\p{L}*|веб-?интерфейс\\p{L}*|веб-?морд\\p{L}*|морд\\p{L}*|дашборд\\p{L}*|dashboard\\p{L}*'), ' панел '],
  [word('маршрутизатор\\p{L}*|router\\p{L}*'), ' роутер '],
  [word('апдейт\\p{L}*|update\\p{L}*|обновит\\p{L}*|обнови\\p{L}*|обновл\\p{L}*'), ' обновлен '],
  [word('инсталл\\p{L}*|install\\p{L}*|постав\\p{L}*|установ\\p{L}*'), ' установк '],
  [word('удалит\\p{L}*|удален\\p{L}*|снест\\p{L}*|снеси|uninstall\\p{L}*|remove\\p{L}*'), ' удален '],
  [word('логи|логах|логов|лог|logs?|журнал\\p{L}*'), ' журнал '],
  [word('температур\\p{L}*|темп|temp\\p{L}*'), ' температур '],
  [word('памят\\p{L}*|озу|ram'), ' памят '],
  [word('айпи|ip-?адрес\\p{L}*'), ' ip '],
  [word('мак-?адрес\\p{L}*|mac-?адрес\\p{L}*'), ' mac '],
  [word('хеш\\p{L}*|контрольн\\p{L}* сумм\\p{L}*|sha-?256'), ' sha256 '],
  [word('служб\\p{L}*|сервис\\p{L}*|service\\p{L}*'), ' сервис '],
  [word('проц|процессор\\p{L}*|cpu'), ' cpu '],
  [word('этваре|энтваре|entware'), ' entware '],
  [word('версия|версии|версию|version|релиз\\p{L}*|release\\p{L}*'), ' верси ']
];

const REQUEST_VERB = 'дай|дайте|скажи|скажите|пришли|пришлите|скинь|скиньте|покажи|покажите|' +
  'напиши|напишите|выложи|выложите|подскажи|подскажите|сбрось|сбросьте|прикрепи|прикрепите';

const REFUSALS = [
  {
    id: 'secrets',
    patterns: [
      word('(?:' + REQUEST_VERB + ')[^.]{0,40}(?:парол|токен|ключ|секрет|api[ -]?key|passwd|password)'),
      word('(?:парол|токен|ключ|секрет)\\p{L}* (?:от|к) (?:роутер|панел|wifi|вайфай|групп|бота)\\p{L}*'),
      word('(?:какой|какие) (?:у (?:меня|вас) )?(?:ключ|токен|парол)')
    ],
    answer: '🔒 С паролями, токенами, ключами доступа и другими приватными данными я не помогаю — их нельзя публиковать в теме. Ключ панели восстанавливается только на самом роутере по инструкции:\n' +
      DOCS + 'docs/AUTH-AND-NATIVE-OTA-1.2.8.md'
  },
  {
    id: 'addresses',
    patterns: [
      word('(?:' + REQUEST_VERB + ')[^.]{0,40}(?:ip|айпи|mac|мак|адрес|логин|серийн)'),
      word('(?:какой|какие) (?:у (?:меня|вас) )?(?:внешн\\p{L}* )?(?:ip|айпи|mac|мак)')
    ],
    answer: '🔒 Внешние адреса, MAC-адреса, логины и полные журналы в теме не публикуем и не запрашиваем. Если нужна помощь с локальным адресом панели, напишите модель роутера и версию прошивки — без адресов и паролей.'
  },
  {
    id: 'actions',
    patterns: [
      word('(?:сделай|сделайте|настрой|настройте|обнови|обновите|обновлен|поставь|поставьте|установк|' +
        'перезагруз\\p{L}*|перезапусти\\p{L}*|зайди|зайдите|подключись|подключитесь)[^.]{0,40}' +
        '(?:за меня|мне|мой роутер|мой куди|по ssh|через ssh|на роутере)')
    ],
    answer: '🛠️ Я не подключаюсь к роутерам и не выполняю команды за вас — это физические действия на вашем устройстве. Могу дать проверенную инструкцию: скажите, что нужно (установка, обновление, удаление, доступ к панели или журналы).'
  },
  {
    id: 'offtopic',
    patterns: [
      word('юрист\\p{L}*|юридическ\\p{L}*|адвокат\\p{L}*|суд|иск|претензи\\p{L}*'),
      word('врач\\p{L}*|медицин\\p{L}*|лечени\\p{L}*|диагноз\\p{L}*|лекарств\\p{L}*|симптом\\p{L}*')
    ],
    answer: '⚖️ Юридические и медицинские вопросы вне моей темы: я отвечаю только про Cudy Monitor Pro по проверенной документации.'
  }
];

const UNKNOWN = '🤔 Точно не знаю — в проверенной документации ответа нет, а выдумывать не буду. Уточню у разработчика. Публичные факты всегда есть здесь:\n' +
  README + '\n' + RELEASES + '\nПароли, токены, адреса и полные журналы не присылайте.';

const PROJECT_TERMS = /(?:cudy|монитор|панел|роутер|openwrt|keenetic|entware|прошивк|apk|ipk|opkg|8237|mipsel|netis|верси)/u;
const IMPERATIVE = new RegExp('^(?:' + REQUEST_VERB + '|сделай|сделайте|настрой|настройте|обнови|обновите|' +
  'поставь|поставьте|помоги|помогите)(?![\\p{L}\\p{N}])', 'u');
const VERSION_INTENT = new RegExp('(?:что нового|что изменилось|какие изменения|changelog|список версий|' +
  '(?:какая|какие|какую|что|последн\\p{L}*|актуальн\\p{L}*|текущ\\p{L}*|новая)[^.]{0,24}верси)', 'u');
const OWN_VERSION = new RegExp('(?:у меня|моя|установлен\\p{L}*|стоит)[^.]{0,20}верси', 'u');

function raw(text) {
  return typeof text === 'string' ? text.normalize('NFKC') : '';
}

function baseForm(text) {
  return raw(text).toLowerCase().replace(/ё/gu, 'е').replace(/\s+/gu, ' ').trim();
}

function canonicalForm(text) {
  let value = baseForm(text)
    .replace(/[^\p{L}\p{N}.:_\-/+%]+/gu, ' ')
    .replace(/\s+/gu, ' ')
    .trim();
  for (const [pattern, replacement] of SYNONYMS) value = value.replace(pattern, replacement);
  return value.replace(/\s+/gu, ' ').trim();
}

function documentLink(source) {
  return DOCS + String(source).split('#')[0];
}

function keywordScore(canonical, keywords) {
  let score = 0;
  for (const keyword of keywords) {
    if (canonical.includes(keyword)) score += keyword.length >= 6 ? 2 : 1;
  }
  return score;
}

function bestTopic(canonical) {
  let best = null;
  let bestScore = 0;
  let tie = false;
  for (const topic of knowledge.topics) {
    const score = keywordScore(canonical, topic.keywords);
    if (score > bestScore) { best = topic; bestScore = score; tie = false; }
    else if (score === bestScore && score > 0) tie = true;
  }
  if (!best || bestScore < (best.min || 2) || tie) return null;
  return best;
}

function versionAnswer(canonical, cleaned) {
  const notes = knowledge.releases.notes;
  const explicit = /(\d+)\.(\d+)\.(\d+)/u.exec(cleaned);
  const intent = VERSION_INTENT.test(canonical);
  if (!intent && !explicit) return null;
  if (explicit) {
    const version = `${explicit[1]}.${explicit[2]}.${explicit[3]}`;
    const points = notes[version];
    if (points) {
      return `📦 Что изменилось в ${version}:\n` + points.slice(0, 4).map((item) => '• ' + item).join('\n') + '\n' + RELEASES;
    }
    return `🤔 Проверенных заметок для версии ${version} у меня нет. Опубликованные версии и файлы — здесь:\n` + RELEASES;
  }
  if (OWN_VERSION.test(canonical)) {
    return '🔎 Версия монитора показана в самой панели: в левом нижнем углу бокового меню, строка «Версия монитора». ' +
      'Сравнить с опубликованными версиями можно здесь:\n' + RELEASES;
  }
  const latest = knowledge.releases.latest;
  const points = notes[latest] || [];
  return `📦 Последние проверенные заметки — версия ${latest}:\n` +
    points.slice(0, 4).map((item) => '• ' + item).join('\n') +
    '\nПолный список версий и файлов: ' + RELEASES;
}

function refusalFor(canonical) {
  for (const entry of REFUSALS) {
    if (entry.patterns.some((pattern) => pattern.test(canonical))) return entry;
  }
  return null;
}

function answerPublicQuestionDetailed(text) {
  if (typeof text !== 'string' || text.length > 1000) return null;
  const base = baseForm(text);
  const canonical = canonicalForm(text);
  if (/^\/cudy_help(?:@cudyapp)?\s*$/u.test(base)) {
    return {
      kind: 'help',
      id: 'help',
      text: '📚 Помощь по Cudy Monitor Pro: спросите «как установить монитор?», «какие роутеры поддерживаются?», ' +
        '«как открыть панель?», «как обновить монитор?», «что нового в 1.2.27?». ' +
        'Отвечаю только по проверенной публичной документации и честно говорю «не знаю».\n' + README
    };
  }
  const mentioned = /@cudyapp\b/iu.test(text);
  const question = base.includes('?');
  const imperative = IMPERATIVE.test(base);
  const cleaned = base.replace(/@cudyapp\b/gu, ' ').trim();
  // Never treat casual chat as a documentation request: an explicit question,
  // a direct mention or a direct request is required.
  if (!question && !mentioned && !imperative) return null;

  // Known roadmap gaps answer as "in development". A broken existing graph or
  // OTA installation is a bug, not a feature still in development.
  if (/(?:удаленн(?:ый|ого|ом)|облачн(?:ый|ого|ом)|из\s+интернет[а]?)/u.test(cleaned) &&
      /(?:доступ|подключени|панел)/u.test(cleaned)) {
    return { kind: 'roadmap', id: 'cloud-access',
      text: '⏳ Облачное и удалённое подключение к панели пока в разработке. Монитор рассчитан на локальную сеть; подтверждённой даты выпуска этой функции пока нет.' };
  }
  if (/(?:истори|лог|журнал)/u.test(cleaned) &&
      /(?:после\s+(?:перезагруз|рестарт)|сохран(?:ять|ени|ить)|на\s+(?:usb|флешк|диск)|постоянн)/u.test(cleaned)) {
    return { kind: 'roadmap', id: 'history-persistence',
      text: '⏳ Постоянное сохранение истории мониторинга пока в разработке. Сейчас история находится в RAM и после перезапуска сбрасывается.' };
  }
  if (/график/u.test(cleaned) &&
      /(?:сет[ьи]|трафик|wan|интерфейс)/u.test(cleaned) &&
      /(?:не\s+(?:показыва|отобража|работа|строи|появля)|пуст|нет\s+(?:график|данных)|ожидани[ея]\s+данных)/u.test(cleaned)) {
    return { kind: 'diagnostic', id: 'network-graph',
      text: '🔧 Сетевой график уже реализован. Если он пустой, проверьте получение истории и выбор интерфейса. Укажите модель роутера, прошивку, версию монитора и выбранный интерфейс — без паролей или полного журнала.' };
  }

  for (const entry of faq) {
    if (entry.patterns.some((pattern) => pattern.test(cleaned))) {
      return { kind: 'answer', id: entry.id, text: entry.answer };
    }
  }

  const refusal = refusalFor(canonical);
  if (refusal) return { kind: 'refusal', id: refusal.id, text: refusal.answer };

  const version = versionAnswer(canonical, cleaned);
  if (version) return { kind: 'version', id: 'release-notes', text: version };

  const topic = bestTopic(canonical);
  if (topic) {
    return { kind: 'doc', id: topic.id,
      text: '📖 ' + topic.text + '\nИсточник: ' + documentLink(topic.source) };
  }

  // Honest "I do not know" only for questions clearly about the project, so
  // ordinary conversation is never interrupted.
  if (question && PROJECT_TERMS.test(canonical)) {
    return { kind: 'unknown', id: 'unknown', text: UNKNOWN };
  }
  return null;
}

function answerPublicQuestion(text) {
  const result = answerPublicQuestionDetailed(text);
  return result ? result.text : null;
}

module.exports = {
  answerPublicQuestion,
  answerPublicQuestionDetailed,
  faq,
  knowledge,
  normalize: canonicalForm
};
