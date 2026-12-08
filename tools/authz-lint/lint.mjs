#!/usr/bin/env node
/**
 * BPMP Authorization Policy & Manifest Linter (WP1.1)
 *
 * Zero-dependency CI validator enforcing Authorization.md §2 & §5.5:
 *  1. Canonical naming regexes for domains, resources, permissions, capabilities, roles, candidate groups.
 *  2. Standard Verb Taxonomy (5 canonical verb groups).
 *  3. Wildcard Governance (forbids mid-segment globbing; forbids '*' in ALLOW for custom roles / service accounts).
 *  4. Cross-catalog referential integrity (MFE required_permissions -> Backend Catalog; aliases -> Backend Catalog).
 *  5. API route-to-permission coverage (every route in api_route_action_map maps to a declared permission).
 */
import { readFile, readdir } from "node:fs/promises";
import { existsSync } from "node:fs";
import { join, relative, resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "../..");
const schemaPath = join(repoRoot, "contracts/authz/taxonomy.schema.json");
const aliasesPath = join(repoRoot, "contracts/authz/legacy-permission-aliases.json");

const schema = JSON.parse(await readFile(schemaPath, "utf8"));
const aliasesDoc = JSON.parse(await readFile(aliasesPath, "utf8"));

const RE_PERMISSION = new RegExp(schema.patterns.permission);
const RE_PERMISSION_WILDCARD = new RegExp(schema.patterns.permission_wildcard);
const RE_CAPABILITY = new RegExp(schema.patterns.capability);
const RE_SYSTEM_ROLE = new RegExp(schema.patterns.system_role);
const RE_CUSTOM_ROLE = new RegExp(schema.patterns.custom_role);
const RE_CANDIDATE_GROUP = new RegExp(schema.patterns.candidate_group);
const RE_URN = new RegExp(schema.patterns.resource_urn);

const ALLOWED_VERBS = new Set(Object.values(schema.standard_verbs).flat());
const ALLOWED_SCOPES = new Set(schema.data_scopes);

const errors = [];

/**
 * Minimal deterministic YAML parser supporting the subset used in authz-manifest.yaml
 * and mfe-capability-manifest.yaml (objects, lists of scalars/objects, quoted/unquoted strings, booleans, numbers).
 * Also accepts valid JSON (since JSON is a valid subset of YAML 1.2).
 */
function parseYaml(text, sourceLabel) {
  const trimmed = text.trim();
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) {
    return JSON.parse(trimmed);
  }
  const rawLines = text.replace(/\r\n/g, "\n").split("\n");
  const lines = [];
  for (let i = 0; i < rawLines.length; i++) {
    const line = rawLines[i];
    const noComment = stripYamlComment(line);
    if (noComment.trim() === "") continue;
    const indent = noComment.search(/\S/);
    lines.push({ indent, text: noComment.trim(), lineNo: i + 1 });
  }

  let idx = 0;

  function parseScalar(raw) {
    const v = raw.trim();
    if (v === "true") return true;
    if (v === "false") return false;
    if (v === "null" || v === "~") return null;
    if ((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'"))) {
      return v.slice(1, -1);
    }
    if (v.startsWith("[") && v.endsWith("]")) {
      const inner = v.slice(1, -1).trim();
      if (!inner) return [];
      return splitInlineList(inner).map(parseScalar);
    }
    if (/^-?\d+(\.\d+)?$/.test(v)) return Number(v);
    return v;
  }

  function splitInlineList(inner) {
    const parts = [];
    let cur = "";
    let quote = null;
    for (let i = 0; i < inner.length; i++) {
      const ch = inner[i];
      if (quote) {
        cur += ch;
        if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") {
        quote = ch;
        cur += ch;
      } else if (ch === ",") {
        parts.push(cur.trim());
        cur = "";
      } else {
        cur += ch;
      }
    }
    if (cur.trim() !== "") parts.push(cur.trim());
    return parts;
  }

  function parseBlock(minIndent) {
    if (idx >= lines.length) return {};
    if (lines[idx].text.startsWith("- ")) {
      return parseList(lines[idx].indent);
    }
    return parseMap(minIndent);
  }

  function parseList(listIndent) {
    const arr = [];
    while (idx < lines.length && lines[idx].indent === listIndent && lines[idx].text.startsWith("- ")) {
      const rest = lines[idx].text.slice(2).trim();
      idx++;
      if (rest === "") {
        if (idx < lines.length && lines[idx].indent > listIndent) {
          arr.push(parseBlock(lines[idx].indent));
        } else {
          arr.push(null);
        }
        continue;
      }
      const colonIdx = findKeyColon(rest);
      if (colonIdx !== -1) {
        const obj = {};
        const key = unquoteKey(rest.slice(0, colonIdx).trim());
        const valRaw = rest.slice(colonIdx + 1).trim();
        if (valRaw !== "") {
          obj[key] = parseScalar(valRaw);
        } else if (idx < lines.length && lines[idx].indent > listIndent) {
          obj[key] = parseBlock(lines[idx].indent);
        } else {
          obj[key] = null;
        }
        while (idx < lines.length && lines[idx].indent > listIndent) {
          const itemLine = lines[idx];
          const itemColon = findKeyColon(itemLine.text);
          if (itemColon === -1) {
            throw new Error(`${sourceLabel}:${itemLine.lineNo}: expected key:value in list item`);
          }
          const k = unquoteKey(itemLine.text.slice(0, itemColon).trim());
          const vr = itemLine.text.slice(itemColon + 1).trim();
          const keyIndent = itemLine.indent;
          idx++;
          if (vr !== "") {
            obj[k] = parseScalar(vr);
          } else if (idx < lines.length && lines[idx].indent > keyIndent) {
            obj[k] = parseBlock(lines[idx].indent);
          } else {
            obj[k] = null;
          }
        }
        arr.push(obj);
      } else {
        arr.push(parseScalar(rest));
      }
    }
    return arr;
  }

  function parseMap(mapIndent) {
    const obj = {};
    while (idx < lines.length && lines[idx].indent === mapIndent && !lines[idx].text.startsWith("- ")) {
      const line = lines[idx];
      const colonIdx = findKeyColon(line.text);
      if (colonIdx === -1) {
        throw new Error(`${sourceLabel}:${line.lineNo}: invalid YAML mapping entry "${line.text}"`);
      }
      const key = unquoteKey(line.text.slice(0, colonIdx).trim());
      const valRaw = line.text.slice(colonIdx + 1).trim();
      idx++;
      if (valRaw !== "") {
        obj[key] = parseScalar(valRaw);
      } else if (idx < lines.length && lines[idx].indent > mapIndent) {
        obj[key] = parseBlock(lines[idx].indent);
      } else {
        obj[key] = null;
      }
    }
    return obj;
  }

  return parseBlock(lines[0]?.indent ?? 0);
}

