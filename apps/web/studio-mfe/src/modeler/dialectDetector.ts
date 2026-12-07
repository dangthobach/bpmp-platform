/**
 * Frontend BPMN dialect detector matching `apps/rust/bpmn-compiler/src/dialect.rs`.
 * Detects BPMP canonical, Camunda 8 (Zeebe), Camunda 7, Flowable, Activiti, and Plain BPMN,
 * and flags mixed incompatible vendor namespaces fail-closed with `BPMP-C001`.
 */

export const KNOWN_NAMESPACES = {
  BPMP_CANONICAL: "urn:bpmp:bpmn:v1",
  BPMP_LEGACY: "urn:bpmp:wir:extension:v1",
  ZEEBE: "http://camunda.org/schema/zeebe/1.0",
  CAMUNDA7: "http://camunda.org/schema/1.0/bpmn",
  CAMUNDA_MODELER: "http://camunda.org/schema/modeler/1.0",
  FLOWABLE: "http://flowable.org/bpmn",
  ACTIVITI: "http://activiti.org/bpmn",
} as const;

export type BpmnDialect =
  | "bpmp"
  | "camunda8"
  | "camunda7"
  | "flowable"
  | "activiti"
  | "plain_bpmn";

export interface DialectDetectionResult {
  ok: boolean;
  dialect: BpmnDialect;
  label: string;
  vendorNamespaces: string[];
  exporter?: string;
  executionPlatform?: string;
  conflictCode?: "BPMP-C001";
  conflictDetail?: string;
}

const DIALECT_LABELS: Record<BpmnDialect, string> = {
  bpmp: "BPMP Canonical",
  camunda8: "Camunda 8 (Zeebe)",
  camunda7: "Camunda 7",
  flowable: "Flowable",
  activiti: "Activiti",
  plain_bpmn: "Plain BPMN 2.0",
};

function classifyNamespace(uri: string): BpmnDialect | null {
  switch (uri) {
    case KNOWN_NAMESPACES.BPMP_CANONICAL:
    case KNOWN_NAMESPACES.BPMP_LEGACY:
      return "bpmp";
    case KNOWN_NAMESPACES.ZEEBE:
      return "camunda8";
    case KNOWN_NAMESPACES.CAMUNDA7:
      return "camunda7";
    case KNOWN_NAMESPACES.FLOWABLE:
      return "flowable";
    case KNOWN_NAMESPACES.ACTIVITI:
      return "activiti";
    default:
      return null;
  }
}

function classifyExecutionPlatform(platform: string): BpmnDialect {
  const lower = platform.toLowerCase();
  if (lower.includes("camunda cloud") || lower.includes("zeebe") || lower.includes("camunda 8")) {
    return "camunda8";
  }
  if (lower.includes("camunda platform") || lower.includes("camunda 7")) {
    return "camunda7";
  }
  if (lower.includes("flowable")) {
    return "flowable";
  }
  if (lower.includes("activiti")) {
    return "activiti";
  }
  return "plain_bpmn";
}

export function detectBpmnDialect(xml: string): DialectDetectionResult {
  const defMatch = xml.match(/<(?:\w+:)?definitions\b([^>]*)>/i);
  const vendorNamespaces = new Set<string>();
  const detectedDialects = new Set<BpmnDialect>();
  let exporter: string | undefined;
  let executionPlatform: string | undefined;

  if (defMatch) {
    const attrs = defMatch[1] ?? "";
    const attrRegex = /([a-zA-Z0-9_:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
    let m: RegExpExecArray | null;
    while ((m = attrRegex.exec(attrs)) !== null) {
      const key = m[1] ?? "";
      const val = (m[2] ?? m[3] ?? "").trim();
      if (key === "xmlns" || key.startsWith("xmlns:")) {
        const d = classifyNamespace(val);
        if (d) {
          vendorNamespaces.add(val);
          detectedDialects.add(d);
        }
      } else if (key === "exporter" || key.endsWith(":exporter")) {
        if (val) exporter = val;
      } else if (key === "executionPlatform" || key.endsWith(":executionPlatform")) {
        if (val) executionPlatform = val;
      }
    }
  }

  const hasC8 = detectedDialects.has("camunda8");
  const hasC7Family =
    detectedDialects.has("camunda7") ||
    detectedDialects.has("flowable") ||
    detectedDialects.has("activiti");

  const nsList = Array.from(vendorNamespaces).sort();

  if (hasC8 && hasC7Family) {
    return {
      ok: false,
      dialect: "camunda8",
      label: "Dialect Conflict (BPMP-C001)",
      vendorNamespaces: nsList,
      exporter,
      executionPlatform,
      conflictCode: "BPMP-C001",
      conflictDetail: `Conflicting BPMN dialects detected (Camunda 8 zeebe mixed with Camunda 7/Flowable/Activiti): ${nsList.join(", ")}`,
    };
  }

  let dialect: BpmnDialect = "plain_bpmn";
  if (hasC8) dialect = "camunda8";
  else if (detectedDialects.has("camunda7")) dialect = "camunda7";
  else if (detectedDialects.has("flowable")) dialect = "flowable";
  else if (detectedDialects.has("activiti")) dialect = "activiti";
  else if (detectedDialects.has("bpmp")) dialect = "bpmp";
  else if (executionPlatform) dialect = classifyExecutionPlatform(executionPlatform);

  return {
    ok: true,
    dialect,
    label: DIALECT_LABELS[dialect],
    vendorNamespaces: nsList,
    exporter,
    executionPlatform,
  };
}
