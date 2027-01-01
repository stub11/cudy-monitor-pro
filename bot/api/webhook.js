'use strict';
/**
 * Cudyapp: topic-only, privacy-minimizing Telegram Bot API webhook.
 * Existing release-announcement workflow remains independent.
 * No user message text or tokens are written to logs or persistent storage.
 */
const crypto = require('node:crypto');
const config = require('../config.json');
const { checkMessage, selectReaction } = require('../lib/moderation.js');
const { answerPublicQuestionDetailed } = require('../lib/public-faq.js');
const issueIntake = require('../lib/problem-intake.js');
const otaFollowup = require('../lib/update-followup.js');
const issueReply = require('../lib/issue-reply-target.js');
const n6Followup = require('../lib/netis-n6-followup.js');
const testerIndex = require('../lib/tester-message-index.js');

const SECRET_SALT = '|cudyapp-topic-webhook-v1';

function webhookSecret(token) {
  return crypto.createHash('sha256').update(token + SECRET_SALT).digest('hex');
}
function equalSecret(a, b) {
  if (typeof a !== 'string' || !/^[0-9a-f]{64}$/.test(a)) return false;
  return crypto.timingSafeEqual(Buffer.from(a), Buffer.from(b));
}
function htmlEscape(value) {
  return String(value).replace(/[&<>"']/g, c => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;'
  })[c]);
}
// The exact numeric forum pair comes only from private operator configuration.
// Vercel deployments may use either existing env spelling; disagreement denies.
function configuredTopic() {
  const primaryChat=String(process.env.CUDY_TELEGRAM_CHAT_ID||'').trim();
  const alternateChat=String(process.env.CHAT_ID||'').trim();
  const primaryTopic=String(process.env.CUDY_TELEGRAM_TOPIC_ID||'').trim();
  const alternateTopic=String(process.env.TOPIC_ID||'').trim();
  if ((primaryChat&&alternateChat&&primaryChat!==alternateChat)||(primaryTopic&&alternateTopic&&primaryTopic!==alternateTopic)) return null;
  const chat=primaryChat||alternateChat,topic=primaryTopic||alternateTopic;
  if(!/^-100[0-9]{7,15}$/.test(chat)||!Number.isSafeInteger(Number(chat))||!/^[1-9][0-9]{0,14}$/.test(topic)||!Number.isSafeInteger(Number(topic)))return null;
  return {chat,topic:Number(topic)};
}
function targetChat(chat) {
  const route=configuredTopic();
  return !!route&&chat?.type==='supergroup'&&String(chat.id)===route.chat;
}
function targetTopic(message) {
  const route=configuredTopic();
  return !!route&&Number.isSafeInteger(message?.message_thread_id)&&message.message_thread_id===route.topic;
}
async function api(method, payload, token) {
  const url = 'https://api.telegram.org/bot' + token + '/' + method;
  const reply = await fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(6500)
  });
  const data = await reply.json();
  if (!reply.ok || !data.ok) {
    // Only numeric status codes are logged; never tokens, message text or IDs.
    if (method === 'sendMessage') console.error('[telegram-send] rejected', {
      http_status: reply.status,
      api_error_code: Number(data.error_code) || 0
    });
    throw new Error('Telegram API ' + method + ' rejected request');
  }
  if (method === 'sendMessage' && payload.reply_parameters?.message_id) {
    console.info('[telegram-send] direct_reply_ok');
    // Store bounded delivery metadata so a retry can be audited without
    // retaining the user's message contents or any credentials.
    if (hasRedis() && Number.isSafeInteger(data.result?.message_id)) {
      const key = 'cudy:reply:delivery:v1:' + payload.chat_id + ':' +
        payload.reply_parameters.message_id;
      try {
        await redis(['SET', key, String(data.result.message_id), 'EX', 604800]);
      } catch {
        console.warn('[telegram-send] delivery_metadata_unavailable');
      }
    }
  }
  return data.result;
}
function redisCredentials() {
  // Vercel Upstash Marketplace uses STORAGE_KV_REST_API_* by default.
  // Existing standalone Upstash installs use UPSTASH_REDIS_REST_*.
  return {
    url: process.env.UPSTASH_REDIS_REST_URL || process.env.STORAGE_KV_REST_API_URL,
    key: process.env.UPSTASH_REDIS_REST_TOKEN || process.env.STORAGE_KV_REST_API_TOKEN
  };
}
async function redis(command) {
  const { url, key } = redisCredentials();
  if (!url || !key) return null;
  const response = await fetch(url.replace(/\/$/, ''), {
    method: 'POST',
    headers: { authorization: 'Bearer ' + key, 'content-type': 'application/json' },
    body: JSON.stringify(command),
    signal: AbortSignal.timeout(3000)
  });
  if (!response.ok) throw new Error('Rate-limit storage unavailable');
  const data = await response.json();
  if (data.error) throw new Error('Rate-limit storage rejected command');
  return data.result;
}
async function once(key, ttl) {
  const value = await redis(['SET', key, '1', 'EX', ttl, 'NX']);
  return value === 'OK';
}
async function rollingCounter(key, windowSeconds, messageId, timestampMs = Date.now()) {
  // One atomic Redis operation: count only the preceding windowSeconds.
  // Unique message IDs prevent retries from inflating the user's count.
  const script = [
    "redis.call('ZREMRANGEBYSCORE',KEYS[1],'-inf',ARGV[1])",
    "redis.call('ZADD',KEYS[1],ARGV[2],ARGV[3])",
    "redis.call('EXPIRE',KEYS[1],ARGV[4])",
    "return redis.call('ZCARD',KEYS[1])"
  ].join('; ');
  const cutoff = timestampMs - windowSeconds * 1000;
  return Number(await redis(['EVAL', script, '1', key, String(cutoff),
    String(timestampMs), String(messageId), String(windowSeconds + 2)]));
}
function allowReaction(updateId, token, probability = 1) {
  const chance = Number(probability);
  if (!Number.isFinite(chance) || chance <= 0) return false;
  if (chance >= 1) return true;
  const digest = crypto.createHash('sha256')
    .update(String(updateId) + '|' + token).digest();
  return digest.readUInt32BE(0) / 0x100000000 < chance;
}
function hasRedis() {
  const { url, key } = redisCredentials();
  return Boolean(url && key);
}
async function warn(message, text, token, name) {
  if (!config.moderation.warnings.enabled || !hasRedis()) return;
  const uid = message.from.id;
  const key = 'cudy:warn:' + message.chat.id + ':' + uid;
  if (!await once(key, config.moderation.warnings.cooldown_seconds)) return;
  await api('sendMessage', {
    chat_id: message.chat.id,
    message_thread_id: message.message_thread_id,
    text: '⚠️ ' + htmlEscape(name) + ', ' + htmlEscape(text) + ' Пожалуйста, соблюдайте правила темы.',
    parse_mode: 'HTML', disable_notification: true
  }, token);
}
async function react(message, reaction, token) {
  const payload = {
    chat_id: message.chat.id, message_thread_id: message.message_thread_id,
    reply_to_message_id: message.message_id, allow_sending_without_reply: true,
    disable_notification: true
  };
  if (reaction.sticker_file_id) {
    await api('sendSticker', { ...payload, sticker: reaction.sticker_file_id }, token);
  } else if (reaction.animation_url) {
    await api('sendAnimation', { ...payload, animation: reaction.animation_url,
      caption: String(reaction.text || '').slice(0, 500) }, token);
  } else if (reaction.photo_url) {
    await api('sendPhoto', { ...payload, photo: reaction.photo_url,
      caption: String(reaction.text || '').slice(0, 500) }, token);
  } else {
    await api('sendMessage', { ...payload,
      text: String(reaction.text || reaction.emoji || '😄').slice(0, 500) }, token);
  }
}
function diagnosticKeyboard(step, complete = false) {
  const choices = {
    platform: [['🟢 OpenWrt','openwrt'],['🔵 Keenetic Ported','keenetic'],['❔ Другая система','other']],
    symptom: [['📦 Установка','install'],['🌐 Панель','panel'],['⬆️ Обновление','update'],['📈 Мониторинг сети','network'],['❔ Другое','other']],
    tried: [['📖 Читал README','docs'],['🔄 Повторил запуск','restart'],['🆕 Ещё ничего','nothing'],['❔ Другое','other']]
  };
  if (complete) return {inline_keyboard: [
    [{text:'✍️ Добавить или изменить описание',callback_data:'cd:describe:yes'}],
    [{text:'📤 Опубликовать после проверки',callback_data:'cd:report:yes'}],
    [{text:'❌ Отмена',callback_data:'cd:cancel:yes'}]
  ]};
  if (!choices[step]) return undefined;
  return {inline_keyboard: [
    ...choices[step].map(([text,value])=>[{text,callback_data:'cd:'+step+':'+value}]),
    [{text:'❌ Отмена',callback_data:'cd:cancel:yes'}]
  ]};
}
function mediaStoreKey(message, index) {
  return 'cudy:media:v1:' + message.chat.id + ':' + message.message_thread_id + ':' + index;
}
function mediaCommand(text) {
  const m = /^\/cudy_media(?:@Cudyapp)?(?:\s+(help|list|add|remove)(?:\s+(\d{1,2}))?)?\s*$/iu.exec(text || '');
  if (!m) return null;
  const action = (m[1] || 'help').toLowerCase();
  const index = m[2] === undefined ? null : Number(m[2]);
  if ((action === 'add' || action === 'remove') && (index === null || index < 1 || index > config.reactions.triggers.length)) return null;
  return {action,index:index === null ? null : index - 1};
}
async function manageMedia(message, text, token) {
  const cmd = mediaCommand(text);
  if (!cmd) return false;
  // Only an administrator can read/change media settings; commands are
  // processed strictly inside configured forum topic.
  let membership;
  try {
    membership = await api('getChatMember',{chat_id:message.chat.id,user_id:message.from.id},token);
  } catch { return true; }
  if (!['administrator','creator'].includes(membership?.status)) return true;
  if (!hasRedis()) return true;
  const reply = async text=>api('sendMessage',{
    chat_id:message.chat.id,message_thread_id:message.message_thread_id,
    reply_to_message_id:message.message_id,text,disable_notification:true,
    disable_web_page_preview:true
  },token);
  if (cmd.action === 'help') {
    await reply('🎭 Настройка реакций @Cudyapp (только администраторы).\n'+
      '/cudy_media list — список 33 категорий.\n'+
      'Ответьте на понравившийся стикер или GIF командой /cudy_media add 1 (номер категории).\n'+
      '/cudy_media remove 1 — убрать медиа категории.\n'+
      'Слова и ответы из утверждённого словаря остаются без изменений. Медиа появляются редко, не чаще общего лимита 40 секунд.');
    return true;
  }
  if (cmd.action === 'list') {
    const lines = config.reactions.triggers.map((g,i)=>
      (i+1)+'. '+g.words.slice(0,3).join(', '));
    await reply('🎭 Номера категорий для привязки стикеров и GIF:\n'+lines.join('\n'));
    return true;
  }
  const key=mediaStoreKey(message,cmd.index);
  if (cmd.action === 'remove') {
    await redis(['DEL',key]);
    await reply('✅ Медиа для категории №'+(cmd.index+1)+' отключено; текстовые реакции сохранены.');
    return true;
  }
  const source=message.reply_to_message;
  // Telegram already validated and hosted these assets. Do not take media
  // from arbitrary URLs, messages outside the topic or an external source.
  const sticker=source?.sticker?.file_id;
  const animation=source?.animation?.file_id;
  if (!source || !targetTopic(source) ||
      !(typeof sticker==='string' && sticker.length<=200 ||
        typeof animation==='string' && animation.length<=200)) {
    await reply('⚠️ Для добавления ответьте командой на стикер или GIF в этой же теме. Ссылки и файлы от сторонних сайтов не принимаются.');
    return true;
  }
  const media=sticker?{kind:'sticker',fileId:sticker}:{kind:'animation',fileId:animation};
  await redis(['SET',key,JSON.stringify(media)]);
  await reply('✅ Категория №'+(cmd.index+1)+' получила '+(sticker?'стикер':'GIF')+'. Действует общий лимит реакций.');
  return true;
}
const NATIVE_EMOJI_BY_GROUP = Object.freeze([
  '👍','❤','😴','🙏','😎','😢','🤔','😱','🔥','👏','❤',
  '👍','🤓','🔥','🤯','😎','😢','😭','❤','🔥','🤣','😱',
  '🙏','🎉','😢','🤡','😱','🤯','🤓','🤔','👨‍💻','🤡','🎉'
]);
function nativeEmojiForText(text) {
  for(let i=0;i<config.reactions.triggers.length;i++){
    if(selectReaction(text,[config.reactions.triggers[i]],0))
      return NATIVE_EMOJI_BY_GROUP[i] || '👍';
  }
  return null;
}
async function mediaReaction(message,text,entropy,token) {
  for(let index=0;index<config.reactions.triggers.length;index++){
    const rule=config.reactions.triggers[index];
    if(!selectReaction(text,[rule],entropy)) continue;
    const stored=await redis(['GET',mediaStoreKey(message,index)]);
    if(!stored) return null;
    let media;
    try {media=JSON.parse(stored);} catch{return null;}
    if(!media || typeof media.fileId!=='string' || !/^[A-Za-z0-9_-]{10,200}$/.test(media.fileId))return null;
    if(media.kind==='sticker')return {sticker_file_id:media.fileId};
    if(media.kind==='animation')return {animation_url:media.fileId};
    return null;
  }
  return null;
}
async function handleOtaStructuredStatus(message,text,token) {
  if(!otaFollowup.STRUCTURED_COMMAND.test(text||''))return false;
  const parsed=otaFollowup.parseStructuredStatus(text);
  const reply=parsed?otaFollowup.summarizeStructuredStatus(parsed):
    '⚠️ Неверный формат. Используйте только технические значения без IP, паролей или журналов.\n'+
    '/cudy_ota_check native_apk 1.2.10 1.2.11 1.2.11 false\n'+
    '(режим, версия запущенного процесса, версия файла, GitHub, available)';
  if(!reply)return true;
  if(hasRedis()){
    const key='cudy:ota:explain:v1:'+message.chat.id+':'+message.message_thread_id+':'+message.from.id;
    if(!await once(key,20))return true;
  }
  await api('sendMessage',{
    chat_id:message.chat.id,message_thread_id:message.message_thread_id,
    reply_to_message_id:message.message_id,allow_sending_without_reply:false,
    text:reply,disable_notification:true,disable_web_page_preview:true
  },token);
  return true;
}
async function handleOtaDialogue(message,text,token){
  if(!hasRedis() || !message.from?.id || typeof text!=='string' ||
     text.startsWith('/'))return false;
  const fields=otaFollowup.partialTechnicalFields(text);
  if(!fields)return false; // Ordinary chat must never be interpreted as a diagnostic.
  const key='cudy:ota:session:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+message.from.id;
  const raw=await redis(['GET',key]);
  if(typeof raw!=='string')return false;
  let state;
  try {state=JSON.parse(raw);}catch{return false;}
  if(!state || typeof state!=='object' || Array.isArray(state))return false;
  // Store only validated, allowlisted technical fields, no usernames or raw text.
  const collected={};
  for(const name of otaFollowup.FIELD_NAMES){
    if(Object.prototype.hasOwnProperty.call(state,name))collected[name]=state[name];
    if(Object.prototype.hasOwnProperty.call(fields,name))collected[name]=fields[name];
  }
  const answer=otaFollowup.explainPartial(collected);
  if(!answer)return false;
  // Webhook update IDs are already idempotent. Every distinct technical
  // answer must advance the dialogue rather than being lost to a timer.
  await redis(['SET',key,JSON.stringify(collected),'EX','1800']);
  await api('sendMessage',{
    chat_id:message.chat.id,message_thread_id:message.message_thread_id,
    reply_to_message_id:message.message_id,allow_sending_without_reply:false,
    disable_notification:true,disable_web_page_preview:true,text:answer
  },token);
  return true;
}
async function handleOtaFollowup(message, text, token) {
  if(!hasRedis()) return false;
  const adminCommand=otaFollowup.ADMIN_COMMAND.test(text||'');
  const auto=otaFollowup.looksLikeOtaProblem(text);
  if(!adminCommand&&!auto) return false;
  let original=message;
  if(adminCommand){
    // A reply is an explicit selection of a tester's *particular* message.
    // Telegram Bot API does not provide historic group-message search.
    let member;
    try {member=await api('getChatMember',{
      chat_id:message.chat.id,user_id:message.from.id
    },token);}catch{return true;}
    if(!['creator','administrator'].includes(member?.status))return true;
    const cited=message.reply_to_message;
    if(!cited || !Number.isSafeInteger(cited.message_id) ||
        cited.message_id<1 || cited.from?.is_bot ||
        !cited.from?.id ||
        (cited.message_thread_id!=null && cited.message_thread_id!==message.message_thread_id)){
      await problemReply(message,
        '⚠️ Ответьте командой /cudy_ask_update именно на сообщение тестера с проблемой обновления в этой теме.',token);
      return true;
    }
    original=cited;
  }
  if(!Number.isSafeInteger(original.message_id))return true;
  const key=adminCommand
    ? 'cudy:ota:manual:v1:'+message.chat.id+':'+message.message_thread_id+':'+original.message_id
    : 'cudy:ota:auto:v1:'+message.chat.id+':'+message.message_thread_id+':'+message.from.id;
  // Avoid unsolicited repeated pings; one automatic followup per user/week.
  if(!await once(key,adminCommand?86400:604800))return true;
  await api('sendMessage',{
    chat_id:message.chat.id,
    message_thread_id:message.message_thread_id,
    reply_to_message_id:original.message_id,
    allow_sending_without_reply:false,
    disable_notification:true,
    disable_web_page_preview:true,
    text:otaFollowup.QUESTION
  },token);
  // 30-minute numeric-only session bound to the ORIGINAL tester (never admin).
  const session='cudy:ota:session:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+original.from.id;
  await redis(['SET',session,JSON.stringify({}),'EX','1800']);
  return true;
}
async function handleIssueReplyTarget(message,text,token){
  const request=issueReply.command(text);
  if(!request)return false;
  if(!hasRedis())return true;
  let member;
  try {
    member=await api('getChatMember',{
      chat_id:message.chat.id,user_id:message.from.id
    },token);
  }catch{return true;}
  if(!['creator','administrator'].includes(member?.status))return true;
  const key=issueReply.mappingKey(message.chat.id,message.message_thread_id,request.issue);
  if(request.action==='bind_issue'){
    const source=message.reply_to_message;
    if(!issueReply.validMessage(source,message.message_thread_id)){
      await problemReply(message,
        'Ответьте командой /cudy_bind_issue НОМЕР именно на сообщение тестера в этой теме.',token);
      return true;
    }
    // No personal details or message text in storage. Metadata expires.
    await redis(['SET',key,JSON.stringify({
      messageId:source.message_id,testerId:source.from.id
    }),'EX',String(issueReply.TTL)]);
    await problemReply(message,
      '✅ Issue #'+request.issue+' связан с исходным сообщением тестера. '
      +'Привязка действует 30 дней. Команда /cudy_answer_issue '+request.issue
      +' ответит прямо под ним.',token);
    return true;
  }
  const target=issueReply.parseMapping(await redis(['GET',key]));
  if(!target){
    await problemReply(message,
      'Не удалось найти действующую привязку Issue #'+request.issue+
      '. Ответьте /cudy_bind_issue '+request.issue+
      ' на исходное сообщение тестера.',token);
    return true;
  }
  const lock='cudy:issue-reply:lock:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+request.issue+':'+target.messageId;
  if(!await once(lock,7200))return true;
  try{
    await api('sendMessage',{
      chat_id:message.chat.id,
      message_thread_id:message.message_thread_id,
      reply_parameters:{message_id:target.messageId,allow_sending_without_reply:false},
      disable_notification:true,
      link_preview_options:{is_disabled:true},
      text:issueReply.replyText(request.issue)
    },token);
  }catch{
    // Never degrade to a topic-level message when the target was deleted.
    await redis(['DEL',lock]);
    await problemReply(message,
      'Ответ в исходное сообщение не доставлен. Возможно, оно удалено. '
      +'Ничего в общую тему не отправлено.',token);
  }
  return true;
}
async function handleAutonomousTesterReport(message,text,token){
  if(!hasRedis()||!testerIndex.isTesterMessage(message,text))return false;
  const report=n6Followup.combinedTesterReport(text);
  if(!report)return false;
  // Accept either a clear self-contained N6 report, or a response to our
  // existing N6 question. Never guess an unrelated person's message ID.
  const selfIdentified=/(?:netis\s*n6)/iu.test(text);
  if(!selfIdentified&&!testerIndex.isBotPromptReply(message))return false;
  const key='cudy:n6:autonomous-report:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+message.message_id;
  if(!await once(key,testerIndex.TTL_SECONDS))return true;
  try{
    await api('sendMessage',{
      chat_id:message.chat.id,
      message_thread_id:message.message_thread_id,
      reply_parameters:{
        message_id:message.message_id,allow_sending_without_reply:false
      },
      text:n6Followup.combinedReportReply(report),
      disable_notification:true,
      link_preview_options:{is_disabled:true}
    },token);
    return true;
  }catch{
    await redis(['DEL',key]).catch(()=>{});
    return false;
  }
}
async function handleNetisN6Dialogue(message,text,token) {
  if(!hasRedis()||!message.from?.id||
      message.reply_to_message?.from?.is_bot!==true ||
      typeof text!=='string'||text.length<4)return false;
  const sk=n6Followup.sessionKey(message);
  if(!sk)return false;
  let state=n6Followup.readSession(await redis(['GET',sk]));
  // Reconstruct only from a real reply to our previous Netis N6 question.
  // Telegram may deliver the tester's reply after a bot deployment; no
  // historic message search, and never infer a user from a screenshot.
  if(!state && message.reply_to_message?.from?.is_bot===true &&
      (message.reply_to_message.from.username||'').toLowerCase()==='cudyapp' &&
      /Netis N6|MIPSEL/i.test(message.reply_to_message.text||'') &&
      n6Followup.parseRelease(text)){
    state={step:1,prompt:message.reply_to_message.message_id,last:message.reply_to_message.message_id};
  }
  if(!state||!n6Followup.isSessionReply(message,state))return false;
  const combined=n6Followup.combinedTesterReport(text);
  if(combined && state.step===1){
    const key='cudy:n6:combined:v1:'+message.chat.id+':'+
      message.message_thread_id+':'+message.message_id;
    if(!await once(key,n6Followup.SESSION_TTL))return true;
    try{
      await api('sendMessage',{
        chat_id:message.chat.id,
        message_thread_id:message.message_thread_id,
        reply_parameters:{message_id:message.message_id,allow_sending_without_reply:false},
        text:n6Followup.combinedReportReply(combined),
        disable_notification:true,
        link_preview_options:{is_disabled:true}
      },token);
      await redis(['DEL',sk]);
      return true;
    }catch{
      await redis(['DEL',key]).catch(()=>{});
      return false;
    }
  }
  const stage=n6Followup.stageFor(text,state.step);
  if(!stage)return false;
  const key='cudy:n6:step:v2:'+message.chat.id+':'+
    message.message_thread_id+':'+message.message_id;
  if(!await once(key,n6Followup.SESSION_TTL))return true;
  try {
    const release=stage===2?n6Followup.parseRelease(text):null;
    const delivered=await api('sendMessage',{
      chat_id:message.chat.id,
      message_thread_id:message.message_thread_id,
      reply_parameters:{message_id:message.message_id,allow_sending_without_reply:false},
      text:n6Followup.nextQuestion(stage,release),
      disable_notification:true
    },token);
    if(stage===4){
      await redis(['DEL',sk]);
    }else if(Number.isSafeInteger(delivered?.message_id)){
      await redis(['SET',sk,JSON.stringify({
        step:stage,prompt:delivered.message_id,last:message.message_id
      }),'EX',n6Followup.SESSION_TTL]);
    }
    return true;
  }catch{
    await redis(['DEL',key]).catch(()=>{});
    return false;
  }
}
async function handleHistoricNetisN6Reply(message,text,token){
  if(!n6Followup.isAckCommand(text))return false;
  let member;
  try{
    member=await api('getChatMember',{
      chat_id:message.chat.id,user_id:message.from.id
    },token);
  }catch{return true;}
  if(!['administrator','creator'].includes(member?.status))return true;
  const target=message.reply_to_message;
  if(!n6Followup.validTarget(target,message.message_thread_id)){
    await problemReply(message,
      'Ответьте /cudy_ack_n6 непосредственно на исходное сообщение тестера Netis N6, не на сообщение бота.',
      token);
    return true;
  }
  const report=n6Followup.combinedTesterReport(target.text||target.caption||'');
  if(!report){
    await problemReply(message,
      'Не нашёл в исходном сообщении полный отчёт Netis N6 (версия OpenWrt, target, arch и результаты). Не отправлял общий ответ.',
      token);
    return true;
  }
  const key='cudy:n6:historic-ack:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+target.message_id;
  if(hasRedis()&&!await once(key,604800))return true;
  try{
    const delivered=await api('sendMessage',{
      chat_id:message.chat.id,
      message_thread_id:message.message_thread_id,
      reply_parameters:{
        message_id:target.message_id,allow_sending_without_reply:false
      },
      text:n6Followup.combinedReportReply(report),
      disable_notification:false,
      link_preview_options:{is_disabled:true}
    },token);
    // No historical Telegram messages are searched or fabricated. The
    // one-off acknowledgement is bound to the real reply target supplied
    // by Telegram itself, not to an inferred username or guessed ID.
    return !!delivered;
  }catch{
    if(hasRedis())await redis(['DEL',key]).catch(()=>{});
    await problemReply(message,
      'Telegram не принял адресный ответ. Проверьте, не удалено ли сообщение тестера. В общую тему ничего не отправлено.',
      token).catch(()=>{});
    return true;
  }
}
async function handleNetisN6Followup(message,text,token) {
  const admin=n6Followup.isAdminCommand(text);
  const automatic=!admin && n6Followup.isVolunteerReport(text);
  if(!admin && !automatic)return false;
  let target=message;
  if(admin){
    let member;
    try {member=await api('getChatMember',{
      chat_id:message.chat.id,user_id:message.from.id
    },token);}catch{return true;}
    if(!['administrator','creator'].includes(member?.status))return true;
    target=message.reply_to_message;
    if(!n6Followup.validTarget(target,message.message_thread_id)){
      await problemReply(message,
        'Чтобы обратиться к конкретному тестеру, ответьте командой /cudy_ask_n6 на его собственное сообщение с результатами теста Netis N6. На сообщение бота с APK отвечать нельзя.',
        token);
      return true;
    }
  }else if(!n6Followup.validTarget(target,message.message_thread_id)){
    return false;
  }
  // Deduplicate each exact tester message; never use a generic topic message
  // if original is missing. Store only numeric message IDs, not message text.
  const key='cudy:n6:asked:v1:'+message.chat.id+':'+
    message.message_thread_id+':'+target.message_id;
  if(hasRedis() && !await once(key,86400))return true;
  try {
    const delivered=await api('sendMessage',{
      chat_id:message.chat.id,
      message_thread_id:message.message_thread_id,
      reply_parameters:{
        message_id:target.message_id,allow_sending_without_reply:false
      },
      text:n6Followup.QUESTION,
      disable_notification:false,
      link_preview_options:{is_disabled:true}
    },token);
    if(hasRedis() && Number.isSafeInteger(delivered?.message_id)){
      const sk=n6Followup.sessionKey({...target,chat:message.chat,
        message_thread_id:message.message_thread_id});
      if(sk)await redis(['SET',sk,JSON.stringify({
        step:1,prompt:delivered.message_id,last:target.message_id
      }),'EX',n6Followup.SESSION_TTL]).catch(()=>{});
    }
  }catch{
    if(hasRedis())await redis(['DEL',key]).catch(()=>{});
    // No fallback to an unaddressed topic-level message.
    if(admin)await problemReply(message,
      'Не получилось ответить на исходное сообщение тестера. Возможно, оно удалено; вопрос в общую тему не отправлял.',
      token);
  }
  return true;
}
async function problemReply(message, text, token, keyboard) {
  await api('sendMessage', {
    chat_id: message.chat.id, message_thread_id: message.message_thread_id,
    reply_to_message_id: message.message_id,
    disable_notification: true, disable_web_page_preview: true,
    text, ...(keyboard ? {reply_markup: keyboard} : {})
  }, token);
}
async function publishSanitizedIssue(state) {
  // Disabled until the owner configures a dedicated least-privilege GitHub token.
  if (process.env.CUDY_ISSUE_REPORTS_ENABLED !== 'true') return false;
  const token = process.env.CUDY_GITHUB_ISSUE_TOKEN;
  if (!token) return false;
  const report = issueIntake.buildIssue(state);
  if (!report) return false;
  // A public issue is generated solely from whitelisted enums, never user text.
  const response = await fetch('https://api.github.com/repos/stub11/cudy-monitor-pro/issues', {
    method: 'POST',
    headers: {
      'authorization': 'Bearer ' + token,
      'accept': 'application/vnd.github+json',
      'x-github-api-version': '2022-11-28',
      'user-agent': 'cudyapp-sanitized-diagnostics',
      'content-type': 'application/json'
    },
    body: JSON.stringify(report),
    signal: AbortSignal.timeout(6000)
  });
  return response.status === 201;
}
async function handleProblem(message, text, token) {
  if (!hasRedis()) return false;
  // Do not spend a Redis GET for every ordinary group message.
  if (!issueIntake.startsProblem(text) &&
      !/^\/cudy_(?:platform|symptom|tried|report|cancel|describe)/iu.test(String(text).trim())) return false;
  const key = 'cudy:problem:' + message.chat.id + ':' +
    message.message_thread_id + ':' + message.from.id;
  const command = String(text).trim().toLowerCase();
  const activeRaw = await redis(['GET', key]);
  let state = {};
  if (typeof activeRaw === 'string') {
    try { const parsed = JSON.parse(activeRaw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) state = parsed;
    } catch { state = {}; }
  }
  if (/^\/cudy_cancel(?:@cudyapp)?\s*$/u.test(command)) {
    if (!activeRaw) return false;
    await redis(['DEL', key]);
    await problemReply(message, 'Опрос отменён. Никакой отчёт не опубликован.', token);
    return true;
  }
  if (!/^\/cudy_describe(?:@cudyapp)?(?:\s|$)/u.test(command) && issueIntake.startsProblem(text)) {
    await redis(['SET', key, JSON.stringify({}), 'EX', '1800']);
    await problemReply(message, issueIntake.prompt('platform'), token, diagnosticKeyboard('platform'));
    return true;
  }
  if (!activeRaw) return false;
  const step = issueIntake.nextStep(state);
  if (/^\/cudy_describe(?:@cudyapp)?(?:\s|$)/u.test(command) && !step) {
    const raw = String(text).replace(/^\/cudy_describe(?:@Cudyapp)?\s*/iu,'');
    const cleaned = issueIntake.scrubDescription(raw);
    if (!cleaned) {
      await problemReply(message,'Описание слишком короткое или длинное. Нужно 10–1500 символов, без паролей, IP и токенов.\n'+issueIntake.descriptionPrompt(),token);
      return true;
    }
    state.description = cleaned;
    await redis(['SET',key,JSON.stringify(state),'EX','1800']);
    await problemReply(message,'🔎 Проверьте текст, который попадёт в ПУБЛИЧНЫЙ GitHub Issue:\n\n'+
      issueIntake.buildIssue(state).body+'\n\nАвтоматическая очистка может пропустить личные данные. '+
      'Для исправления отправьте /cudy_describe с новым текстом. Для публикации нажмите кнопку ниже.',
      token,diagnosticKeyboard(null,true));
    return true;
  }
  if (/^\/cudy_report(?:@cudyapp)?\s*$/u.test(command) && !step) {
    const report = issueIntake.buildIssue(state);
    if (!report) return true;
    // Always show exact public payload before publication when user opted
    // to attach free-form text. A separate final confirmation is required.
    const expectedDigest = crypto.createHash('sha256').update(report.body).digest('hex');
    if (state.description && state.previewDigest !== expectedDigest) {
      state.previewDigest = expectedDigest;
      await redis(['SET',key,JSON.stringify(state),'EX','1800']);
      await problemReply(message,'🔎 Финальная проверка публичного отчёта:\n\n'+report.body+
        '\nПроверьте текст. Если он безопасен, нажмите «📤 Опубликовать после проверки» ещё раз.',
        token,diagnosticKeyboard(null,true));
      return true;
    }
    if (process.env.CUDY_ISSUE_REPORTS_ENABLED !== 'true' ||
        !process.env.CUDY_GITHUB_ISSUE_TOKEN) {
      await problemReply(message,
        'Отчёт подготовлен, но отправка в GitHub пока не настроена. Данные не переданы. '+
        'Ознакомьтесь с публичным README: https://github.com/stub11/cudy-monitor-pro#readme', token);
      return true;
    }
    // Deduplicate only successful publications. An in-flight lock prevents
    // simultaneous submissions but must be released after GitHub rejects a request.
    const digest = crypto.createHash('sha256').update(JSON.stringify(report)).digest('hex');
    const completedKey = 'cudy:issue-report:sent:v2:' + digest;
    const lockKey = 'cudy:issue-report:lock:v2:' + digest;
    if (await redis(['GET', completedKey])) {
      await redis(['DEL', key]);
      return true;
    }
    if (!await once(lockKey, 60)) {
      // A different consented report of the same category is already processing.
      return true;
    }
    let published = false;
    try {
      published = await publishSanitizedIssue(state);
      if (published) {
        await redis(['SET', completedKey, '1', 'EX', 86400]);
        await redis(['DEL', key]);
      }
    } finally {
      await redis(['DEL', lockKey]);
    }
    if (!published) {
      await problemReply(message, 'Отправить обезличенный отчёт не получилось. '+
        'Попробуйте позднее или сообщите об ошибке через '+
        'https://github.com/stub11/cudy-monitor-pro/issues/new/choose', token);
    }
    return true;
  }
  if (step) {
    const value = issueIntake.option(text,step);
    if (!value) {
      // Ignore unrelated discussion rather than hijacking every user message.
      return /^\/cudy_(?:platform|symptom|tried|report)/u.test(command);
    }
    state[step] = value;
    await redis(['SET', key, JSON.stringify(state), 'EX', '1800']);
    const next = issueIntake.nextStep(state);
    await problemReply(message, next ? issueIntake.prompt(next) :
      issueIntake.summarize(state)+'\n\n'+issueIntake.descriptionPrompt(),
      token,next ? diagnosticKeyboard(next) : diagnosticKeyboard(null,true));
    return true;
  }
  return false;
}
async function handleDiagnosticCallback(callback, token) {
  const m = callback.message;
  if (!m || !targetChat(m.chat) || !targetTopic(m) ||
      !callback.from || callback.from.is_bot || !config.enabled) return;
  const match = /^cd:(platform|symptom|tried|cancel|report|describe):([a-z]+)$/u.exec(
    String(callback.data || ''));
  if (!match) return;
  const step=match[1], value=match[2];
  if (step==='describe' && value==='yes') {
    // This button only displays instructions: text must be submitted explicitly.
    await api('answerCallbackQuery',{callback_query_id:callback.id,
      text:'✍️ Отправьте /cudy_describe и текст одним сообщением',show_alert:true},token);
    return;
  }
  const data = (step==='report' || step==='cancel')
    ? (value==='yes' ? '/cudy_'+step : null)
    : (issueIntake.OPTIONS[step]?.includes(value) ? '/cudy_'+step+' '+value : null);
  if (!data || !hasRedis()) return;
  const userMessage = { ...m, from:callback.from };
  try {
    const accepted=await handleProblem(userMessage,data,token);
    // Always acknowledge so the Telegram client stops displaying its spinner.
    await api('answerCallbackQuery',{
      callback_query_id:callback.id,
      text:accepted?'✅ Принято':'ℹ️ Опрос неактивен. Начните /cudy_problem',
      show_alert:false
    },token);
  } catch {
    try {await api('answerCallbackQuery',{callback_query_id:callback.id,
      text:'Не получилось обработать выбор. Попробуйте ещё раз.',
      show_alert:false},token);}catch{}
  }
}
async function processUpdate(update, token) {
  const message = update.message || update.edited_message;
  if (!message || !targetChat(message.chat) || !targetTopic(message)) return;
  if (!message.from || message.from.is_bot || !config.enabled) return;
  const text = message.text || message.caption || '';
  const named = (message.from.first_name || 'Участник').slice(0, 40);
  // Do not store message contents, only minimal ephemeral counter keys.
  let bad = config.moderation.enabled ? checkMessage(text, config.moderation) : null;
  if (!bad && hasRedis() && config.moderation.enabled && config.moderation.flood.enabled &&
      update.message) {
    const rule = config.moderation.flood;
    const key = 'cudy:flood:v2:' + message.chat.id + ':' +
      message.message_thread_id + ':' + message.from.id;
    try {
      const count = await rollingCounter(key, rule.window_seconds, message.message_id);
      if (count > rule.limit) bad = { reason: 'flood' };
    } catch {
      // Fail open on rate-limit store errors to avoid deleting innocent messages.
    }
  }
  if (bad) {
    // Never moderate group owners or other administrators automatically.
    // If membership cannot be confirmed, fail open instead of deleting.
    try {
      const membership = await api('getChatMember', {
        chat_id: message.chat.id, user_id: message.from.id
      }, token);
      if (!membership || ['creator', 'administrator'].includes(membership.status)) return;
    } catch { return; }
    try {
      await api('deleteMessage', {
        chat_id: message.chat.id, message_id: message.message_id
      }, token);
    } catch {
      // Missing admin permission or already deleted. Do not ban/mute.
      return;
    }
    const reason = bad.reason === 'flood' ? 'не отправляйте много сообщений подряд.' :
      'без мата и оскорблений.';
    try { await warn(message, reason, token, named); } catch { /* best effort */ }
    return;
  }
  // Retain only the latest relevant tester message address, not the text.
  // New updates are indexed automatically; Bot API cannot recover older ones.
  if(update.message&&hasRedis()&&testerIndex.isTesterMessage(message,text)){
    try{
      await redis(['SET',testerIndex.keyFor(message),testerIndex.metadata(message),
        'EX',testerIndex.TTL_SECONDS]);
    }catch{}
  }
  // Optional numeric-only diagnostic: no logs, identifiers, or GitHub posting.
  if(update.message && otaFollowup.STRUCTURED_COMMAND.test(text||'')){
    try {await handleOtaStructuredStatus(message,text,token);}catch{}
    return;
  }
  // Restrict media administration to group admins, in the monitor topic.
  if (update.message && /^\/cudy_media(?:@Cudyapp)?(?:\s|$)/iu.test(text)) {
    try {await manageMedia(message,text,token);}catch{}
    return;
  }
  // Admin-only correlation: link an Issue to a specific tester message and
  // reply to that exact message later, never to an unrelated thread.
  if(update.message && issueReply.command(text)){
    try {await handleIssueReplyTarget(message,text,token);}catch{}
    return;
  }
  // Continue a specific tester's QA only if replying to the latest bot prompt.
  if(update.message && hasRedis()){
    try {if(await handleNetisN6Dialogue(message,text,token))return;}catch{}
  }
  // Full reports receive an immediate personal reply, no admin command.
  if(update.message&&hasRedis()){
    try{if(await handleAutonomousTesterReport(message,text,token))return;}catch{}
  }
  // Explicitly acknowledge an older complete N6 report by replying to it.
  if(update.message){
    try{if(await handleHistoricNetisN6Reply(message,text,token))return;}catch{}
  }
  // Netis N6 QA: an admin replying to one historic tester message uses
  // /cudy_ask_n6, and new explicit N6 test reports get a direct reply.
  if(update.message){
    try {if(await handleNetisN6Followup(message,text,token))return;}catch{}
  }
  // Continue a prior OTA diagnostic after the same tester supplies a short
  // technical value, with a contextual explanation or the next question.
  if(update.message && hasRedis()){
    try {if(await handleOtaDialogue(message,text,token))return;}catch{}
  }
  // Reply directly to the tester's exact message, either when a new OTA
  // complaint is recognized or via an admin's explicit reply to an old one.
  if(update.message && hasRedis()){
    try {
      if(await handleOtaFollowup(message,text,token))return;
    }catch{
      // A failed follow-up must not affect other topic moderation or FAQ.
    }
  }
  // Only process diagnostic intake after moderation and within the target topic.
  if (update.message && hasRedis()) {
    try {
      if (await handleProblem(message, text, token)) return;
    } catch { /* no personal logs, diagnostics fail open */ }
  }
  // Public documentation support precedes humorous reactions. No remote model,
  // no private files, and no README fetching at request time.
  const faqConfig = config.public_faq || {};
  if (update.message && hasRedis() && faqConfig.enabled !== false) {
    const faqResult = answerPublicQuestionDetailed(text);
    if (faqResult) {
      try {
        const faqKey = 'cudy:public-faq:' + message.chat.id + ':' +
          message.message_thread_id + ':' + message.from.id;
        // Prevent identical answers flooding the whole topic when several
        // people ask the same question within a short interval.
        const faqDigest = crypto.createHash('sha256').update(faqResult.text).digest('hex').slice(0, 24);
        const sameAnswerKey = 'cudy:public-faq:shared:' +
          message.chat.id + ':' + message.message_thread_id + ':' + faqDigest;
        // An honest "I do not know" is limited per topic instead of per answer:
        // one unknown reply must never turn into a conversation loop.
        const unknownKey = 'cudy:public-faq:unknown:' + message.chat.id + ':' +
          message.message_thread_id;
        const configured = Number(faqConfig.unknown_cooldown_seconds);
        const unknownCooldown = Number.isFinite(configured) && configured >= 60
          ? Math.min(configured, 3600) : 900;
        const allowed = faqResult.kind === 'unknown'
          ? await once(faqKey, 90) && await once(unknownKey, unknownCooldown)
          : await once(faqKey, 90) && await once(sameAnswerKey, 30);
        if (!allowed) return;
        if (faqResult.kind === 'unknown') {
          // Counter only: no message text, no user identifiers, one day bucket.
          const bucket = new Date().toISOString().slice(0, 10);
          try {
            await redis(['INCR', 'cudy:public-faq:unknown-count:' + bucket]);
            await redis(['EXPIRE', 'cudy:public-faq:unknown-count:' + bucket, 604800]);
          } catch { /* metrics must never block an answer */ }
        }
        await api('sendMessage', {
          chat_id: message.chat.id,
          message_thread_id: message.message_thread_id,
          reply_to_message_id: message.message_id,
          text: faqResult.text,
          disable_notification: true,
          disable_web_page_preview: true
        }, token);
      } catch { /* FAQ errors must not interrupt discussion. */ }
      return;
    }
  }
  if (!update.message || !config.reactions.enabled || !hasRedis()) return;
  const reaction = selectReaction(text, config.reactions.triggers, update.update_id || message.message_id);
  if (!reaction || !allowReaction(update.update_id || message.message_id, token,
      config.reactions.probability ?? 1)) return;
  const throttle = 'cudy:reaction:' + message.chat.id + ':' + message.message_thread_id;
  try {
    if (!await once(throttle, config.reactions.cooldown_seconds)) return;
    // Up to 45% of already eligible reactions may use admin-approved
    // Telegram-hosted media. Otherwise retain approved text response.
    const media = allowReaction(update.update_id || message.message_id, token+'|media', 0.45)
      ? await mediaReaction(message,text,update.update_id || message.message_id,token) : null;
    if (media) {
      try {await react(message,media,token);}
      catch {await react(message,reaction,token);}
    } else if (allowReaction(update.update_id || message.message_id,token+'|native',0.20)) {
      const emoji=nativeEmojiForText(text);
      try {
        if (!emoji) throw Error('No native emoji');
        await api('setMessageReaction',{
          chat_id:message.chat.id,message_id:message.message_id,
          reaction:[{type:'emoji',emoji}],is_big:false
        },token);
      } catch {await react(message,reaction,token);}
    } else {
      await react(message,reaction,token);
    }
  } catch { /* media may be unavailable; never disrupt ordinary chat */ }
}
module.exports = async function handler(req, res) {
  if (req.method !== 'POST') {
    res.statusCode = 405; res.setHeader('Allow', 'POST'); res.end('Method Not Allowed'); return;
  }
  const token = process.env.CUDY_TELEGRAM_BOT_TOKEN;
  if (!token) { res.statusCode = 503; res.end('Not configured'); return; }
  const secret = webhookSecret(token);
  const claimed = req.headers['x-telegram-bot-api-secret-token'];
  if (!equalSecret(claimed, secret)) { res.statusCode = 401; res.end('Unauthorized'); return; }
  const update = req.body;
  if (!update || typeof update !== 'object' || !Number.isSafeInteger(update.update_id)) {
    res.statusCode = 400; res.end('Invalid update'); return;
  }
  if (hasRedis()) {
    try {
      if (!await once('cudy:update:' + update.update_id, 86400)) {
        res.statusCode = 200; res.end('OK'); return;
      }
    } catch {
      res.statusCode = 503; res.end('Storage unavailable'); return;
    }
  }
  try {
    if (update.callback_query) await handleDiagnosticCallback(update.callback_query, token);
    else await processUpdate(update, token);
  } catch {
    // Do not reveal token, messages or update contents in public logs.
    res.statusCode = 503; res.end('Temporary failure'); return;
  }
  res.statusCode = 200; res.end('OK');
};
module.exports._test = { webhookSecret, equalSecret, configuredTopic, targetChat, targetTopic, processUpdate, allowReaction, diagnosticKeyboard, handleDiagnosticCallback, mediaCommand, mediaStoreKey, mediaReaction, nativeEmojiForText, handleOtaFollowup, handleOtaStructuredStatus, handleOtaDialogue, handleIssueReplyTarget, handleNetisN6Followup, handleNetisN6Dialogue, handleHistoricNetisN6Reply, handleAutonomousTesterReport };