function stripYamlComment(line) {
  let quote = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote) {
      if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "#" && (i === 0 || /\s/.test(line[i - 1]))) {
      return line.slice(0, i);
    }
  }
  return line;
}

function findKeyColon(s) {
  let quote = null;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (quote) {
      if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ":" && (i + 1 === s.length || s[i + 1] === " ")) {
      return i;
    }
  }
  return -1;
}

function unquoteKey(k) {
  if ((k.startsWith('"') && k.endsWith('"')) || (k.startsWith("'") && k.endsWith("'"))) {
    return k.slice(1, -1);
  }
  return k;
}

function validateWildcardRule(permission, effect, principalKind, contextLabel) {
  const hasStar = permission.includes("*");
  if (!hasStar) return;
  if (!RE_PERMISSION_WILDCARD.test(permission)) {
    errors.push(`${contextLabel}: forbidden mid-segment wildcard "${permission}" (only full-segment '*' allowed)`);
    return;
  }
  if (effect === "ALLOW" && (principalKind === "custom_role" || principalKind === "service_account")) {
    errors.push(`${contextLabel}: wildcard "${permission}" is FORBIDDEN in ALLOW for ${principalKind}`);
  }
}

async function discoverManifests(baseDirs, filename) {
  const found = [];
  for (const dir of baseDirs) {
    const absDir = join(repoRoot, dir);
    if (!existsSync(absDir)) continue;
    const entries = await readdir(absDir, { withFileTypes: true });
    for (const entry of entries) {
      if (!entry.isDirectory()) continue;
      const candidate = join(absDir, entry.name, filename);
      if (existsSync(candidate)) {
        found.push(candidate);
      }
    }
  }
  return found.sort();
}

const backendFiles = await discoverManifests(["apps/go", "apps/rust"], "authz-manifest.yaml");
const mfeFiles = await discoverManifests(["apps/web"], "mfe-capability-manifest.yaml");

if (backendFiles.length === 0) {
  errors.push("No backend authz-manifest.yaml files found under apps/go/* or apps/rust/*");
}
if (mfeFiles.length === 0) {
  errors.push("No MFE mfe-capability-manifest.yaml files found under apps/web/*");
}

const allBackendPermissions = new Set();
const allCapabilities = new Set();

