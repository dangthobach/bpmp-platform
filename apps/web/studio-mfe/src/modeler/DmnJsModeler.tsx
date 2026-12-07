import { useCallback, useEffect, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import DmnModeler from "dmn-js/lib/Modeler";
import "dmn-js/dist/assets/diagram-js.css";
import "dmn-js/dist/assets/dmn-js-shared.css";
import "dmn-js/dist/assets/dmn-js-drd.css";
import "dmn-js/dist/assets/dmn-js-decision-table.css";
import "dmn-js/dist/assets/dmn-js-decision-table-controls.css";
import "dmn-js/dist/assets/dmn-js-literal-expression.css";
import "dmn-js/dist/assets/dmn-font/css/dmn-embedded.css";
import { Alert, Box, Button, Chip, Paper, Stack, TextField, Typography } from "@ods/shared-ui";

export interface DmnJsModelerProps {
  xml: string;
  onChange: (nextXml: string) => void;
}

export const DEFAULT_DMN_XML = `<?xml version="1.0" encoding="UTF-8"?>
<definitions xmlns="https://www.omg.org/spec/DMN/20191111/MODEL/"
             xmlns:dmndi="https://www.omg.org/spec/DMN/20191111/DMNDI/"
             xmlns:dc="http://www.omg.org/spec/DMN/20180521/DC/"
             id="Definitions_DMN_1"
             name="Decision Model"
             namespace="urn:bpmp:dmn:v1">
  <decision id="Decision_1" name="Eligibility Decision">
    <decisionTable id="DecisionTable_1" hitPolicy="FIRST">
      <input id="Input_1" label="Amount">
        <inputExpression id="InputExpression_1" typeRef="number">
          <text>amount</text>
        </inputExpression>
      </input>
      <output id="Output_1" label="Decision" name="decision" typeRef="string" />
      <rule id="Rule_1">
        <inputEntry id="UnaryTests_1"><text>&lt;= 10000</text></inputEntry>
        <outputEntry id="LiteralExpression_1"><text>"AUTO_APPROVED"</text></outputEntry>
      </rule>
    </decisionTable>
  </decision>
  <dmndi:DMNDI>
    <dmndi:DMNDiagram id="DMNDiagram_1">
      <dmndi:DMNShape id="DMNShape_Decision_1" dmnElementRef="Decision_1">
        <dc:Bounds height="80" width="180" x="160" y="100" />
      </dmndi:DMNShape>
    </dmndi:DMNDiagram>
  </dmndi:DMNDI>
</definitions>`;

export function DmnJsModeler({ xml, onChange }: DmnJsModelerProps): ReactNode {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const modelerRef = useRef<DmnModeler | null>(null);
  const lastExportedRef = useRef<string>("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [view, setView] = useState<"visual" | "xml">("visual");
  const [error, setError] = useState("");

  const effectiveXml = xml.trim().includes("<decision") ? xml : DEFAULT_DMN_XML;

  const exportXml = useCallback(async (): Promise<string | null> => {
    const modeler = modelerRef.current;
    if (!modeler) return null;
    try {
      const result = await modeler.saveXML({ format: true });
      if (result.xml) {
        lastExportedRef.current = result.xml;
        onChange(result.xml);
        return result.xml;
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    return null;
  }, [onChange]);

  useEffect(() => {
    if (view !== "visual") return;
    const container = containerRef.current;
    if (!container) return;

    const modeler = new DmnModeler({ container, height: 500, width: "100%" });
    modelerRef.current = modeler;
    modeler.on("views.changed", () => {
      void exportXml();
    });

    return () => {
      modeler.destroy();
      modelerRef.current = null;
    };
  }, [view, exportXml]);

  useEffect(() => {
    if (view !== "visual") return;
    const modeler = modelerRef.current;
    if (!modeler) return;
    if (effectiveXml === lastExportedRef.current) return;

    let cancelled = false;
    setError("");
    void modeler
      .importXML(effectiveXml)
      .then(() => {
        if (!cancelled) lastExportedRef.current = effectiveXml;
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [effectiveXml, view]);

  const handleImport = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const file = event.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    lastExportedRef.current = "";
    onChange(text);
    event.target.value = "";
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
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="subtitle2">DMN 1.3 Modeler (dmn-js)</Typography>
          <Chip size="small" color="info" label="OMG DMN 1.3" />
        </Stack>
        <Stack direction="row" spacing={1}>
          <Button size="small" variant={view === "visual" ? "contained" : "outlined"} onClick={() => setView("visual")}>
            Visual (dmn-js)
          </Button>
          <Button size="small" variant={view === "xml" ? "contained" : "outlined"} onClick={() => setView("xml")}>
            DMN XML
          </Button>
          <input ref={fileInputRef} type="file" accept=".dmn,.xml" style={{ display: "none" }} onChange={(e) => void handleImport(e)} />
          <Button size="small" variant="outlined" onClick={() => fileInputRef.current?.click()}>
            Import DMN
          </Button>
        </Stack>
      </Stack>

      {error ? <Alert severity="error" sx={{ borderRadius: 0 }}>DMN import error: {error}</Alert> : null}

      {view === "visual" ? (
        <Box ref={containerRef} sx={{ height: 500, width: "100%", bgcolor: "#ffffff" }} />
      ) : (
        <Box sx={{ p: 2 }}>
          <TextField
            size="small"
            label="DMN XML"
            multiline
            minRows={12}
            fullWidth
            inputProps={{ "aria-label": "DMN XML draft", style: { fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace", fontSize: 12.5 } }}
            value={xml}
            onChange={(e) => onChange(e.target.value)}
          />
        </Box>
      )}
    </Paper>
  );
}
