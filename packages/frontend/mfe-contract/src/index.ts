import type { ComponentType } from "react";
import type { CallApi } from "@ods/call-api";

export const shellContractVersion = "1.0";

export interface PlatformSession {
  tenantId: string;
  tenantCode?: string;
  tenantName?: string;
  actorId: string;
  actorUsername?: string;
  capabilities?: readonly string[];
  roles?: readonly string[];
}

export interface CaseIntakeLaunchContext {
  offeringId: string;
  offeringVersionId: string;
  offeringCode: string;
  offeringName: string;
  projectId: string;
  workflowType: string;
  workflowVersion: string;
  mfeRemoteName?: string;
  intakeFormKey?: string;
  slaPolicyRef?: string;
  intakeConfig?: Record<string, unknown>;
  returnTo: string;
}

export interface PlatformServices {
  callApi: CallApi;
  navigate(path: string): void;
  reportError(error: unknown, context: { remote: string; phase: string }): void;
  session?: PlatformSession | null;
  activeProjectId?: string;
  setActiveProjectId?(projectId: string): void;
  availableRemotes?: readonly RemoteCatalogEntry[];
  launchCaseIntake?(context: CaseIntakeLaunchContext, targetPath: string): void;
}

export function buildCaseIntakeUrl(basePath: string, context: CaseIntakeLaunchContext): string {
  const cleanPath = basePath.startsWith("/") ? basePath : `/${basePath}`;
  const params = new URLSearchParams();
  params.set("offeringId", context.offeringId);
  params.set("offeringVersionId", context.offeringVersionId);
  params.set("offeringCode", context.offeringCode);
  if (context.projectId) params.set("projectId", context.projectId);
  params.set("workflowType", context.workflowType);
  params.set("workflowVersion", context.workflowVersion);
  if (context.mfeRemoteName) params.set("mfeRemoteName", context.mfeRemoteName);
  if (context.intakeFormKey) params.set("intakeFormKey", context.intakeFormKey);
  if (context.slaPolicyRef) params.set("slaPolicyRef", context.slaPolicyRef);
  if (context.returnTo) params.set("returnTo", context.returnTo);
  return `${cleanPath}?${params.toString()}`;
}

export function persistCaseIntakeLaunchContext(context: CaseIntakeLaunchContext): void {
  if (typeof window === "undefined" || !window.sessionStorage) return;
  try {
    window.sessionStorage.setItem(`ods:intake:${context.offeringVersionId}`, JSON.stringify(context));
  } catch {
    // Ignore storage quota/privacy restrictions
  }
}

export function readCaseIntakeLaunchContext(search?: string): CaseIntakeLaunchContext | null {
  if (typeof window === "undefined") return null;
  const params = new URLSearchParams(search ?? window.location.search);
  const offeringVersionId = params.get("offeringVersionId") ?? "";
  if (!offeringVersionId) return null;
  let stored: Partial<CaseIntakeLaunchContext> = {};
  try {
    const raw = window.sessionStorage?.getItem(`ods:intake:${offeringVersionId}`);
    if (raw) stored = JSON.parse(raw) as Partial<CaseIntakeLaunchContext>;
  } catch {
    stored = {};
  }
  const offeringId = params.get("offeringId") ?? stored.offeringId ?? "";
  const offeringCode = params.get("offeringCode") ?? stored.offeringCode ?? "";
  const workflowType = params.get("workflowType") ?? stored.workflowType ?? "";
  const workflowVersion = params.get("workflowVersion") ?? stored.workflowVersion ?? "";
  if (!workflowType || !workflowVersion) return null;
  const mfeRemoteName = params.get("mfeRemoteName") ?? stored.mfeRemoteName;
  const intakeFormKey = params.get("intakeFormKey") ?? stored.intakeFormKey;
  const slaPolicyRef = params.get("slaPolicyRef") ?? stored.slaPolicyRef;
  return {
    offeringId,
    offeringVersionId,
    offeringCode,
    offeringName: stored.offeringName ?? offeringCode,
    projectId: params.get("projectId") ?? stored.projectId ?? "",
    workflowType,
    workflowVersion,
    ...(mfeRemoteName ? { mfeRemoteName } : {}),
    ...(intakeFormKey ? { intakeFormKey } : {}),
    ...(slaPolicyRef ? { slaPolicyRef } : {}),
    ...(stored.intakeConfig ? { intakeConfig: stored.intakeConfig } : {}),
    returnTo: params.get("returnTo") ?? stored.returnTo ?? "/intake",
  };
}

export interface RemoteRouteProps {
  platform: PlatformServices;
}

