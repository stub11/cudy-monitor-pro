'use strict';
// Synthetic route only; never use inherited production environment in tests.
process.env.CUDY_TELEGRAM_CHAT_ID='-1000000000001';process.env.CUDY_TELEGRAM_TOPIC_ID='4242';delete process.env.CHAT_ID;delete process.env.TOPIC_ID;

/**
 * Webhook integration for the deterministic responder: scope, refusals,
 * per-topic cooldown for honest "I do not know" replies and the kill switch.
 * No network: Telegram and Redis are faked.
 */
const test = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const webhook = require('../api/webhook.js');
const config = require('../config.json');

const KEYS = ['CUDY_TELEGRAM_BOT_TOKEN', 'CUDY_TELEGRAM_CHAT_ID', 'CUDY_TELEGRAM_TOPIC_ID',
  'STORAGE_KV_REST_API_URL', 'STORAGE_KV_REST_API_TOKEN',
  'UPSTASH_REDIS_REST_URL', 'UPSTASH_REDIS_REST_TOKEN'];

function fakeRedis() {
  const store = new Map();
  return async (url, opts) => {
    const command = JSON.parse(opts.body);
    const [verb] = command;
    if (verb === 'SET') {
      const [, key, , , , flag] = command; // SET key value EX ttl [NX]
      if (flag === 'NX' && store.has(key)) return { ok: true, json: async () => ({ result: null }) };
      store.set(key, '1');
      return { ok: true, json: async () => ({ result: 'OK' }) };
    }
    if (verb === 'INCR') {
      const [, key] = command;
      const next = Number(store.get(key) || 0) + 1;
      store.set(key, String(next));
      return { ok: true, json: async () => ({ result: next }) };
    }
    return { ok: true, json: async () => ({ result: 1 }) };
  };
}

test('responder scope, refusals, unknown cooldown and kill switch', async () => {
  const saved = Object.fromEntries(KEYS.map((key) => [key, process.env[key]]));
  const originalFetch = global.fetch;
  const token = 'test-only';
  const secret = crypto.createHash('sha256').update(token + '|cudyapp-topic-webhook-v1').digest('hex');
  process.env.CUDY_TELEGRAM_BOT_TOKEN = token;
  process.env.CUDY_TELEGRAM_CHAT_ID = '-1000000000001';
  process.env.CUDY_TELEGRAM_TOPIC_ID = '4242';
  process.env.STORAGE_KV_REST_API_URL = 'https://fake-redis.invalid';
  process.env.STORAGE_KV_REST_API_TOKEN = 'test';
  delete process.env.UPSTASH_REDIS_REST_URL;
  delete process.env.UPSTASH_REDIS_REST_TOKEN;

  const redis = fakeRedis();
  const sent = [];
  global.fetch = async (url, opts) => {
    if (url === 'https://fake-redis.invalid') return redis(url, opts);
    const method = url.split('/').at(-1);
    sent.push({ method, payload: JSON.parse(opts.body) });
    return { ok: true, json: async () => ({ ok: true, result: { message_id: 500 + sent.length } }) };
  };

  let id = 100;
  const request = async ({ text, userId = 31, topic = 4242, chat = -1000000000001 } = {}) => {
    const res = { statusCode: 200, setHeader() {}, end() {} };
    await webhook({
      method: 'POST',
      headers: { 'x-telegram-bot-api-secret-token': secret },
      body: {
        update_id: 9000 + (++id),
        message: {
          message_id: id, message_thread_id: topic, text,
          chat: { id: chat, type: 'supergroup' }, from: { id: userId, is_bot: false }
        }
      }
    }, res);
    return res.statusCode;
  };

  const previousEnabled = config.public_faq && config.public_faq.enabled;
  try {
    // Outside the target topic nothing is answered.
    await request({ text: 'Как установить монитор?', topic: 87622 });
    assert.equal(sent.length, 0);

    // A refusal is delivered and never repeats the user's wording.
    await request({ text: 'Напиши мне пароль от роутера', userId: 41 });
    assert.equal(sent.length, 1);
    assert.match(sent[0].payload.text, /не помогаю/u);
    assert.ok(!sent[0].payload.text.includes('пароль от роутера'));

    // An honest "do not know" is sent once for the whole topic.
    await request({ text: 'Есть ли у монитора двухфакторная аутентификация?', userId: 51 });
    assert.equal(sent.length, 2);
    assert.match(sent[1].payload.text, /не знаю/u);
    await request({ text: 'Есть ли у монитора тёмная тема по расписанию?', userId: 52 });
    assert.equal(sent.length, 2, 'unknown replies are limited per topic');
    assert.equal(sent[1].payload.message_thread_id, 4242);

    // A documentation answer is still delivered to another user.
    await request({ text: 'Какой порт использует панель?', userId: 61 });
    assert.equal(sent.length, 3);

    // The kill switch disables every responder answer.
    if (config.public_faq) {
      config.public_faq.enabled = false;
      await request({ text: 'Как обновить монитор?', userId: 71 });
      assert.equal(sent.length, 3, 'kill switch disables the responder');
      config.public_faq.enabled = previousEnabled;
    }
  } finally {
    if (config.public_faq) config.public_faq.enabled = previousEnabled;
    global.fetch = originalFetch;
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});
