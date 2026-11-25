// Component regression tests. Requires Node.js and Playwright Chromium.
// Run: node src/admin/web/tests/policy.test.cjs
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium } = require('playwright');
const root = path.resolve(__dirname, '../../../..');
const policyFile = path.join(root, 'src/admin/web/policy.js');
const translations = JSON.parse(fs.readFileSync(path.join(root, 'langs/en_US.json'), 'utf8')).translations;
let checks = 0;
async function check(name, fn) { await fn(); checks++; console.log(`ok ${checks} - ${name}`); }
(async () => {
  const browser = await chromium.launch({ headless: true, ...(process.env.POLICY_TEST_CHROMIUM ? { executablePath: process.env.POLICY_TEST_CHROMIUM } : {}) });
  try {
    const page = await browser.newPage({ viewport: { width: 1180, height: 900 } });
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setContent('<html><body style="margin:20px"><form id="fixture"><div id="root"></div><button type="submit">Save</button></form></body></html>');
    await page.evaluate(translations => {
      window.translations = translations;
      window.t = key => translations[key] || key;
      window.el = (tag, text, cls) => { const node = document.createElement(tag); if (text !== undefined) node.textContent = text; if (cls) node.className = cls; return node; };
      window.changed = 0; window.parentChanged = 0; window.calls = [];
      document.getElementById('fixture').addEventListener('input', () => window.parentChanged++);
      window.api = async (url, options) => { const body = options?.body ? JSON.parse(options.body) : null; window.calls.push({ url, body }); if (window.pendingApi) return new Promise(resolve => { window.resolveApi = resolve; }); return structuredClone(window.apiResult || {}); };
    }, translations);
    for (const file of ['00-tokens.css', '10-base.css', '55-policy.css']) await page.addStyleTag({ path: path.join(root, 'src/admin/web/css', file) });
    await page.addScriptTag({ path: policyFile });
    const mount = async (value = {}, scope = 'vhost') => page.evaluate(({ value, scope }) => {
      window.changed = 0; window.parentChanged = 0; window.calls = [];
      window.editor = window.rustProxyPolicy.create({ value, scope, onChange: () => window.changed++ });
      document.getElementById('root').replaceChildren(window.editor.node);
    }, { value, scope });
    await check('header parser preserves repeated fields and empty values', async () => {
      const values = await page.evaluate(() => window.rustProxyPolicy.headers('Vary: Accept-Encoding\nVary: Accept,Accept-Encoding\nX-Empty:\nX-URL: https://example.test:8443/'));
      assert.deepEqual(values, [{ name: 'Vary', value: 'Accept-Encoding' }, { name: 'Vary', value: 'Accept,Accept-Encoding' }, { name: 'X-Empty', value: '' }, { name: 'X-URL', value: 'https://example.test:8443/' }]);
      assert.equal(await page.evaluate(() => { try { window.rustProxyPolicy.headers('not a header'); return false; } catch { return true; } }), true);
    });
    const original = { acls: { mobile: { fetch: 'req.fhdr(User-Agent)', operator: 'contains', values: ['mobile'], ignore_case: true } }, maps: { devices: { kind: 'exact', entries: [{ key: 'a', value: 'b' }], default: 'fallback', ignore_case: false } }, rules: [
      { id: 'one', name: '<img src=x onerror=alert(1)>', enabled: false, stage: 'request', when: { any: [{ acl: 'mobile' }, { not: { fetch: 'req.fhdr(X-Test)', operator: 'exists', values: [] } }] }, actions: [{ type: 'set_var', name: 'txn.device', value: '%[req.fhdr(User-Agent),lower,map(devices)]' }], stop: true },
      { id: 'two', name: 'Response', enabled: true, stage: 'after_response', when: { all: [] }, actions: [{ type: 'normalize_header', name: 'Vary' }], stop: false }
    ] };
    await check('complex rules, ACLs and maps survive opening and reading', async () => {
      await mount(original); assert.deepEqual(await page.evaluate(() => window.editor.read()), original);
      assert.equal(await page.locator('img').count(), 0);
    });
    await check('rule reorder preserves every condition, action and definition', async () => {
      await page.locator('.policy-rule').first().locator('.policy-rule-heading').getByRole('button', { name: 'Move down', exact: true }).click();
      const value = await page.evaluate(() => window.editor.read());
      assert.deepEqual(value, { ...original, rules: [original.rules[1], original.rules[0]] });
    });
    await check('raw/visual round trip is lossless and invalid raw JSON blocks reading', async () => {
      await mount(original); await page.getByRole('button', { name: 'Policy JSON', exact: true }).click();
      assert.deepEqual(await page.evaluate(() => window.editor.read()), original);
      await page.locator('.policy-raw textarea').fill('{broken');
      assert.equal(await page.evaluate(() => { try { window.editor.read(); return false; } catch { return true; } }), true);
      await page.getByRole('button', { name: 'Rule builder', exact: true }).click();
      assert.equal(await page.locator('.policy-raw').isVisible(), true);
      await page.locator('.policy-raw textarea').fill(JSON.stringify(original));
      await page.getByRole('button', { name: 'Rule builder', exact: true }).click();
      assert.deepEqual(await page.evaluate(() => window.editor.read()), original);
    });
    await check('Vary preset keeps field-count and separate full-field conditions', async () => {
      await mount(); await page.getByRole('button', { name: 'Fix duplicate Vary (exact match)', exact: true }).click();
      const rule = await page.evaluate(() => window.editor.read().rules[0]);
      assert.equal(rule.stage, 'backend_response'); assert.equal(rule.when.all.length, 3);
      assert.deepEqual(rule.when.all[0], { fetch: 'res.fhdr_cnt(Vary)', operator: 'eq', values: ['2'] });
      assert.deepEqual(rule.actions, [{ type: 'set_header', name: 'Vary', value: 'Accept, Accept-Encoding' }]);
      await page.getByRole('button', { name: 'Normalize Vary (preserve dimensions)', exact: true }).click();
      assert.deepEqual(await page.evaluate(() => window.editor.read().rules[1].actions), [{ type: 'normalize_header', name: 'Vary' }]);
    });
    await check('import preview never silently activates or replaces existing rules', async () => {
      await mount(original); await page.locator('.policy-import > summary').click();
      const incoming = { acls: {}, maps: {}, rules: [{ ...original.rules[1], id: 'one' }] };
      await page.evaluate(policy => { window.apiResult = { policy, warnings: [] }; }, incoming);
      await page.getByLabel('HAProxy source', { exact: true }).fill('http-after-response normalize-header Vary');
      await page.getByRole('button', { name: 'Validate and preview import', exact: true }).click();
      assert.deepEqual(await page.evaluate(() => window.editor.read()), original);
      await page.getByRole('button', { name: 'Add imported rules to draft', exact: true }).click();
      const value = await page.evaluate(() => window.editor.read());
      assert.equal(value.rules.length, 3); assert.equal(value.rules[2].id, 'imported-1'); assert.deepEqual(value.acls, original.acls);
      assert.deepEqual(await page.evaluate(() => window.calls.map(call => call.url)), ['/api/policy/import-haproxy']);
    });
    await check('conflicting ACL imports are rejected atomically', async () => {
      const value = await page.evaluate(original => {
        try { window.rustProxyPolicy.mergeImports(original, { acls: { mobile: { all: [] } }, rules: [{ id: 'unsafe', actions: [] }] }); return null; }
        catch (error) { return error.message; }
      }, original);
      assert.match(value, /mobile/);
      assert.equal(await page.evaluate(() => window.editor.read().rules.length), 3);
    });
    await check('tester uses server API and preserves duplicate request/response fields', async () => {
      await mount({ rules: [original.rules[1]] }); await page.locator('.policy-tester > summary').click();
      const response = { request: { headers: [{ name: 'X-Unsafe', value: '<script>throw Error(1)</script>' }] }, response: { status: 200, headers: [{ name: 'Vary', value: 'Accept-Encoding, Accept' }] }, trace: [{ rule: 'two', stage: 'after_response', matched: true, actions: ['normalize_header'], warnings: [] }], variables: {}, cache: {} };
      await page.evaluate(response => { window.apiResult = response; }, response);
      await page.getByRole('button', { name: 'Run test', exact: true }).click();
      const calls = await page.evaluate(() => window.calls); assert.equal(calls[0].url, '/api/policy/test');
      assert.deepEqual(calls[0].body.response.headers, [{ name: 'Vary', value: 'Accept-Encoding' }, { name: 'Vary', value: 'Accept,Accept-Encoding' }]);
      assert.equal(calls[0].body.stage, 'after_response'); assert.equal(await page.locator('.policy-trace tbody tr').count(), 1);
      assert.match(await page.locator('.policy-test-output').innerText(), /<script>/); assert.equal(await page.locator('.policy-test-output script').count(), 0);
    });
    await check('tester inputs do not dirty or invalidate the configuration form', async () => {
      await mount(); await page.locator('.policy-tester > summary').click();
      await page.getByLabel('Transaction variables (JSON string values)', { exact: true }).fill('malformed');
      await page.getByRole('button', { name: 'Run test', exact: true }).click();
      assert.equal(await page.evaluate(() => window.changed), 0); assert.equal(await page.evaluate(() => window.parentChanged), 0);
      assert.equal(await page.evaluate(() => document.getElementById('fixture').checkValidity()), true);
    });
    await check('location editor excludes pre_route and refuses raw configuration using it', async () => {
      await mount({}, 'location');
      assert.equal(await page.locator('.policy-tester option[value="pre_route"]').count(), 0);
      await page.getByRole('button', { name: 'Policy JSON', exact: true }).click();
      await page.locator('.policy-raw textarea').fill(JSON.stringify({ rules: [{ id: 'bad', stage: 'pre_route', actions: [] }] }));
      assert.match(await page.evaluate(() => { try { window.editor.read(); return ''; } catch (error) { return error.message; } }), /pre_route/);
    });
    await check('asynchronous tester rejects stale results after input changes', async () => {
      await mount({ rules: [original.rules[1]] }); await page.locator('.policy-tester > summary').click();
      await page.evaluate(() => { window.pendingApi = true; });
      await page.getByRole('button', { name: 'Run test', exact: true }).click();
      await page.getByLabel('Host', { exact: true }).fill('different.example');
      await page.evaluate(() => { window.pendingApi = false; window.resolveApi({ trace: [] }); });
      await page.getByText('The draft or test input changed during evaluation. Run the test again.', { exact: true }).waitFor();
    });
    await check('responsive policy editor remains within the viewport', async () => {
      await mount({ rules: [original.rules[1]] });
      await page.setViewportSize({ width: 390, height: 850 });
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= 390), true);
      if (process.env.POLICY_TEST_SCREENSHOT) await page.screenshot({ path: process.env.POLICY_TEST_SCREENSHOT, fullPage: true });
    });
    assert.deepEqual(errors, []); console.log(`PASS: ${checks} policy editor regression checks`);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
