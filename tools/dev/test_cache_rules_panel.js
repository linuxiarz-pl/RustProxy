#!/usr/bin/env node
"use strict";
// Small dependency-free smoke test for the cache-rule editor's VCL output.
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const assert = require("node:assert/strict");

const root = path.resolve(__dirname, "../..");
const source = fs.readFileSync(path.join(root, "src/admin/web/cache-rules.js"), "utf8");
const sandbox = { window: {} };
vm.runInNewContext(source, sandbox, { filename: "cache-rules.js" });
const editor = sandbox.window.rustProxyCacheRules;
assert.equal(typeof editor?.exportVcl, "function");
const vcl = editor.exportVcl([
  { id: "r1", stage: "request", conditions: [], actions: [
    { type: "remove_request_header", name: "X-Tracking" },
    { type: "set_request_header", name: "X-Device", value: "mobile" },
    { type: "lookup" },
  ], stop: true },
  { id: "r2", stage: "request", hash_stage: true, conditions: [], actions: [
    { type: "hash_header", name: "X-Device" },
  ] },
  { id: "r3", stage: "response", conditions: [], actions: [
    { type: "no_store" }, { type: "allow_store" },
    { type: "set_backend_header", name: "Vary", value: "Accept-Language" },
  ] },
  { id: "r4", stage: "deliver", conditions: [], actions: [], stop: true },
]);
for (const statement of [
  "sub vcl_recv {", "unset req.http.X-Tracking;",
  'set req.http.X-Device = "mobile";', "return (hash);",
  "sub vcl_hash {", "hash_data(req.http.X-Device);",
  "sub vcl_backend_response {", "set beresp.uncacheable = true;",
  "set beresp.uncacheable = false;", 'set beresp.http.Vary = "Accept-Language";',
  "sub vcl_deliver {", "return (deliver);",
]) assert.ok(vcl.includes(statement), `missing in VCL export: ${statement}`);
assert.ok(!vcl.includes("return (lookup);"), "should not generate lookup in recv");
assert.equal((vcl.match(/return \(deliver\);/g) || []).length, 1, "single terminal deliver");
console.log("PASS: cache rules JS export, request headers, store override, vcl_hash and terminal deliver");
