import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import BpmnModeler from "bpmn-js/lib/Modeler";
import "bpmn-js/dist/assets/diagram-js.css";
import "bpmn-js/dist/assets/bpmn-js.css";
import "bpmn-js/dist/assets/bpmn-font/css/bpmn-embedded.css";
import {
  Alert,
  Box,
  Button,
  Chip,
  Divider,
  Paper,
  Stack,
  TextField,
  Typography,
} from "@ods/shared-ui";
import { bpmpModdleDescriptor } from "./bpmpModdle";
import { detectBpmnDialect } from "./dialectDetector";

export interface ModelerDiagnosticItem {
  code: string;
  severity: string;
  message: string;
  element_id?: string;
}

export interface BpmnJsModelerProps {
  xml: string;
  onChange: (nextXml: string) => void;
  diagnostics?: ModelerDiagnosticItem[];
  onSaveDraft?: (xml: string) => Promise<void>;
  onValidateDraft?: () => Promise<void>;
  saving?: boolean;
}

const DEFAULT_BPMN_XML = `<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
                  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
                  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
                  xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
                  xmlns:bpmp="urn:bpmp:bpmn:v1"
                  id="Definitions_1"
                  targetNamespace="urn:bpmp:bpmn:v1">
  <bpmn:process id="Process_1" name="New BPMP Process" isExecutable="true">
    <bpmn:startEvent id="StartEvent_1" name="Start">
      <bpmn:outgoing>Flow_1</bpmn:outgoing>
    </bpmn:startEvent>
    <bpmn:endEvent id="EndEvent_1" name="End">
      <bpmn:incoming>Flow_1</bpmn:incoming>
    </bpmn:endEvent>
    <bpmn:sequenceFlow id="Flow_1" sourceRef="StartEvent_1" targetRef="EndEvent_1" />
  </bpmn:process>
  <bpmndi:BPMNDiagram id="BPMNDiagram_1">
    <bpmndi:BPMNPlane id="BPMNPlane_1" bpmnElement="Process_1">
      <bpmndi:BPMNShape id="StartEvent_1_di" bpmnElement="StartEvent_1">
        <dc:Bounds x="180" y="160" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNShape id="EndEvent_1_di" bpmnElement="EndEvent_1">
        <dc:Bounds x="340" y="160" width="36" height="36" />
      </bpmndi:BPMNShape>
      <bpmndi:BPMNEdge id="Flow_1_di" bpmnElement="Flow_1">
        <di:waypoint x="216" y="178" />
        <di:waypoint x="340" y="178" />
      </bpmndi:BPMNEdge>
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</bpmn:definitions>`;

interface SelectedElementState {
  id: string;
  type: string;
  name: string;
  taskType: string;
  retries: string;
  assignee: string;
  candidateGroups: string;
  assignmentPolicyRef: string;
  formKey: string;
  calledProcessId: string;
  decisionId: string;
  resultVariable: string;
  correlationKey: string;
}

interface BpmnModdleElement {
  $type: string;
  id?: string;
  name?: string;
  extensionElements?: {
    $type: string;
    values?: BpmnModdleElement[];
  };
  [key: string]: unknown;
}

interface BpmnCanvasElement {
  id: string;
  type: string;
  businessObject: BpmnModdleElement;
}

function getExtension(bo: BpmnModdleElement, localName: string): BpmnModdleElement | undefined {
  const values = bo.extensionElements?.values;
  if (!Array.isArray(values)) return undefined;
  return values.find((item) => {
    const t = String(item.$type ?? "");
    return t === `bpmp:${localName}` || t.endsWith(`:${localName}`);
  });
}

