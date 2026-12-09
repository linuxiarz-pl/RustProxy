#!/usr/bin/env python3
"""Dependency-free checks for screenshot fixtures and the entire OpenAPI surface.

    python3 -m unittest discover -s tools/screenshots -p 'test_*.py'
"""
from __future__ import annotations

from copy import deepcopy
import json
from pathlib import Path
import unittest
from urllib.parse import urlencode

from mock_server import ASSETS, MockData
from fixtures import ROOT, PREFS


class ScreenshotMockTests(unittest.TestCase):
    def setUp(self):
        self.mock = MockData()

    def test_scale_and_theme_are_explicit(self):
        response, prefs = self.mock.reply('GET','/api/preferences',None)
        self.assertEqual(response,200)
        self.assertEqual(prefs['ui_scale'],90)
        self.assertEqual(prefs['theme'],'dark')
        self.assertIn('chart_style',prefs)

    def test_every_openapi_operation_has_a_local_mock(self):
        spec = json.loads((ROOT/'src/admin/openapi.json').read_text('utf-8'))
        operations = 0
        for path, definitions in spec['paths'].items():
            for method, definition in definitions.items():
                if method not in ('get','put','patch','post','delete'): continue
                concrete = path
                for param in definition.get('parameters',[]):
                    if param.get('in') == 'path':
                        concrete = concrete.replace('{'+param['name']+'}', 'mock-item')
                # Isolate all mutations: each operation starts from its own
                # deterministic fixture state (no state bleeding across tests).
                data = MockData()
                with self.subTest(method=method,path=path):
                    status, payload = data.reply(method.upper(),concrete,{})
                    self.assertLess(status,400, f'No mock: {method} {path}: {payload}')
                operations += 1
        self.assertGreaterEqual(operations,80)

    def test_changes_are_isolated_from_source_fixtures(self):
        status, original = self.mock.reply('GET','/api/config',None)
        self.assertEqual(status,200)
        draft = deepcopy(original['config'])
        draft['vhosts'][0]['id'] = 'edited-mock-host'
        self.assertEqual(self.mock.reply('PUT','/api/config',{'config':draft})[0],200)
        changed = self.mock.reply('GET','/api/config',None)[1]
        self.assertEqual(changed['config']['vhosts'][0]['id'], 'edited-mock-host')
        self.assertGreater(changed['revision'], original['revision'])
        other = MockData().reply('GET','/api/config',None)[1]
        self.assertNotEqual(other['config']['vhosts'][0]['id'],'edited-mock-host')

    def test_traffic_logs_docker_and_metrics_are_populated(self):
        for path in ['/api/traffic','/api/logs','/api/docker','/api/cache',
                     '/api/metrics/local/history?range=1h',
                     '/api/metrics/local/catalog', '/api/metrics/local/entities',
                     '/api/status']:
            with self.subTest(path=path):
                status, payload = self.mock.reply('GET',path,None)
                self.assertEqual(status,200)
                self.assertIsInstance(payload,dict)
                self.assertTrue(payload)

    def test_unknown_api_routes_fail_closed(self):
        status, response = self.mock.reply('GET','/api/not-an-endpoint',None)
        self.assertEqual(status,501)
        self.assertIn('mock.unimplemented',response['error'])

    def test_docs_bundle_is_available_offline(self):
        for path in ('/assets/langs.json','/docs/content.json','/docs/openapi.json'):
            self.assertIn(path,ASSETS)
            status, payload = self.mock.reply('GET',path,None)
            self.assertEqual(status,200)
            self.assertIsInstance(payload,dict)


if __name__ == '__main__':
    unittest.main()
