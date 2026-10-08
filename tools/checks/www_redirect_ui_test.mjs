#!/usr/bin/env node
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

// Exercise the actual domain-choice sync function from the vhost editor with
// DOM stand-ins. This does not replace browser or Rust runtime acceptance.
const source = fs.readFileSync("src/admin/web/vhosts/editor.js", "utf8");
const start = source.indexOf("    const syncCanonical = () => {");
const end = source.indexOf("    refreshCanonical = syncCanonical;", start);
assert.ok(start >= 0 && end > start, "WWW selection logic must remain discoverable");
const selectedLogic = source.slice(start, end);

class Element {
  constructor(tag = "", body = "", className = "") {
    this.tag = tag;
    this.textContent = body ?? "";
    this.className = className;
    this.children = [];
    this.listeners = {};
    this.checked = false;
    this.disabled = false;
    this.hidden = false;
    this.value = "";
    this.attrs = new Map();
    this.classes = new Set();
    this.classList = {
      add: name => this.classes.add(name),
      toggle: (name, active) => active ? this.classes.add(name) : this.classes.delete(name),
    };
  }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = [...children]; }
  setAttribute(key, value) { this.attrs.set(key, String(value)); }
  addEventListener(event, callback) { this.listeners[event] = callback; }
  fire(event) { this.listeners[event]?.(); }
}
function editor(hosts, previous = "", checked = false) {
  const dom = Object.fromEntries([
    "wwwTarget", "wwwChoices", "wwwOther", "wwwNoHosts", "wwwDetails", "wwwInactive", "wwwRedirect", "wwwPanel", "wwwHostCount"
  ].map(id => [id, new Element()]));
  dom.wwwRedirect.checked = checked;
  let changes = 0;
  const bindings = {
    ...dom,
    document: { createElement: tag => new Element(tag) },
    el: (tag, content, className) => new Element(tag, content, className),
    text: (_tag, key) => new Element("span", key),
    t: key => key === "vhWwwSharedCount" ? "{count} names / one vhost" : key,
    read: key => { assert.equal(key, "hosts"); return { value: hosts.join("\n") }; },
    lines: value => value.split(/[\n,]+/).filter(Boolean),
    changed: () => { changes++; },
  };
  const code = `let selectedCanonical = ${JSON.stringify(previous)};\n${selectedLogic}\nthis.run = () => syncCanonical();\nthis.getSelected = () => selectedCanonical;`;
  const runtime = vm.createContext(bindings);
  vm.runInContext(code, runtime, { filename: "editor-www-sync.js" });
  runtime.run();
  return { runtime, dom, countChanges: () => changes };
}

const result = editor(["suba.local", "subb.local"], "www.subb.local", false);
assert.equal(result.dom.wwwDetails.hidden, false, "destination cards must be visible while redirect is disabled");
assert.equal(result.dom.wwwTarget.value, "www.subb.local", "www target must survive editor re-opening");
assert.equal(result.dom.wwwChoices.children.length, 2, "unrelated domains must remain distinct groups");
assert.equal(result.dom.wwwHostCount.textContent, "2 names / one vhost");
const aChoices = result.dom.wwwChoices.children[0].children[1].children;
assert.equal(aChoices.length, 2, "each domain must offer both www and non-www targets");
assert.equal(aChoices[0].children[0].value, "suba.local");
assert.equal(aChoices[1].children[0].value, "www.suba.local");
assert.ok(aChoices[1].children[1].children[1].textContent.includes("suba.local"), "preview must show direction");
// Select www destination for a different host, without editing hostname chips.
aChoices[1].children[0].checked = true;
aChoices[1].children[0].fire("change");
assert.equal(result.dom.wwwTarget.value, "www.suba.local");
assert.equal(result.countChanges(), 1);
assert.ok(result.dom.wwwOther.children.some(child => child.textContent === "subb.local"), "other alias remains in vhost");
result.dom.wwwRedirect.checked = true;
result.runtime.run();
assert.equal(result.dom.wwwInactive.hidden, true);
assert.ok(result.dom.wwwPanel.classes.has("is-enabled"));
const empty = editor(["*.example.test"], "", true);
assert.equal(empty.dom.wwwRedirect.disabled, true, "wildcard-only vhost cannot enable WWW canonicalization");
assert.equal(empty.dom.wwwRedirect.checked, false);
const canonical = editor(["www.example.test"], "example.test", true);
assert.equal(canonical.dom.wwwTarget.value, "example.test", "bare target may be implicit when only www host is configured");
assert.equal(canonical.dom.wwwChoices.children.length, 1);
console.log("PASS: WWW destination cards, both directions, disabled preview, live update, aliases and wildcard guard.");
