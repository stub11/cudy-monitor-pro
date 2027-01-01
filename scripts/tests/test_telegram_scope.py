import os,sys,unittest
from pathlib import Path
from unittest.mock import patch
sys.dont_write_bytecode=True
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from telegram_release_publisher import require_topic,PublisherError

class StrictConfiguredRoute(unittest.TestCase):
    def test_explicit_private_route_and_mismatches(self):
        scope={'CUDY_TELEGRAM_CHAT_ID':'-1000000000001','CUDY_TELEGRAM_TOPIC_ID':'4242'}
        with patch.dict(os.environ,scope,clear=True):
            self.assertEqual(require_topic(),('-1000000000001',4242))
            with self.assertRaises(PublisherError):require_topic('-1000000000002',4242)
            with self.assertRaises(PublisherError):require_topic('-1000000000001',999)
        for chat,topic in [('', '4242'),('@fixture_forum','4242'),('-1000000000001',''),('-1000000000001','invalid'),('-1000000000001','0')]:
            with patch.dict(os.environ,{'CUDY_TELEGRAM_CHAT_ID':chat,'CUDY_TELEGRAM_TOPIC_ID':topic},clear=True):
                with self.assertRaises(PublisherError):require_topic()
    def test_legacy_alias_conflicts_fail_closed(self):
        scope={'CUDY_TELEGRAM_CHAT_ID':'-1000000000001','CUDY_TELEGRAM_TOPIC_ID':'4242'}
        for alias in ({'CHAT_ID':'-1000000000002'},{'TOPIC_ID':'4243'},
                      {'CHAT_ID':'@fixture_forum'},{'TOPIC_ID':'04242'}):
            with patch.dict(os.environ,{**scope,**alias},clear=True):
                with self.assertRaises(PublisherError):require_topic()
                with self.assertRaises(PublisherError):require_topic(scope['CUDY_TELEGRAM_CHAT_ID'],4242)
        for alias in ({'CHAT_ID':' ','TOPIC_ID':''},
                      {'CHAT_ID':scope['CUDY_TELEGRAM_CHAT_ID'],'TOPIC_ID':scope['CUDY_TELEGRAM_TOPIC_ID']}):
            with patch.dict(os.environ,{**scope,**alias},clear=True):
                self.assertEqual(require_topic(),(scope['CUDY_TELEGRAM_CHAT_ID'],4242))
        with patch.dict(os.environ,{'CHAT_ID':scope['CUDY_TELEGRAM_CHAT_ID'],'TOPIC_ID':'4242'},clear=True):
            with self.assertRaises(PublisherError):require_topic()
    def test_read_only_permission_workflow_interpolation(self):
        root=Path(__file__).resolve().parents[2]
        text=(root/'.github/workflows/cudyapp-permissions.yml').read_text()
        self.assertIn('CUDY_TELEGRAM_CHAT_ID: ${{ secrets.CUDY_TELEGRAM_CHAT_ID }}',text)
        self.assertNotIn('CUDY_TELEGRAM_CHAT_ID: \\$',text)
        self.assertIn('python bot/scripts/check_telegram_permissions.py',text)
        self.assertNotIn('register_webhook.py',text)
