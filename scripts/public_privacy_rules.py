"""Additional low-noise publication checks. Do not output candidate values."""
from __future__ import annotations
import re
from pathlib import PurePosixPath

FORUM = re.compile(r"(?<![\d-])-100\d{7,15}(?!\d)")
# A single recognizable reserved test family, never a production default.
SYNTHETIC_FORUM = re.compile(r"^-100" + "0" * 9 + r"[0-9]$")
ROUTE_LITERAL = re.compile(r"(?i)\b(?:chat_id|topic_id|message_thread_id|chat_username|telegram_chat_id|telegram_topic_id|group_id|topic)\b[\"']?\s*[:=]\s*[\"']?(?:-?\d{2,16}\b|@[a-z][a-z0-9_]{3,})")
USERNAME_DEFAULT = re.compile(r"(?i)(?:CUDY_TELEGRAM_CHAT_ID|CHAT_ID)[\"']?\s*(?:\|\||,)\s*[\"']@[a-z][a-z0-9_]{3,}[\"']")
WORKSPACE_PATH = re.compile(r"(?i)(?:\b[A-Z]:[\\/]+(?:Users[\\/]+[^\s\"'`]+|AI(?:[\\/]+|\s+work\b|\b))|/workspace/(?:shared|scratch)(?:/|\b)|/home/[a-zA-Z0-9_.-]+(?:/|\b)|/Users/[a-zA-Z0-9_.-]+(?:/|\b))")
DEPLOY_ALIAS = re.compile(r"https://[a-z0-9-]+\.(?:vercel\.app|chatgpt\.site)(?:/[^\s\"']*)?", re.I)
PHONE = re.compile(r"(?<!\w)\+\d[\d ()-]{8,}\d(?!\w)")
MAC = re.compile(r"(?<![\da-fA-F])(?:[\da-fA-F]{2}[:-]){5}[\da-fA-F]{2}(?![\da-fA-F])")
LONG_SECRET = re.compile(r"(?i)\b[A-Z_]*(?:TOKEN|SECRET|PASSWORD|API_KEY)[A-Z_]*\s*[:=]\s*[\"'][A-Za-z0-9_+./=-]{20,}[\"']")
TELEGRAM_TOKEN = re.compile(r"(?<!\d)\d{6,12}:[A-Za-z0-9_-]{28,}")
JWT = re.compile(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b")
EXAMPLE = re.compile(r"\b(?:example|fixture|synthetic|mock|dummy)\b|пример|синтет",re.I)

def fixture_file(relative:str)->bool:
    parts=PurePosixPath(relative).parts
    return 'tests' in parts or 'fixtures' in parts or PurePosixPath(relative).name.startswith('test_') or relative.endswith('.test.js')

def allowed_email(value:str,relative:str,line:str)->bool:
    low=value.lower()
    if low.endswith('@users.noreply.github.com') or low in {'noreply@github.com','no-reply@github.com'}:return True
    local,_,domain=low.partition('@')
    return (fixture_file(relative) or bool(EXAMPLE.search(line))) and (domain in {'example.com','example.org','example.net','localhost'} or domain.endswith(('.invalid','.test')) or domain=="localhost")

def safe_author_email(value:str)->bool:
    low=value.strip().lower();_,_,domain=low.partition('@')
    return bool(domain) and (low.endswith('@users.noreply.github.com') or low in {'noreply@github.com','no-reply@github.com'} or domain.endswith(('.invalid','.test')) or domain=="localhost")

def findings(content:str,relative:str):
    fixture=fixture_file(relative)
    operational=relative.startswith(('bot/','scripts/','.github/workflows/'))
    for number,line in enumerate(content.splitlines(),1):
        categories=set()
        for hit in FORUM.finditer(line):
            if not (fixture and SYNTHETIC_FORUM.fullmatch(hit.group(0))):categories.add('hardcoded non-synthetic forum ID')
        if operational and not fixture and (ROUTE_LITERAL.search(line) or USERNAME_DEFAULT.search(line)):
            categories.add('literal Telegram route/default')
        if not fixture and WORKSPACE_PATH.search(line):categories.add('private local workspace path')
        if not fixture and DEPLOY_ALIAS.search(line) and (operational or '.chatgpt.site' in line):categories.add('private operational deployment URL')
        if not fixture and PHONE.search(line):categories.add('possible personal phone')
        # Rust tests are in the main source file. Do not exempt arbitrary runtime
        # values: only explicit example lines and recognized generic MAC shapes.
        for hit in MAC.finditer(line):
            parts=hit.group(0).lower().replace('-',':').split(':')
            obvious=parts in [['00','11','22','33','44','55'],['aa','bb','cc','dd','ee','ff']] or len(set(parts))==1
            if not fixture and not obvious and not EXAMPLE.search(line):categories.add('MAC address requires review')
        if TELEGRAM_TOKEN.search(line):categories.add('possible Telegram credential')
        if JWT.search(line):categories.add('possible JWT credential')
        if LONG_SECRET.search(line) and not fixture:categories.add('possible hardcoded credential')
        for category in sorted(categories):yield number,category