function readSelectedState(element: BpmnCanvasElement): SelectedElementState {
  const bo = element.businessObject;
  const taskDef = getExtension(bo, "TaskDefinition") ?? getExtension(bo, "taskDefinition");
  const assignDef = getExtension(bo, "AssignmentDefinition") ?? getExtension(bo, "assignmentDefinition");
  const formDef = getExtension(bo, "FormDefinition") ?? getExtension(bo, "formDefinition");
  const calledEl = getExtension(bo, "CalledElement") ?? getExtension(bo, "calledElement");
  const calledDec = getExtension(bo, "CalledDecision") ?? getExtension(bo, "calledDecision");
  const subDef = getExtension(bo, "Subscription") ?? getExtension(bo, "subscription");

  return {
    id: bo.id ?? element.id,
    type: element.type,
    name: String(bo.name ?? ""),
    taskType: String(taskDef?.type ?? bo["camunda:topic"] ?? ""),
    retries: String(taskDef?.retries ?? ""),
    assignee: String(assignDef?.assignee ?? bo["camunda:assignee"] ?? ""),
    candidateGroups: String(assignDef?.candidateGroups ?? bo["camunda:candidateGroups"] ?? ""),
    assignmentPolicyRef: String(assignDef?.assignmentPolicyRef ?? bo.assignmentPolicyRef ?? ""),
    formKey: String(formDef?.formKey ?? formDef?.formId ?? bo["camunda:formKey"] ?? bo.formKey ?? ""),
    calledProcessId: String(calledEl?.processId ?? bo.calledElement ?? ""),
    decisionId: String(calledDec?.decisionId ?? bo.decisionRef ?? ""),
    resultVariable: String(calledDec?.resultVariable ?? bo.resultVariable ?? ""),
    correlationKey: String(subDef?.correlationKey ?? ""),
  };
}

