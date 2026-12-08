#!/usr/bin/env node
/**
 * Q-2.1: Flowable BPMN 2.0 Compatibility Corpus Runner
 * Invokes the real `bpmn-compiler` binary against every `.bpmn20.xml` / `.bpmn`
 * file under `flowable-engine/` and reports actual compiler pass/fail counts
 * grouped by diagnostic code.
 *
 * Usage:
 *   node tests/compat/run-flowable-corpus.mjs [corpusDir] [--compiler-bin path] [--limit N]
 */
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const args = process.argv.slice(2);
let rootArg = "flowable-engine";
let explicitBin = "";
let limit = 0;

for (let i = 0; i < args.length; i += 1) {
  if (args[i] === "--compiler-bin" && args[i + 1]) {
    explicitBin = args[++i];
  } else if (args[i] === "--limit" && args[i + 1]) {
    limit = Number(args[++i]) || 0;
  } else if (!args[i].startsWith("--")) {
    rootArg = args[i];
  }
}

const rootDir = path.resolve(rootArg);
if (!fs.existsSync(rootDir)) {
  console.error(`Corpus directory not found: ${rootDir}`);
  process.exit(1);
}

const candidateBins = [
  explicitBin,
  process.env.BPMN_COMPILER_BIN || "",
  path.resolve("target/release/bpmn-compiler"),
  path.resolve("target/release/bpmn-compiler.exe"),
  path.resolve("target/debug/bpmn-compiler"),
  path.resolve("target/debug/bpmn-compiler.exe"),
].filter(Boolean);

const compilerBin = candidateBins.find((p) => fs.existsSync(p));
if (!compilerBin) {
  console.error(
    "Real bpmn-compiler binary not found. Build it first (`cargo build -p bpmn-compiler`) or pass `--compiler-bin <path>`.",
  );
  process.exit(2);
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

const targetFiles = limit > 0 ? files.slice(0, limit) : files;
let passed = 0;
let failed = 0;
const diagnosticBuckets = {};

for (const file of targetFiles) {
  const res = spawnSync(compilerBin, ["--profile", "standard", "--validate", file], {
    encoding: "utf8",
    timeout: 15_000,
  });
  if (res.status === 0) {
    passed += 1;
  } else {
    failed += 1;
    const stderr = (res.stderr || res.stdout || "UNKNOWN_ERROR").trim();
    const codeMatch = stderr.match(/BPMP-[A-Z0-9]+|[A-Z][A-Za-z]+Error/);
    const bucket = codeMatch ? codeMatch[0] : "COMPILE_ERROR";
    diagnosticBuckets[bucket] = (diagnosticBuckets[bucket] || 0) + 1;
  }
}

const passRate = targetFiles.length > 0 ? Number(((passed / targetFiles.length) * 100).toFixed(2)) : 0;
console.log(
  JSON.stringify(
    {
      mode: "real_compiler",
      compiler_bin: compilerBin,
      corpus_root: rootDir,
      total: targetFiles.length,
      passed,
      failed,
      pass_rate_percent: passRate,
      diagnostics: diagnosticBuckets,
    },
    null,
    2,
  ),
);
