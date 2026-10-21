// UI contract for ordinary Vhost MIME request filtering + neutral Docker publish toggle.
'use strict';
const fs = require('node:fs');
const assert = require('node:assert/strict');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const read = file => fs.readFileSync(path.join(root, file), 'utf8');
const editor = read('src/admin/web/vhosts/editor.js');
const core = read('src/admin/web/vhosts/core.js');
const docker = read('src/admin/web/docker.js');
const css = read('src/admin/web/style.css');
const openapi = JSON.parse(read('src/admin/openapi.json'));
for (const language of ['en_US', 'pl_pl']) {
  const keys = JSON.parse(read(`langs/${language}.json`)).translations;
  for (const key of ['vhContentTypeSection', 'vhContentTypeBlock', 'vhContentTypeList', 'vhContentTypeHelp', 'vhContentTypeRequired']) {
    assert.ok(keys[key], `${language}: ${key}`);
  }
}
assert.match(editor, /const mimeFields = subsection\(g, "vhContentTypeSection"\)/);
assert.match(editor, /mimeList\.disabled = !mimeEnabled\.checked/);
assert.match(editor, /content_type_policy: \{ enabled: yes\("content-type-block-enabled"\), blocked:/);
assert.match(core, /content_type_policy: \{ enabled: false, blocked: \[\] \}/);
assert.doesNotMatch(docker, /content-type-block|vhContentType/);
assert.match(css, /\.docker-publish-field\s*\{[^}]*padding: 0;/);
assert.match(css, /\.docker-publish:checked::before\s*\{[^}]*var\(--accent\)/);
assert.doesNotMatch(css.slice(css.indexOf('/* Compact neutral publish switch;'), css.indexOf('.docker-service-quick-actions {')), /var\(--green\)|var\(--pill-live-line\)|999px/);
assert.equal(openapi.info.version, '0.34.6');
assert.equal(openapi.components.schemas.Vhost.properties.content_type_policy.properties.blocked.maxItems, 64);
console.log('Ordinary Vhost Content-Type editor and neutral Docker switch: PASS');
