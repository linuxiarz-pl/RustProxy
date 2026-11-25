// Fast policy editor regressions using a DOM. Requires Node.js and jsdom.
// Run: node src/admin/web/tests/policy.dom.test.cjs
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');
const root = path.resolve(__dirname, '../../../..');
const translations = JSON.parse(fs.readFileSync(path.join(root, 'langs/en_US.json'), 'utf8')).translations;
const dom = new JSDOM('<html><body><form id="fixture"><main id="root"></main><button type="submit">Save</button></form></body></html>', { runScripts: 'outside-only', url: 'https://panel.example.test' });
const w = dom.window, d = w.document;
w.structuredClone = structuredClone;
w.t = key => translations[key] || key;
w.el = (tag, text, cls) => { const n = d.createElement(tag); if (text !== undefined) n.textContent = text; if (cls) n.className = cls; return n; };
let dirty = 0, bubbled = 0, calls = [], response = {}, pending = false, resolver;
w.api = async (url, options) => { calls.push({ url, body: options?.body ? JSON.parse(options.body) : null }); if (pending) return new Promise(resolve => { resolver = resolve; }); return structuredClone(response); };
d.getElementById('fixture').addEventListener('input', () => bubbled++);
w.eval(fs.readFileSync(path.join(root, 'src/admin/web/policy.js'), 'utf8'));
const plain = value => JSON.parse(JSON.stringify(value));
const api = w.rustProxyPolicy;
let editor, checks = 0;
const flush = () => new Promise(resolve => setImmediate(resolve));
function mount(value = {}, scope = 'vhost') { dirty = 0; bubbled = 0; calls = []; pending = false; editor = api.create({ value, scope, onChange: () => dirty++ }); d.getElementById('root').replaceChildren(editor.node); }
function button(key, within = editor.node) { const found = [...within.querySelectorAll('button')].find(n => n.textContent === w.t(key)); assert.ok(found, `button ${key}`); return found; }
function control(key, within = editor.node) { const found = [...within.querySelectorAll('input, textarea, select')].find(n => n.getAttribute('aria-label') === w.t(key)); assert.ok(found, `control ${key}`); return found; }
function fill(node, value, event = 'input') { node.value = value; node.dispatchEvent(new w.Event(event, { bubbles: true })); }
async function check(name, fn) { await fn(); checks++; console.log(`ok ${checks} - ${name}`); }
(async () => {
  const original = { acls: { mobile: { fetch: 'req.fhdr(User-Agent)', operator: 'contains', values: ['mobile'], ignore_case: true } }, maps: { devices: { kind: 'exact', entries: [{ key: 'a', value: 'b' }], default: 'fallback', ignore_case: false } }, rules: [
    { id: 'one', name: '<img src=x onerror=alert(1)>', enabled: false, stage: 'request', when: { any: [{ acl: 'mobile' }, { not: { fetch: 'req.fhdr(X-Test)', operator: 'exists', values: [] } }] }, actions: [{ type: 'set_var', name: 'txn.device', value: '%[req.fhdr(User-Agent),lower,map(devices)]' }], stop: true },
    { id: 'two', name: 'Response', enabled: true, stage: 'after_response', when: { all: [] }, actions: [{ type: 'normalize_header', name: 'Vary' }], stop: false }
  ] };
  await check('duplicate and empty header fields are preserved', () => {
    assert.deepEqual(plain(api.headers('Vary: Accept-Encoding\nVary: Accept,Accept-Encoding\nX-Empty:\nX-URL: https://example.test:8443/')), [{ name: 'Vary', value: 'Accept-Encoding' }, { name: 'Vary', value: 'Accept,Accept-Encoding' }, { name: 'X-Empty', value: '' }, { name: 'X-URL', value: 'https://example.test:8443/' }]);
    assert.throws(() => api.headers('not a header'), /Invalid header/);
    assert.throws(() => api.headers(' folded: header'), /Invalid header/);
  });
  await check('opening complex existing settings preserves all values', () => { mount(original); assert.deepEqual(plain(editor.read()), original); assert.equal(editor.node.querySelector('img'), null); });
  await check('reordering rules preserves ACLs, maps, conditions and actions', () => {
    button('policyMoveDown', editor.node.querySelector('.policy-rule-heading')).click();
    assert.deepEqual(plain(editor.read()), { ...original, rules: [original.rules[1], original.rules[0]] });
  });
  await check('raw JSON round trip is lossless and malformed JSON prevents switching/save', () => {
    mount(original); button('policyJson').click(); const raw = editor.node.querySelector('.policy-raw textarea');
    assert.deepEqual(plain(editor.read()), original); fill(raw, '{broken'); assert.throws(() => editor.read());
    button('policyVisual').click(); assert.equal(editor.node.querySelector('.policy-raw').hidden, false);
    fill(raw, JSON.stringify(original)); button('policyVisual').click(); assert.deepEqual(plain(editor.read()), original);
  });
  await check('editing nested condition JSON is never discarded by reorder', () => {
    mount(original); const condition = editor.node.querySelector('.policy-conditions textarea'); fill(condition, '{broken');
    button('policyMoveDown', editor.node.querySelector('.policy-rule-heading')).click(); assert.throws(() => editor.read());
    assert.equal(editor.node.querySelector('.policy-rule').dataset.ruleId, 'one');
    fill(condition, JSON.stringify({ acl: 'mobile' })); button('policyMoveDown', editor.node.querySelector('.policy-rule-heading')).click();
    assert.deepEqual(plain(editor.read().rules[1].when), { acl: 'mobile' });
  });
  await check('first OR condition replaces the empty default group', () => {
    mount(); button('policyAddRule').click(); const conditions = editor.node.querySelector('.policy-conditions');
    fill(control('policyCombine', conditions), 'any', 'change'); button('policyAddCondition', conditions).click();
    const expression = plain(editor.read().rules[0].when); assert.equal(expression.any.length, 1); assert.equal(expression.any[0].fetch, 'res.fhdr(Vary)');
  });
  await check('presets encode full-field count and final Vary normalization', () => {
    mount(); button('policyPresetVary').click(); button('policyPresetNormalize').click();
    const rules = editor.read().rules; assert.equal(rules[0].stage, 'backend_response'); assert.equal(rules[0].when.all.length, 3);
    assert.deepEqual(plain(rules[0].when.all[0]), { fetch: 'res.fhdr_cnt(Vary)', operator: 'eq', values: ['2'] });
    assert.deepEqual(plain(rules[1].actions), [{ type: 'normalize_header', name: 'Vary' }]); assert.equal(rules[1].stage, 'after_response');
  });
  await check('import requires review and explicit add; existing rules are retained', async () => {
    mount(original); response = { policy: { rules: [{ ...original.rules[1], id: 'one' }] }, warnings: [] };
    fill(control('policyHaproxySource'), 'http-after-response normalize-header Vary'); button('policyImportPreview').click(); await flush();
    assert.deepEqual(plain(editor.read()), original); assert.equal(dirty, 0);
    button('policyImportAdd').click(); const result = editor.read(); assert.equal(result.rules.length, 3); assert.equal(result.rules[2].id, 'imported-1');
    assert.deepEqual(plain(result.acls), original.acls); assert.deepEqual(calls.map(c => c.url), ['/api/policy/import-haproxy']);
  });
  await check('name collisions reject imports atomically and special keys remain data', () => {
    assert.throws(() => api.mergeImports(original, { acls: { mobile: { all: [] } }, rules: [{ id: 'bad', actions: [] }] }), /mobile/);
    const special = api.mergeImports({}, JSON.parse('{"acls":{"__proto__":{"all":[]}},"rules":[]}'));
    assert.equal(Object.hasOwn(special.acls, '__proto__'), true); assert.equal(Object.getPrototypeOf(special.acls), Object.prototype);
    assert.equal(editor.read().rules.length, 3);
  });
  await check('source edits invalidate a pending import preview', async () => {
    mount(); response = { policy: { rules: [original.rules[1]] }, warnings: [] };
    fill(control('policyHaproxySource'), 'source'); button('policyImportPreview').click(); await flush();
    assert.equal(button('policyImportAdd').disabled, false); fill(control('policyHaproxySource'), 'modified'); assert.equal(button('policyImportAdd').disabled, true);
    assert.equal(editor.read().rules.length, 0);
  });
  await check('server tester receives duplicate headers and renders trace as text', async () => {
    mount({ rules: [original.rules[1]] });
    response = { request: { headers: [{ name: 'X-Unsafe', value: '<script>throw Error(1)</script>' }] }, response: { status: 200, headers: [{ name: 'Vary', value: 'Accept-Encoding, Accept' }] }, trace: [{ rule: 'two', stage: 'after_response', matched: true, actions: ['normalize_header'], warnings: [] }], variables: {} };
    button('policyRunTest').click(); await flush();
    assert.equal(calls[0].url, '/api/policy/test'); assert.equal(calls[0].body.stage, 'after_response');
    assert.deepEqual(calls[0].body.response.headers, [{ name: 'Vary', value: 'Accept-Encoding' }, { name: 'Vary', value: 'Accept,Accept-Encoding' }]);
    assert.equal(editor.node.querySelectorAll('.policy-trace tbody tr').length, 1); assert.equal(editor.node.querySelector('.policy-test-output script'), null);
    assert.match(editor.node.querySelector('.policy-test-output').textContent, /<script>/);
  });
  await check('tester inputs neither dirty nor invalidate the enclosing config form', async () => {
    mount(); fill(control('policyVariables'), 'malformed'); button('policyRunTest').click(); await flush();
    assert.equal(dirty, 0); assert.equal(bubbled, 0); assert.equal(control('policyVariables').form, null); assert.equal(d.getElementById('fixture').checkValidity(), true);
  });
  await check('pre_route is unavailable and rejected in a location draft', () => {
    mount({}, 'location'); assert.equal(editor.node.querySelector('.policy-tester option[value="pre_route"]'), null);
    button('policyJson').click(); fill(editor.node.querySelector('.policy-raw textarea'), JSON.stringify({ rules: [{ id: 'bad', stage: 'pre_route', actions: [] }] }));
    assert.throws(() => editor.read(), /pre_route/);
  });
  await check('return and redirect are selectable only after request access checks', () => {
    mount({ rules: [{ id: 'terminal', stage: 'pre_route', actions: [{ type: 'return', status: 200, body: 'existing draft' }] }] });
    const action = control('policyAction', editor.node.querySelector('.policy-action'));
    for (const type of ['return', 'redirect']) assert.equal(action.querySelector(`option[value="${type}"]`).disabled, true);
    assert.equal(action.querySelector('option[value="deny"]').disabled, false);
    assert.equal(editor.read().rules[0].actions[0].body, 'existing draft');
    fill(control('policyStage', editor.node.querySelector('.policy-rule')), 'request', 'change');
    for (const type of ['return', 'redirect']) assert.equal(action.querySelector(`option[value="${type}"]`).disabled, false);
    assert.equal(editor.read().rules[0].actions[0].body, 'existing draft');
  });
  await check('in-flight test result is discarded when inputs change', async () => {
    mount({ rules: [original.rules[1]] }); pending = true; button('policyRunTest').click(); await flush();
    fill(control('policyHost'), 'changed.example'); resolver({ trace: [] }); await flush();
    assert.match(editor.node.querySelector('.policy-test-output').textContent, /changed during evaluation/); pending = false;
  });
  await check('live counters use a read-only saved-config request and do not dirty drafts', async () => {
    mount(); response = { revision: 7, scopes: [{ scope: 'vhost', vhost: 'site-a', rules: [{ id: 'vary', stage: 'after_response', matches: 32, errors: 1 }] }] };
    button('policyRefreshCounters').click(); await flush();
    assert.deepEqual(calls, [{ url: '/api/policy/stats', body: null }]); assert.equal(dirty, 0);
    const output = editor.node.querySelector('.policy-counter-scroll').textContent; assert.match(output, /7/); assert.match(output, /site-a/); assert.match(output, /32/);
    assert.equal(editor.read().rules.length, 0);
  });
  await check('separate editor instances keep separate drafts', () => {
    const first = api.create({ value: original }), second = api.create({ value: { rules: [original.rules[1]] } });
    button('policyAddRule', first.node).click(); assert.equal(first.read().rules.length, 3); assert.equal(second.read().rules.length, 1); assert.equal(original.rules.length, 2);
  });
  console.log(`PASS: ${checks} DOM policy editor regression checks`); dom.window.close();
})().catch(error => { console.error(error); dom.window.close(); process.exitCode = 1; });