export function BpmnJsModeler({
  xml,
  onChange,
  diagnostics = [],
  onSaveDraft,
  onValidateDraft,
  saving = false,
}: BpmnJsModelerProps): ReactNode {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const modelerRef = useRef<BpmnModeler | null>(null);
  const selectedElementRef = useRef<BpmnCanvasElement | null>(null);
  const lastExportedXmlRef = useRef<string>("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  const [importError, setImportError] = useState<string>("");
  const [selected, setSelected] = useState<SelectedElementState | null>(null);

  const effectiveXml = xml.trim() ? xml : DEFAULT_BPMN_XML;
  const dialectInfo = useMemo(() => detectBpmnDialect(effectiveXml), [effectiveXml]);

  const exportXml = useCallback(async (): Promise<string | null> => {
    const modeler = modelerRef.current;
    if (!modeler) return null;
    try {
      const result = await modeler.saveXML({ format: true });
      if (result.xml) {
        lastExportedXmlRef.current = result.xml;
        onChangeRef.current(result.xml);
        return result.xml;
      }
    } catch (error) {
      setImportError(error instanceof Error ? error.message : String(error));
    }
    return null;
  }, []);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const modeler = new BpmnModeler({
      container,
      moddleExtensions: {
        bpmp: bpmpModdleDescriptor,
      },
    });
    modelerRef.current = modeler;

    const eventBus = modeler.get("eventBus") as {
      on: (event: string, cb: (evt: Record<string, unknown>) => void) => void;
    };

    eventBus.on("selection.changed", (evt) => {
      const newSelection = evt.newSelection as BpmnCanvasElement[] | undefined;
      const first = newSelection?.[0] ?? null;
      selectedElementRef.current = first;
      setSelected(first ? readSelectedState(first) : null);
    });

    eventBus.on("commandStack.changed", () => {
      void exportXml();
      if (selectedElementRef.current) {
        setSelected(readSelectedState(selectedElementRef.current));
      }
    });

    return () => {
      modeler.destroy();
      modelerRef.current = null;
    };
  }, [exportXml]);

  useEffect(() => {
    const modeler = modelerRef.current;
    if (!modeler) return;
    if (effectiveXml === lastExportedXmlRef.current) return;

    let cancelled = false;
    setImportError("");
    void modeler
      .importXML(effectiveXml)
      .then(() => {
        if (cancelled) return;
        lastExportedXmlRef.current = effectiveXml;
        const canvas = modeler.get("canvas") as { zoom: (arg?: string | number) => number };
        canvas.zoom("fit-viewport");
      })
      .catch((error: unknown) => {
        if (!cancelled) {
          setImportError(error instanceof Error ? error.message : String(error));
        }
      });

    return () => {
      cancelled = true;
    };
  }, [effectiveXml]);

  const updateBasicProperty = useCallback((field: "name", value: string) => {
    const modeler = modelerRef.current;
    const element = selectedElementRef.current;
    if (!modeler || !element) return;
    const modeling = modeler.get("modeling") as {
      updateProperties: (el: unknown, props: Record<string, unknown>) => void;
    };
    modeling.updateProperties(element, { [field]: value });
    setSelected(readSelectedState(element));
  }, []);

  const updateBpmpExtension = useCallback(
    (extensionType: string, attrs: Record<string, string>) => {
      const modeler = modelerRef.current;
      const element = selectedElementRef.current;
      if (!modeler || !element) return;

      const moddle = modeler.get("moddle") as {
        create: (type: string, props?: Record<string, unknown>) => BpmnModdleElement;
      };
      const modeling = modeler.get("modeling") as {
        updateProperties: (el: unknown, props: Record<string, unknown>) => void;
      };

      const bo = element.businessObject;
      const existingValues = Array.isArray(bo.extensionElements?.values)
        ? bo.extensionElements.values
        : [];
      const fullType = `bpmp:${extensionType}`;
      const prevExt = existingValues.find((item) => item.$type === fullType);
      const nextProps: Record<string, unknown> = {};
      if (prevExt) {
        for (const [k, v] of Object.entries(prevExt)) {
          if (k !== "$type" && k !== "$parent" && v !== undefined) {
            nextProps[k] = v;
          }
        }
      }
      for (const [k, v] of Object.entries(attrs)) {
        if (v) {
          nextProps[k] = v;
        } else {
          delete nextProps[k];
        }
      }
      const nextExt = moddle.create(fullType, nextProps);
      const nextValues = prevExt
        ? existingValues.map((item) => (item === prevExt ? nextExt : item))
        : [...existingValues, nextExt];
      const nextExtensionElements = moddle.create("bpmn:ExtensionElements", {
        values: nextValues,
      });
      modeling.updateProperties(element, { extensionElements: nextExtensionElements });
      setSelected(readSelectedState(element));
    },
    [],
  );

  const focusElement = useCallback((elementId?: string) => {
    const modeler = modelerRef.current;
    if (!modeler || !elementId) return;
    const registry = modeler.get("elementRegistry") as {
      get: (id: string) => BpmnCanvasElement | undefined;
    };
    const selection = modeler.get("selection") as { select: (el: unknown) => void };
    const canvas = modeler.get("canvas") as {
      scrollToElement?: (el: unknown) => void;
    };
    const target = registry.get(elementId);
    if (target) {
      selection.select(target);
      canvas.scrollToElement?.(target);
    }
  }, []);

  const handleImportFile = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const file = event.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    lastExportedXmlRef.current = "";
    onChangeRef.current(text);
    event.target.value = "";
    if (onValidateDraft) {
      void onValidateDraft();
    }
  };

  const handleDownloadXml = async (): Promise<void> => {
    const exported = (await exportXml()) ?? effectiveXml;
    const blob = new Blob([exported], { type: "application/xml" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "process.bpmn";
    link.click();
    URL.revokeObjectURL(url);
  };

  const runCommand = (action: "undo" | "redo" | "zoomIn" | "zoomOut" | "fit") => {
    const modeler = modelerRef.current;
    if (!modeler) return;
    if (action === "undo" || action === "redo") {
      const stack = modeler.get("commandStack") as { undo: () => void; redo: () => void };
      stack[action]();
      return;
    }
    const canvas = modeler.get("canvas") as { zoom: (arg?: string | number) => number };
    if (action === "fit") {
      canvas.zoom("fit-viewport");
    } else {
      const current = canvas.zoom();
      canvas.zoom(action === "zoomIn" ? current * 1.15 : current / 1.15);
    }
  };

  return (
    <Paper variant="outlined" sx={{ overflow: "hidden" }}>
      <Stack
        direction="row"
        spacing={1}
        alignItems="center"
        justifyContent="space-between"
        flexWrap="wrap"
        sx={{ px: 2, py: 1, borderBottom: "1px solid", borderColor: "divider", bgcolor: "background.default" }}
      >
        <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
          <Typography variant="subtitle2">BPMN 2.0 Modeler (bpmn-js)</Typography>
          <Chip
            size="small"
            color={dialectInfo.ok ? (dialectInfo.dialect === "bpmp" ? "success" : "info") : "error"}
            label={dialectInfo.label}
          />
          {dialectInfo.executionPlatform ? (
            <Chip size="small" variant="outlined" label={dialectInfo.executionPlatform} />
          ) : null}
        </Stack>

        <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
          <Button size="small" variant="outlined" onClick={() => runCommand("undo")}>
            Undo
          </Button>
          <Button size="small" variant="outlined" onClick={() => runCommand("redo")}>
            Redo
          </Button>
          <Button size="small" variant="outlined" onClick={() => runCommand("zoomOut")}>
            -
          </Button>
          <Button size="small" variant="outlined" onClick={() => runCommand("fit")}>
            Fit
          </Button>
          <Button size="small" variant="outlined" onClick={() => runCommand("zoomIn")}>
            +
          </Button>
          <input
            ref={fileInputRef}
            type="file"
            accept=".bpmn,.xml"
            style={{ display: "none" }}
            onChange={(e) => void handleImportFile(e)}
          />
          <Button size="small" variant="outlined" onClick={() => fileInputRef.current?.click()}>
            Import BPMN
          </Button>
          <Button size="small" variant="outlined" onClick={() => void handleDownloadXml()}>
            Export XML
          </Button>
          {onValidateDraft ? (
            <Button size="small" variant="outlined" onClick={() => void onValidateDraft()}>
              Validate
            </Button>
          ) : null}
          {onSaveDraft ? (
            <Button
              size="small"
              variant="contained"
              disabled={saving || !dialectInfo.ok}
              onClick={async () => {
                const current = (await exportXml()) ?? effectiveXml;
                await onSaveDraft(current);
              }}
            >
              {saving ? "Saving..." : "Save Draft"}
            </Button>
          ) : null}
        </Stack>
      </Stack>

      {!dialectInfo.ok ? (
        <Alert severity="error" sx={{ borderRadius: 0 }}>
          <strong>{dialectInfo.conflictCode}</strong>: {dialectInfo.conflictDetail}
        </Alert>
      ) : null}

      {importError ? (
        <Alert severity="error" sx={{ borderRadius: 0 }}>
          BPMN import error: {importError}
        </Alert>
      ) : null}

      <Box sx={{ display: "grid", gridTemplateColumns: { xs: "1fr", lg: "1fr 320px" }, minHeight: 620 }}>
        <Box
          ref={containerRef}
          sx={{
            height: 620,
            width: "100%",
            bgcolor: "#ffffff",
            borderRight: { lg: "1px solid" },
            borderColor: "divider",
          }}
        />

        <Box sx={{ p: 2, overflowY: "auto", maxHeight: 620, bgcolor: "background.paper" }}>
          <Typography variant="subtitle2" gutterBottom>
            Canonical BPMP Properties (urn:bpmp:bpmn:v1)
          </Typography>
          {!selected ? (
            <Typography variant="body2" color="text.secondary">
              Chọn một phần tử trên canvas bpmn-js để chỉnh sửa thuộc tính canonical tương thích BE compiler.
            </Typography>
          ) : (
            <Stack spacing={1.5}>
              <Chip size="small" variant="outlined" label={`${selected.type} · ${selected.id}`} />
              <TextField
                size="small"
                label="Name"
                value={selected.name}
                onChange={(e) => updateBasicProperty("name", e.target.value)}
                fullWidth
              />

              {selected.type === "bpmn:ServiceTask" || selected.type === "bpmn:SendTask" ? (
                <>
                  <Divider />
                  <Typography variant="caption" color="text.secondary">
                    bpmp:taskDefinition (tương thích zeebe:taskDefinition / camunda:topic)
                  </Typography>
                  <TextField
                    size="small"
                    label="Worker Type (bpmp:taskDefinition@type)"
                    value={selected.taskType}
                    onChange={(e) =>
                      updateBpmpExtension("TaskDefinition", {
                        type: e.target.value,
                        retries: selected.retries,
                      })
                    }
                    fullWidth
                  />
                  <TextField
                    size="small"
                    label="Retries"
                    value={selected.retries}
                    onChange={(e) =>
                      updateBpmpExtension("TaskDefinition", {
                        type: selected.taskType,
                        retries: e.target.value,
                      })
                    }
                    fullWidth
                  />
                </>
              ) : null}

              {selected.type === "bpmn:UserTask" ? (
                <>
                  <Divider />
                  <Typography variant="caption" color="text.secondary">
                    bpmp:assignmentDefinition & bpmp:formDefinition
                  </Typography>
                  <TextField
                    size="small"
                    label="Assignee"
                    value={selected.assignee}
                    onChange={(e) =>
                      updateBpmpExtension("AssignmentDefinition", {
                        assignee: e.target.value,
                        candidateGroups: selected.candidateGroups,
                        assignmentPolicyRef: selected.assignmentPolicyRef,
                      })
                    }
                    fullWidth
                  />
                  <TextField
                    size="small"
                    label="Candidate Groups"
                    value={selected.candidateGroups}
                    onChange={(e) =>
                      updateBpmpExtension("AssignmentDefinition", {
                        assignee: selected.assignee,
                        candidateGroups: e.target.value,
                        assignmentPolicyRef: selected.assignmentPolicyRef,
                      })
                    }
                    fullWidth
                  />
                  <TextField
                    size="small"
                    label="Assignment Policy Ref"
                    value={selected.assignmentPolicyRef}
                    onChange={(e) =>
                      updateBpmpExtension("AssignmentDefinition", {
                        assignee: selected.assignee,
                        candidateGroups: selected.candidateGroups,
                        assignmentPolicyRef: e.target.value,
                      })
                    }
                    fullWidth
                  />
                  <TextField
                    size="small"
                    label="Form Key"
                    value={selected.formKey}
                    onChange={(e) => updateBpmpExtension("FormDefinition", { formKey: e.target.value })}
                    fullWidth
                  />
                </>
              ) : null}

              {selected.type === "bpmn:CallActivity" ? (
                <>
                  <Divider />
                  <TextField
                    size="small"
                    label="Called Process ID (bpmp:calledElement)"
                    value={selected.calledProcessId}
                    onChange={(e) =>
                      updateBpmpExtension("CalledElement", { processId: e.target.value })
                    }
                    fullWidth
                  />
                </>
              ) : null}

              {selected.type === "bpmn:BusinessRuleTask" ? (
                <>
                  <Divider />
                  <TextField
                    size="small"
                    label="Decision ID (bpmp:calledDecision)"
                    value={selected.decisionId}
                    onChange={(e) =>
                      updateBpmpExtension("CalledDecision", {
                        decisionId: e.target.value,
                        resultVariable: selected.resultVariable,
                      })
                    }
                    fullWidth
                  />
                  <TextField
                    size="small"
                    label="Result Variable"
                    value={selected.resultVariable}
                    onChange={(e) =>
                      updateBpmpExtension("CalledDecision", {
                        decisionId: selected.decisionId,
                        resultVariable: e.target.value,
                      })
                    }
                    fullWidth
                  />
                </>
              ) : null}

              {selected.type === "bpmn:ReceiveTask" ||
              selected.type === "bpmn:IntermediateCatchEvent" ? (
                <>
                  <Divider />
                  <TextField
                    size="small"
                    label="Correlation Key (bpmp:subscription)"
                    value={selected.correlationKey}
                    onChange={(e) =>
                      updateBpmpExtension("Subscription", { correlationKey: e.target.value })
                    }
                    fullWidth
                  />
                </>
              ) : null}
            </Stack>
          )}

          {diagnostics.length > 0 ? (
            <Box sx={{ mt: 3 }}>
              <Divider sx={{ mb: 1.5 }} />
              <Typography variant="subtitle2" gutterBottom>
                Compiler Diagnostics ({diagnostics.length})
              </Typography>
              <Stack spacing={1}>
                {diagnostics.map((d, index) => (
                  <Alert
                    key={`${d.code}-${d.element_id ?? index}`}
                    severity={d.severity === "ERROR" ? "error" : d.severity === "WARNING" ? "warning" : "info"}
                    sx={{ cursor: d.element_id ? "pointer" : "default", py: 0.5 }}
                    onClick={() => focusElement(d.element_id)}
                  >
                    <Typography variant="caption" display="block" fontWeight={600}>
                      {d.code} {d.element_id ? `· ${d.element_id}` : ""}
                    </Typography>
                    <Typography variant="caption">{d.message}</Typography>
                  </Alert>
                ))}
              </Stack>
            </Box>
          ) : null}
        </Box>
      </Box>
    </Paper>
  );
}
