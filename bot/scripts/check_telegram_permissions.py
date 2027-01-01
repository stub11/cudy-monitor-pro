#!/usr/bin/env python3
"""Read-only Telegram bot moderation readiness check. Never print token or chat IDs."""
import json
import os
import sys
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from telegram_release_publisher import require_topic, PublisherError
from register_webhook import validate_url
from urllib.parse import urlencode
from urllib.request import Request, urlopen
from urllib.error import HTTPError

token = os.environ.get("CUDY_TELEGRAM_BOT_TOKEN", "")
if not token:
    print("BLOCKED: Telegram bot secret not available")
    sys.exit(1)
try:
    chat, _topic = require_topic()
    expected_webhook = validate_url(os.environ.get("CUDYAPP_WEBHOOK_URL", ""))
except (PublisherError, ValueError):
    print("BLOCKED: Exact private numeric route and deployment URL configuration required")
    sys.exit(1)

def call(method, params=None):
    url = "https://api.telegram.org/bot" + token + "/" + method
    data = urlencode(params or {}).encode("utf-8")
    try:
        with urlopen(Request(url, data=data, method="POST"), timeout=15) as r:
            payload = json.loads(r.read(30000))
    except HTTPError as e:
        raise RuntimeError("Telegram API returned HTTP " + str(e.code) + " for " + method) from None
    except Exception:
        raise RuntimeError("Telegram API connection failed: " + method) from None
    if not payload.get("ok"):
        raise RuntimeError("Telegram API rejected: " + method)
    return payload["result"]

try:
    me = call("getMe")
    print("Bot identity verified")
    info = call("getWebhookInfo")
    configured = bool(info.get("url"))
    print("Webhook configured:", configured)
    print("Webhook matches configured private deployment:", info.get("url", "") == expected_webhook)
    try:
        chat_info = call("getChat", {"chat_id": chat})
        print("Target chat type:", chat_info.get("type", "unknown"))
        member = call("getChatMember", {"chat_id": chat_info["id"], "user_id": me["id"]})
        state = member.get("status", "unknown")
        delete = state == "creator" or (state == "administrator" and bool(member.get("can_delete_messages")))
        print("Group membership:", state)
        print("Can delete messages:", delete)
        if not delete:
            print("ACTION_REQUIRED: Grant bot minimal administrator right to delete messages")
    except RuntimeError as e:
        print("Group membership could not be verified:", e)
        print("ACTION_REQUIRED: Check bot administrator role and group chat identifier")
    if not configured:
        print("ACTION_REQUIRED: Webhook must be activated AFTER setting Vercel bot token")
except RuntimeError as e:
    print(str(e), file=sys.stderr)
    sys.exit(1)
