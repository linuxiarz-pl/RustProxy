#!/usr/bin/env node
// 0.29.7 origin error-page interception form roundtrip and input validation.
// Browser DOM is simulated; this is NOT a Rust/protocol integration test.
import fs from 'node:fs';
import vm from 'node:vm';

const source = fs.readFileSync('src/admin/web/management.js', 'utf8');
const start = source.indexOf('  function vhostEditor(');
const end = source.indexOf('  let global = null;', start);
if (start === -1 || end <= start) throw new Error('Missing current vhost pages form');
const codes = [400,401,403,404,408,413,429,500,502,503,504];
const check = (valid, message) => { if (!valid) throw new Error(message); };
class Element {
  constructor(tag='div', text='') {
    this.tag = tag;
    this.textContent = text;
    this.value = '';
    this.checked = false;
    this.disabled = false;
    this.children = [];
    this.listeners = new Map();
  }
  append(...nodes) { this.children.push(...nodes); }
  addEventListener(name, callback) { this.listeners.set(name, callback); }
  dispatch(name) { this.listeners.get(name)?.(); }
}
const el = (tag, text) => new Element(tag, text);
const label = (tag, key) => new Element(tag, key);
const pageEditor = (parent, label, initial) => { parent.append(el('div', label)); return {read:()=>initial||null}; };
const errorsEditor = (parent, initial) => { parent.append(el('div')); return {read:()=>initial||{}}; };
const context = {
  pageEditor, errorsEditor, el, label, codes,
  document: { createElement: tag => el(tag) },
  t: key => key,
};
vm.createContext(context);
vm.runInContext(`${source.slice(start,end)}\nthis.makeEditor = vhostEditor;`,context);
const build = values => {
  const parent = el('div');
  const editor = context.makeEditor(parent, values);
  const section = parent.children[2];
  check(section.tag === 'section', 'Missing origin interception section');
  const input = section.children[0].children[0];
  const statuses = section.children[1].children[1];
  return {editor, input, statuses, section};
};
const prior = build({});
check(!prior.input.checked && prior.statuses.disabled, 'Interception must default off');
check(JSON.stringify(prior.editor.read().intercept_statuses) === '[]', 'Old config must remain unchanged');
prior.input.checked = true; prior.input.dispatch('change');
check(!prior.statuses.disabled, 'Status list must enable with checkbox');
check(JSON.stringify(prior.editor.read().intercept_statuses) === '[404]', 'Default status must be HTTP 404');
prior.statuses.value = '404, 500, 503';
check(JSON.stringify(prior.editor.read().intercept_statuses) === '[404,500,503]', 'Explicit statuses lost');
for (const invalid of ['302', '404,404', '404.0', '0x194', 'abc', '', '200', '600']) {
  prior.statuses.value = invalid;
  let rejected = false;
  try { prior.editor.read(); } catch { rejected = true; }
  check(rejected, `Invalid interception status should be rejected: ${invalid}`);
}
prior.input.checked = false; prior.input.dispatch('change');
check(prior.statuses.disabled && prior.editor.read().intercept_statuses.length===0,'Disabling interception must clear saved statuses');
const saved = build({intercept_statuses:[401,404],errors:{404:{kind:'html',status:null,html:'local'}}});
check(saved.input.checked && !saved.statuses.disabled && saved.statuses.value==='401, 404','Existing interception settings not restored');
check(saved.editor.read().errors['404'].html==='local', 'Custom error page lost');
const rust = fs.readFileSync('src/proxy/error_fallback.rs','utf8');
check(rust.includes('if route.internal {\n        return response;'), 'Internal fallback response is not protected from interception');
const web = fs.readFileSync('src/proxy/forward/web_source.rs','utf8');
const proxy = fs.readFileSync('src/proxy/forward/response.rs','utf8');
check(web.includes('let mut response = intercept_route_origin_error(response, route, &snapshot);'), 'Web Server origin interception not in response path');
const prepared = fs.readFileSync('src/proxy/forward/success_prepare.rs','utf8');
check(proxy.includes('include!("success_prepare.rs")'), 'Reverse Proxy response preparation missing');
check(!proxy.includes('let response = intercept_route_origin_error(response, route, &snapshot);'), 'Do not convert Incoming body before HTTP/2 WebSocket setup');
check(prepared.includes('response = intercept_route_origin_error(response, route, &snapshot);'), 'Origin error interception missing after body adaptation');
const marker = fs.readFileSync('src/proxy/error_fallback.rs','utf8');
check(marker.includes('response.extensions_mut().insert(crate::pages::OriginProvidedResponse)'), 'Origin responses must be marked for the outer observer');
const observer = fs.readFileSync('src/proxy/upstream_helpers.rs','utf8');
check(/fn should_replace_error_page\(/.test(observer) && /get::<crate::pages::OriginProvidedResponse>\(\)\s*\.is_none\(\)/.test(observer) && /if should_replace_error_page\(&response, minimal_welcome\)/.test(observer), 'Outer response observer must not unconditionally replace origin 404/5xx');
const pages = fs.readFileSync('src/pages.rs','utf8');
check(pages.includes('body_only.status = None;'), 'Application error interception must preserve the upstream HTTP code even when page overrides status');
const interceptPosition = prepared.indexOf('response = intercept_route_origin_error(response, route, &snapshot);');
check(interceptPosition > prepared.indexOf('Response::from_parts(parts, Body::new(body))'), 'Origin interception must operate on Response<Body>');
check(interceptPosition < prepared.indexOf('response.extensions_mut().insert(ResponseRulesApplied)'), 'Intercepted origin response must receive final response metadata');
check(prepared.includes('websocket::wrap_h2_response_body(body, session, exchange)'), 'HTTP/2 WebSocket tunnel body must remain compatible with Incoming');
const reappliedRules = prepared.indexOf('apply_response_rules(', interceptPosition);
const errorNoStore = prepared.indexOf('HeaderValue::from_static("no-store")', interceptPosition);
check(reappliedRules > interceptPosition && errorNoStore > reappliedRules, 'Intercepted pages must reapply header policy and then force no-store');
const healthLoop = fs.readFileSync('src/balance/lease_runtime.rs','utf8');
check(healthLoop.includes('checks.spawn(probe(Arc::clone(member), health.clone()))'), 'Health probe must take an owned Arc<Member>');
const html = fs.readFileSync('src/admin/web/index.html','utf8');
check(html.includes('id="php-fpm-profiles-help"') && html.includes('id="php-help-dialog"'), 'Shared PHP-FPM profiles lack help modal');
for (const key of ['phpDocsScope','phpDocsValuesText','phpDocsAdminText','phpHintPathInfo']) {
  check(html.includes(`data-i18n="${key}"`), `PHP help does not explain ${key}`);
}
console.log('PASS: application error interception form default/roundtrip/validation, internal fallback protection, PHP help access.');
