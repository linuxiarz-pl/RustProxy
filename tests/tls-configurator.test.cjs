// Run with: node tests/tls-configurator.test.cjs
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync('src/admin/web/tls-configurator.js', 'utf8');
const sandbox = { window: {} };
vm.runInNewContext(source, sandbox, { filename: 'tls-configurator.js' });
const { effectiveHsts, estimateGrade } = sandbox.window.rustProxyTlsConfigurator;
const suites = ['TLS13_AES_256_GCM_SHA384', 'TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384'];
const strong = { enabled: true, max_age_seconds: 31_536_000 };
const short = { enabled: true, max_age_seconds: 3600 };
const absent = { enabled: false, max_age_seconds: 31_536_000 };
const grade = (hsts, tls13 = true, tls12 = true) => estimateGrade({ suites, hsts, tls13, tls12, pqc: false }).letter;
assert.equal(grade(strong), 'A+');
assert.equal(grade(short), 'A');
assert.equal(grade(absent), 'A'); // observed SSL Labs A without HSTS; warning remains in the UI
assert.equal(grade({ enabled: true, max_age_seconds: 0 }), 'A'); // invalid HSTS is not a forced A- in the preview
assert.equal(grade(null), 'A');
assert.equal(grade({ enabled: true, max_age_seconds: 15_768_000 }), 'A+');
assert.equal(grade({ enabled: true, max_age_seconds: 15_767_999 }), 'A');
assert.equal(grade({ enabled: true, max_age_seconds: 31_536_000, preload: true, include_subdomains: false }), 'A+'); // preload is not a HSTS validity requirement
assert.equal(grade({ enabled: true, max_age_seconds: 3600, preload: true, include_subdomains: false }), 'A');
assert.equal(grade(strong, false), 'A-');
assert.equal(grade(absent, false), 'A-'); // missing TLS 1.3 is a separate downgrade
assert.equal(grade(strong, false, false), '-');
assert.equal(grade(effectiveHsts(strong, absent, false)), 'A+'); // vhost inherits global HSTS
assert.equal(grade(effectiveHsts(strong, absent, true)), 'A');  // vhost disables global HSTS
assert.equal(grade(effectiveHsts(absent, strong, true)), 'A+'); // per-vhost enable
assert.equal(grade(effectiveHsts(absent, strong, false)), 'A+'); // older vhost config remains enabled
assert.equal(grade(effectiveHsts(short, absent, false)), 'A'); // vhost inherits short global HSTS
assert.equal(grade(effectiveHsts(absent, absent, false)), 'A'); // no HSTS in either scope
assert.equal(grade(effectiveHsts(absent, short, true)), 'A'); // local short HSTS
const estimated = (opts = {}) => estimateGrade({ suites, hsts: strong, tls12: true, tls13: true, pqc: false, p384: true, ...opts });
assert.equal(estimated().score.protocol, 100); // TLS 1.2 + 1.3 both 100% in SSL Labs
assert.equal(estimated().score.cipher, 100);
assert.equal(estimated().score.exchange, 90); // P-384 offered alongside weaker groups cannot guarantee 100%
assert.equal(estimated({ p384: false }).score.exchange, 90);
assert.equal(estimated({ keyExchangeGroups: ['secp384r1'] }).score.exchange, 100); // potential only
assert.equal(estimated({ keyExchangeGroups: ['secp384r1'], certificateKey: 'RSA 2048' }).score.exchange, 90);
assert.equal(estimated({ keyExchangeGroups: ['secp384r1'], certificateKey: 'ECDSA P-256' }).score.exchange, 90);
assert.equal(estimated({ keyExchangeGroups: ['secp384r1'], certificateKey: 'ECDSA P-384' }).score.exchange, 100);
assert.equal(estimated({ keyExchangeGroups: ['secp384r1'], pqc: true }).score.exchange, 90);
assert.equal(estimated({ suites: ['TLS13_AES_128_GCM_SHA256'], tls12: false }).score.cipher, 80);
assert.equal(estimated({ suites: ['TLS13_AES_128_GCM_SHA256', 'TLS13_AES_256_GCM_SHA384'] }).score.cipher, 90);
console.log('TLS / HSTS / P-384 grade tests: OK');
