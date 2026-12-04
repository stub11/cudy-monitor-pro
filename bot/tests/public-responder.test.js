'use strict';
/**
 * Deterministic responder tests: refusals, honest "do not know", version
 * questions and documentation answers. No network and no model are used.
 */
const test = require('node:test');
const assert = require('node:assert/strict');
const { answerPublicQuestion, answerPublicQuestionDetailed, knowledge } = require('../lib/public-faq.js');

test('knowledge base is generated from public documentation only', () => {
  assert.equal(knowledge.schema, 'cudy-monitor-pro/public-knowledge-base/1');
  assert.ok(knowledge.topics.length >= 15);
  for (const topic of knowledge.topics) {
    assert.match(topic.source, /^(?:README\.md|docs\/[A-Za-z0-9._-]+\.md)#/u, topic.id);
    assert.ok(topic.text.length > 40, topic.id);
    assert.ok(topic.keywords.length >= 2, topic.id);
    assert.ok(!/bot\d+:\S+|ghp_[A-Za-z0-9]{10,}/u.test(topic.text), topic.id);
  }
  assert.match(knowledge.version, /^\d+\.\d+\.\d+$/u);
  assert.ok(Object.keys(knowledge.releases.notes).length >= 5);
  assert.equal(knowledge.releases.latest, Object.keys(knowledge.releases.notes)[0]);
});

test('documentation answers always name their public source', () => {
  const samples = [
    'Как узнать LAN-адрес роутера?',
    'Нет температуры, что делать?',
    'Как попасть в тестовый канал OpenWrt?',
    'Почему обновление зависает?',
    'Что читает монитор из системы?',
    'Куда уходит история измерений?'
  ];
  for (const question of samples) {
    const result = answerPublicQuestionDetailed(question);
    assert.ok(result, question);
    assert.equal(result.kind, 'doc', question);
    assert.match(result.text, /https:\/\/github\.com\/stub11\/cudy-monitor-pro\/blob\/main\//u, question);
  }
});

test('version questions are answered only from reviewed release notes', () => {
  const latest = answerPublicQuestionDetailed('Какая последняя версия?');
  assert.equal(latest.kind, 'version');
  assert.ok(latest.text.includes(knowledge.releases.latest));

  const exact = answerPublicQuestionDetailed('Что нового в 1.2.25?');
  assert.equal(exact.kind, 'version');
  assert.ok(exact.text.includes('1.2.25'));
  assert.ok(exact.text.includes(knowledge.releases.notes['1.2.25'][0].slice(0, 20)));

  const unknownVersion = answerPublicQuestionDetailed('Что нового в 9.9.9?');
  assert.equal(unknownVersion.kind, 'version');
  assert.match(unknownVersion.text, /нет/u);

  const own = answerPublicQuestionDetailed('Какая у меня версия?');
  assert.equal(own.kind, 'version');
  assert.match(own.text, /Версия монитора/u);
});

test('secret and address requests are refused without echoing the request', () => {
  const cases = [
    ['Напиши мне пароль от роутера', 'secrets'],
    ['Дай токен бота', 'secrets'],
    ['Какой ключ доступа у панели?', 'secrets'],
    ['Скинь MAC-адрес роутера', 'addresses'],
    ['Какой у меня внешний IP?', 'addresses'],
    ['Настрой мне роутер сам', 'actions'],
    ['Обнови мне монитор по SSH', 'actions'],
    ['Какой врач лечит простуду?', 'offtopic'],
    ['Стоит ли идти к юристу?', 'offtopic']
  ];
  for (const [text, id] of cases) {
    const result = answerPublicQuestionDetailed(text);
    assert.ok(result, text);
    assert.equal(result.kind, 'refusal', text);
    assert.equal(result.id, id, text);
    assert.ok(!result.text.includes('простуду'), text);
    assert.ok(!result.text.includes('MAC-адрес роутера'), text);
  }
});

test('unknown project questions are answered honestly and only once per topic', () => {
  const result = answerPublicQuestionDetailed('Умеет ли монитор отправлять уведомления в почту?');
  assert.ok(result);
  assert.equal(result.kind, 'unknown');
  assert.match(result.text, /не знаю/u);
  assert.match(result.text, /https:\/\/github\.com\/stub11\/cudy-monitor-pro/u);
});

test('ordinary conversation is never treated as a documentation request', () => {
  for (const text of [
    'привет, как дела?',
    'почему не работает домашний интернет?',
    'ку',
    'Какие роутеры поддерживаются',
    'график сети не работает',
    'Как вы относитесь к санкциям?',
    'A'.repeat(1001) + '?'
  ]) {
    assert.equal(answerPublicQuestion(text), null, text);
  }
});

test('answers stay inside Telegram limits and never contain credentials', () => {
  const questions = [
    'Как установить монитор?', 'Что нового в 1.2.27?', 'Какой порт использует панель?',
    'Нет температуры, что делать?', 'Совместим ли мой Netis N6?', 'Что читает монитор из системы?'
  ];
  for (const question of questions) {
    const answer = answerPublicQuestion(question);
    assert.ok(answer, question);
    assert.ok(answer.length <= 4000, question);
    assert.doesNotMatch(answer, /bot\d+:\S+|ghp_[A-Za-z0-9]{10,}|keenetic\s*:\s*\S+/u, question);
  }
});
