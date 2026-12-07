#!/usr/bin/env node
/**
 * Q-2.1: Flowable BPMN 2.0 Compatibility Corpus Scanner
 * Scans flowable-engine/modules/star/src/test/resources/star.bpmn20.xml and reports
 * dialect classification, JUEL/Java delegate compatibility, and pass rate by diagnostic code.
 */
import fs from "node:fs";
import path from "node:path";

const rootDir = path.resolve(process.argv[2] || "flowable-engine");
if (!fs.existsSync(rootDir)) {
  console.error(`Corpus directory not found: ${rootDir}`);
  process.exit(1);
}

const files = [];
function walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "node_modules" || entry.name === "target" || entry.name === ".git") continue;
      walk(full);
    } else if (entry.name.endsWith(".bpmn20.xml") || entry.name.endsWith(".bpmn")) {
      files.push(full);
    }
  }
}
walk(rootDir);

const counts = {
  total: files.length,
  compatible_standard: 0,
  BPMP_C001_dialect_conflict: 0,
  BPMP_C201_java_delegate: 0,
  BPMP_C301_juel_bean_call: 0,
  multi_pool_message_flow: 0,
};

for (const file of files) {
  const xml = fs.readFileSync(file, "utf8");
  const hasZeebe = xml.includes("http://camunda.org/schema/zeebe/1.0");
  const hasC7Family =
    xml.includes("http://flowable.org/bpmn") ||
    xml.includes("http://activiti.org/bpmn") ||
    xml.includes("http://camunda.org/schema/1.0/bpmn");

  let blocked = false;
  if (hasZeebe && hasC7Family) {
    counts.BPMP_C001_dialect_conflict++;
    blocked = true;
  }
  if (/\b(?:flowable|activiti|camunda):(?:class|delegateExpression)\s*=/.test(xml)) {
    counts.BPMP_C201_java_delegate++;
    blocked = true;
  }
  if (/\$\{[^}]*[a-zA-Z_][a-zA-Z0-9_.]*\s*\([^}]*\}/.test(xml)) {
    counts.BPMP_C301_juel_bean_call++;
    blocked = true;
  }
  if (/<(?:\w+:)?messageFlow\b/.test(xml)) {
    counts.multi_pool_message_flow++;
    blocked = true;
  }
  if (!blocked) {
    counts.compatible_standard++;
  }
}

const passRate = counts.total > 0 ? ((counts.compatible_standard / counts.total) * 100).toFixed(2) : "0.00";
console.log(JSON.stringify({ corpus_root: rootDir, pass_rate_percent: Number(passRate), ...counts }, null, 2));