export interface RemoteRouteModule {
  contractVersion: string;
  route: {
    path: string;
    title: string;
    Component: ComponentType<RemoteRouteProps>;
  };
}

export interface RemoteCatalogEntry {
  name: string;
  entry: string;
  exposedModule: string;
  routeBasePath?: string;
  contractVersion: string;
  minShellVersion: string;
  requiredCapabilities: string[];
  integrity?: string;
}

export interface RemoteCatalog {
  schemaVersion: "1";
  catalogVersion: string;
  generatedAt: string;
  expiresAt: string;
  remotes: RemoteCatalogEntry[];
  signature?: string;
  keyId?: string;
}

export interface RemoteCompatibilityTarget {
  shellVersion: string;
  remoteContractVersion: string;
}

export function parseRemoteCatalog(value: unknown, allowedOrigins: ReadonlySet<string>): RemoteCatalog {
  if (!isRecord(value) || value.schemaVersion !== "1" || typeof value.catalogVersion !== "string"
    || typeof value.generatedAt !== "string" || typeof value.expiresAt !== "string"
    || !Array.isArray(value.remotes)) {
    throw new TypeError("invalid MFE catalog envelope");
  }
  if (Number.isNaN(Date.parse(value.generatedAt))) throw new TypeError("invalid catalog timestamp");
  if (Number.isNaN(Date.parse(value.expiresAt))) throw new TypeError("invalid catalog expiry");
  const names = new Set<string>();
  const routeBasePaths = new Set<string>();
  const remotes = value.remotes.map((remote, index) => parseRemote(remote, index, allowedOrigins));
  for (const remote of remotes) {
    if (names.has(remote.name)) throw new TypeError(`duplicate remote name: ${remote.name}`);
    names.add(remote.name);
    if (remote.routeBasePath !== undefined) {
      if (routeBasePaths.has(remote.routeBasePath)) throw new TypeError(`duplicate remote route: ${remote.routeBasePath}`);
      routeBasePaths.add(remote.routeBasePath);
    }
  }
  const catalog: RemoteCatalog = {
    schemaVersion: "1",
    catalogVersion: value.catalogVersion,
    generatedAt: value.generatedAt,
    expiresAt: value.expiresAt,
    remotes,
  };
  if (typeof value.signature === "string") catalog.signature = value.signature;
  if (typeof value.keyId === "string") catalog.keyId = value.keyId;
  return catalog;
}

export function catalogSigningBytes(catalog: RemoteCatalog): Uint8Array {
  const payload = {
    catalogVersion: catalog.catalogVersion,
    expiresAt: catalog.expiresAt,
    generatedAt: catalog.generatedAt,
    keyId: catalog.keyId ?? "",
    remotes: catalog.remotes.map((remote) => ({
      contractVersion: remote.contractVersion,
      entry: remote.entry,
      exposedModule: remote.exposedModule,
      integrity: remote.integrity ?? "",
      minShellVersion: remote.minShellVersion,
      name: remote.name,
      requiredCapabilities: [...remote.requiredCapabilities],
      ...(remote.routeBasePath === undefined ? {} : { routeBasePath: remote.routeBasePath }),
    })),
    schemaVersion: catalog.schemaVersion,
  };
  return new TextEncoder().encode(JSON.stringify(payload));
}

export function assertRemoteRouteModule(value: unknown, expectedContract: string, expectedPath?: string): RemoteRouteModule {
  if (!isRecord(value) || value.contractVersion !== expectedContract || !isRecord(value.route)
    || typeof value.route.path !== "string" || !value.route.path.startsWith("/")
    || typeof value.route.title !== "string" || typeof value.route.Component !== "function") {
    throw new TypeError("remote route contract is incompatible");
  }
  if (expectedPath !== undefined && value.route.path !== expectedPath) {
    throw new TypeError("remote route path does not match the signed catalog route");
  }
  return value as unknown as RemoteRouteModule;
}

export function assertRemoteCatalogCompatibility(
  catalog: RemoteCatalog,
  target: RemoteCompatibilityTarget,
): void {
  const shellVersion = parseComparableVersion(target.shellVersion, "shell version");
  parseComparableVersion(target.remoteContractVersion, "remote contract version");
  for (const remote of catalog.remotes) {
    if (remote.contractVersion !== target.remoteContractVersion) {
      throw new TypeError(`remote ${remote.name} contract ${remote.contractVersion} is incompatible`);
    }
    const minimumShellVersion = parseComparableVersion(remote.minShellVersion, `remote ${remote.name} minimum shell version`);
    if (compareVersions(shellVersion, minimumShellVersion) < 0) {
      throw new TypeError(`remote ${remote.name} requires shell ${remote.minShellVersion}`);
    }
  }
}