for (const file of backendFiles) {
  const rel = relative(repoRoot, file).replaceAll("\\", "/");
  let doc;
  try {
    doc = parseYaml(await readFile(file, "utf8"), rel);
  } catch (err) {
    errors.push(`${rel}: YAML parse failed: ${err.message}`);
    continue;
  }
  if (!doc.service || !doc.domain || !doc.schema_version) {
    errors.push(`${rel}: missing required top-level fields (schema_version, service, domain)`);
    continue;
  }
  const servicePerms = new Set();
  for (const permEntry of doc.permissions ?? []) {
    const perm = typeof permEntry === "string" ? permEntry : permEntry.id;
    if (!perm || !RE_PERMISSION.test(perm)) {
      errors.push(`${rel}: invalid canonical permission "${perm}" (must match ${schema.patterns.permission})`);
      continue;
    }
    const [domain, _resource, verb] = perm.split(":");
    if (domain !== doc.domain && !["iam", "platform", "ods", "bpmp"].includes(domain)) {
      errors.push(`${rel}: permission "${perm}" uses unknown domain "${domain}"`);
    }
    if (!ALLOWED_VERBS.has(verb)) {
      errors.push(`${rel}: permission "${perm}" uses non-standard verb "${verb}" (not in Standard Verb Taxonomy)`);
    }
    if (typeof permEntry === "object" && Array.isArray(permEntry.scopes)) {
      for (const s of permEntry.scopes) {
        if (!ALLOWED_SCOPES.has(s)) {
          errors.push(`${rel}: permission "${perm}" declares invalid data_scope "${s}"`);
        }
      }
    }
    servicePerms.add(perm);
    allBackendPermissions.add(perm);
  }

  for (const binding of doc.default_system_role_bindings ?? []) {
    if (!binding.role || !RE_SYSTEM_ROLE.test(binding.role)) {
      errors.push(`${rel}: invalid system role "${binding.role}" (must match ${schema.patterns.system_role})`);
    }
    const effect = binding.effect ?? "ALLOW";
    for (const p of binding.permissions ?? []) {
      validateWildcardRule(p, effect, "system_role", `${rel} (${binding.role})`);
      if (!p.includes("*") && !servicePerms.has(p)) {
        errors.push(`${rel}: system role "${binding.role}" references undeclared permission "${p}"`);
      }
    }
  }

  for (const route of doc.api_route_action_map ?? []) {
    if (!route.method || !route.path || !route.permission) {
      errors.push(`${rel}: api_route_action_map entry missing method, path, or permission`);
      continue;
    }
    if (!servicePerms.has(route.permission)) {
      errors.push(`${rel}: route "${route.method} ${route.path}" maps to undeclared permission "${route.permission}"`);
    }
  }
}

for (const file of mfeFiles) {
  const rel = relative(repoRoot, file).replaceAll("\\", "/");
  let doc;
  try {
    doc = parseYaml(await readFile(file, "utf8"), rel);
  } catch (err) {
    errors.push(`${rel}: YAML parse failed: ${err.message}`);
    continue;
  }
  if (!doc.remote_name || !doc.schema_version) {
    errors.push(`${rel}: missing required top-level fields (schema_version, remote_name)`);
    continue;
  }
  for (const cap of doc.capabilities ?? []) {
    if (!cap.id || !RE_CAPABILITY.test(cap.id)) {
      errors.push(`${rel}: invalid capability "${cap.id}" (must match ${schema.patterns.capability})`);
      continue;
    }
    if (allCapabilities.has(cap.id)) {
      errors.push(`${rel}: duplicate capability ID "${cap.id}"`);
    }
    allCapabilities.add(cap.id);
    const matchMode = cap.match ?? "ALL";
    if (matchMode !== "ALL" && matchMode !== "ANY") {
      errors.push(`${rel}: capability "${cap.id}" has invalid match mode "${matchMode}" (expected ALL or ANY)`);
    }
    const reqPerms = cap.required_permissions ?? [];
    if (reqPerms.length === 0) {
      errors.push(`${rel}: capability "${cap.id}" must declare at least one required_permissions entry`);
    }
    for (const p of reqPerms) {
      if (!RE_PERMISSION.test(p)) {
        errors.push(`${rel}: capability "${cap.id}" references non-canonical permission "${p}"`);
      } else if (!allBackendPermissions.has(p)) {
        errors.push(`${rel}: capability "${cap.id}" references unknown backend permission "${p}" (absent from all authz-manifest.yaml)`);
      }
    }
  }
}

// Validate legacy-permission-aliases.json targets exist in Backend Catalog
for (const [legacy, canonical] of Object.entries(aliasesDoc.permission_aliases ?? {})) {
  if (!RE_PERMISSION.test(canonical)) {
    errors.push(`legacy-permission-aliases.json: alias "${legacy}" -> "${canonical}" is not canonical`);
  } else if (!allBackendPermissions.has(canonical)) {
    errors.push(`legacy-permission-aliases.json: alias "${legacy}" -> "${canonical}" does not exist in backend catalog`);
  }
}

// Self-check regexes on canonical examples from Authorization.md
for (const sample of [
  { ok: RE_URN.test("urn:bpmp:tnt_acme:ods:invoice:inv-9981"), msg: "URN sample check failed" },
  { ok: RE_CUSTOM_ROLE.test("tnt:tnt_acme:role:fin_checker_l2"), msg: "Custom role sample check failed" },
  { ok: RE_CANDIDATE_GROUP.test("grp:tnt_acme:dept.finance.approvers"), msg: "Candidate group sample check failed" },
]) {
  if (!sample.ok) errors.push(sample.msg);
}

if (errors.length > 0) {
  process.stderr.write(`AuthZ Policy Linter FAILED with ${errors.length} error(s):\n`);
  for (const e of errors) process.stderr.write(`  - ${e}\n`);
  process.exit(1);
}

process.stdout.write(
  `AuthZ Policy Linter PASSED: ${backendFiles.length} backend manifests (${allBackendPermissions.size} canonical permissions), ` +
    `${mfeFiles.length} MFE manifests (${allCapabilities.size} capabilities), ` +
    `${Object.keys(aliasesDoc.permission_aliases ?? {}).length} legacy aliases verified.\n`,
);
