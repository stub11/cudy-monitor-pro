import sys
sys.dont_write_bytecode=True
import unittest
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from public_privacy_rules import findings, allowed_email, safe_author_email

class PrivacyRules(unittest.TestCase):
    def categories(self,text,path):return {kind for _,kind in findings(text,path)}
    def test_runtime_route_denied_but_synthetic_test_allowed(self):
        fake='-1000000000001'
        self.assertIn('hardcoded non-synthetic forum ID',self.categories('CHAT_ID = "'+fake+'"','bot/config.json'))
        self.assertIn('literal Telegram route/default',self.categories('"topic_id": 4242','bot/config.json'))
        self.assertEqual(self.categories('CHAT_ID = "'+fake+'"','bot/tests/example.test.js'),set())
        self.assertIn('hardcoded non-synthetic forum ID',self.categories('CHAT_ID = "-100'+'9876543210"','bot/tests/example.test.js'))
        self.assertIn('literal Telegram route/default',self.categories('process.env.CHAT_ID || "@synthetic_group"','bot/api/webhook.js'))
    def test_workspace_and_alias_scope(self):
        self.assertIn('private local workspace path',self.categories('D:\\AI\\synthetic','docs/example.md'))
        self.assertIn('private operational deployment URL',self.categories('CUDYAPP_WEBHOOK_URL=https://synthetic-example.vercel.app/api/webhook','bot/scripts/example.py'))
        self.assertEqual(self.categories('CUDYAPP_WEBHOOK_URL: ${{ secrets.CUDYAPP_WEBHOOK_URL }}','bot/scripts/example.py'),set())
    def test_example_email_and_metadata(self):
        self.assertTrue(allowed_email('fixture@example.test','tests/fixture.py','fixture'))
        self.assertFalse(allowed_email('fixture@example.test','README.md','contact'))
        self.assertTrue(allowed_email('fixture@example.test','README.md','example contact'))
        self.assertTrue(safe_author_email('development@local.invalid'))
        self.assertFalse(safe_author_email('someone@example.com'))