function parseRemote(value: unknown, index: number, allowedOrigins: ReadonlySet<string>): RemoteCatalogEntry {
  if (!isRecord(value)) throw new TypeError(`remote[${index}] must be an object`);
  for (const key of ["name", "entry", "exposedModule", "contractVersion", "minShellVersion"] as const) {
    if (typeof value[key] !== "string" || value[key].length === 0) {
      throw new TypeError(`remote[${index}].${key} is required`);
    }
  }
  if (!/^[a-z][a-z0-9-]{1,63}$/.test(value.name as string)) throw new TypeError("invalid remote name");
  const entry = new URL(value.entry as string, globalThis.location?.origin ?? "http://localhost");
  if (!allowedOrigins.has(entry.origin)) throw new TypeError(`remote origin is not allowed: ${entry.origin}`);
  if (!entry.pathname.endsWith("/mf-manifest.json")) throw new TypeError("remote must use mf-manifest.json");
  let routeBasePath: string | undefined;
  if (value.routeBasePath !== undefined) {
    if (typeof value.routeBasePath !== "string" || !isRouteBasePath(value.routeBasePath)) {
      throw new TypeError(`remote[${index}].routeBasePath must be an absolute path without query or fragment`);
    }
    routeBasePath = value.routeBasePath;
  }
  if (!Array.isArray(value.requiredCapabilities)
    || value.requiredCapabilities.some((item) => typeof item !== "string")) {
    throw new TypeError("requiredCapabilities must be a string array");
  }
  parseComparableVersion(value.contractVersion as string, `remote[${index}].contractVersion`);
  parseComparableVersion(value.minShellVersion as string, `remote[${index}].minShellVersion`);
  const remote: RemoteCatalogEntry = {
    name: value.name as string,
    entry: entry.href,
    exposedModule: value.exposedModule as string,
    contractVersion: value.contractVersion as string,
    minShellVersion: value.minShellVersion as string,
    requiredCapabilities: [...value.requiredCapabilities] as string[],
  };
  if (routeBasePath !== undefined) remote.routeBasePath = routeBasePath;
  if (value.integrity !== undefined) {
    if (typeof value.integrity !== "string" || !isValidSriHash(value.integrity)) {
      throw new TypeError(`remote[${index}].integrity must be a valid sha256/sha384/sha512 SRI hash`);
    }
    remote.integrity = value.integrity;
  }
  return remote;
}

const SRI_HASH_PATTERN = /^(sha256|sha384|sha512)-[A-Za-z0-9+/]{43,88}={0,2}$/;

/** Validates W3C Subresource Integrity (SRI) digest syntax (sha256, sha384, or sha512 only). */
export function isValidSriHash(value: string): boolean {
  return SRI_HASH_PATTERN.test(value.trim());
}

/** Verifies raw script/manifest bytes against a W3C SRI hash string using Web Crypto. */
export async function verifySubresourceIntegrity(bytes: Uint8Array, integrity: string): Promise<boolean> {
  const trimmed = integrity.trim();
  if (!isValidSriHash(trimmed)) return false;
  const dash = trimmed.indexOf("-");
  const algPrefix = trimmed.slice(0, dash);
  const expectedB64 = trimmed.slice(dash + 1);
  const webCryptoAlg = algPrefix === "sha256" ? "SHA-256" : algPrefix === "sha384" ? "SHA-384" : "SHA-512";
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await crypto.subtle.digest(webCryptoAlg, copy);
  const actualB64 = toBase64(new Uint8Array(digest));
  return actualB64 === expectedB64;
}

function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]!);
  }
  return btoa(binary);
}

function isRouteBasePath(value: string): boolean {
  if (!value.startsWith("/") || value.startsWith("//") || value.includes("?") || value.includes("#")) return false;
  if (value.length > 1 && value.endsWith("/")) return false;
  try {
    const parsed = new URL(value, "https://ods.invalid");
    return parsed.origin === "https://ods.invalid" && parsed.pathname === value && parsed.search === "" && parsed.hash === "";
  } catch {
    return false;
  }
}

function parseComparableVersion(value: string, field: string): readonly [number, number, number] {
  const match = /^(0|[1-9]\d*)\.(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?$/.exec(value);
  if (match === null) throw new TypeError(`${field} must be a numeric major.minor[.patch] version`);
  return [Number(match[1]), Number(match[2]), Number(match[3] ?? 0)];
}

function compareVersions(left: readonly number[], right: readonly number[]): number {
  for (let index = 0; index < 3; index += 1) {
    const difference = (left[index] ?? 0) - (right[index] ?? 0);
    if (difference !== 0) return difference;
  }
  return 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
