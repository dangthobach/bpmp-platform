import { useCallback, useEffect, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import CmmnModeler from "cmmn-js/lib/Modeler";
import "cmmn-js/dist/assets/diagram-js.css";
import "cmmn-js/dist/assets/cmmn-font/css/cmmn-embedded.css";
import {
  Alert,
  Box,
  Button,
  Chip,
  Paper,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@ods/shared-ui";

export interface CmmnVersionItem {
  id: string;
  tag: string;
  fileName?: string;
  xml: string;
  status: "ACTIVE" | "SUPERSEDED" | "DRAFT";
  updatedAt: string;
}

export interface CmmnJsModelerProps {
  xml: string;
  onChange: (nextXml: string) => void;
  onSaveCaseModel?: (xml: string) => Promise<void>;
  saving?: boolean;
}

export const DEFAULT_CMMN_XML = `<?xml version="1.0" encoding="UTF-8"?>
<cmmn:definitions xmlns:dc="http://www.omg.org/spec/CMMN/20151109/DC"
                  xmlns:di="http://www.omg.org/spec/CMMN/20151109/DI"
                  xmlns:cmmndi="http://www.omg.org/spec/CMMN/20151109/CMMNDI"
                  xmlns:cmmn="http://www.omg.org/spec/CMMN/20151109/MODEL"
                  id="Definitions_Case_1"
                  targetNamespace="http://bpmn.io/schema/cmmn">
  <cmmn:case id="Case_1" name="New Case Model">
    <cmmn:casePlanModel id="CasePlanModel_1" name="Case Plan">
      <cmmn:planItem id="PlanItem_1" definitionRef="HumanTask_1" />
      <cmmn:humanTask id="HumanTask_1" name="Review Case" />
    </cmmn:casePlanModel>
  </cmmn:case>
  <cmmndi:CMMNDI>
    <cmmndi:CMMNDiagram id="CMMNDiagram_1">
      <cmmndi:Size width="500" height="500" />
      <cmmndi:CMMNShape id="DI_CasePlanModel_1" cmmnElementRef="CasePlanModel_1">
        <dc:Bounds x="114" y="63" width="400" height="250" />
        <cmmndi:CMMNLabel />
      </cmmndi:CMMNShape>
      <cmmndi:CMMNShape id="PlanItem_1_di" cmmnElementRef="PlanItem_1">
        <dc:Bounds x="150" y="110" width="100" height="80" />
        <cmmndi:CMMNLabel />
      </cmmndi:CMMNShape>
    </cmmndi:CMMNDiagram>
  </cmmndi:CMMNDI>
</cmmn:definitions>`;

export function CmmnJsModeler({
  xml,
  onChange,
  onSaveCaseModel,
  saving = false,
}: CmmnJsModelerProps): ReactNode {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const modelerRef = useRef<CmmnModeler | null>(null);
  const lastExportedXmlRef = useRef<string>("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [importError, setImportError] = useState("");
  const [newTag, setNewTag] = useState("v1.1");
  const [versions, setVersions] = useState<CmmnVersionItem[]>(() => [
    {
      id: "cmmn-v1",
      tag: "v1.0",
      fileName: "starter.cmmn",
      xml: xml.trim() ? xml : DEFAULT_CMMN_XML,
      status: "ACTIVE",
      updatedAt: new Date().toLocaleTimeString("vi-VN"),
    },
  ]);
  const [selectedVersionId, setSelectedVersionId] = useState("cmmn-v1");

  const effectiveXml = xml.trim() ? xml : DEFAULT_CMMN_XML;

  const exportXml = useCallback((): Promise<string | null> => {
    const modeler = modelerRef.current;
    if (!modeler) return Promise.resolve(null);
    return new Promise((resolve) => {
      modeler.saveXML({ format: true }, (err, savedXml) => {
        if (err || !savedXml) {
          if (err) setImportError(err.message);
          resolve(null);
          return;
        }
        lastExportedXmlRef.current = savedXml;
        onChange(savedXml);
        resolve(savedXml);
      });
    });
  }, [onChange]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const modeler = new CmmnModeler({ container });
    modelerRef.current = modeler;

    const eventBus = modeler.get("eventBus");
    eventBus.on("commandStack.changed", () => {
      void exportXml();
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

    setImportError("");
    modeler.importXML(effectiveXml, (err) => {
      if (err) {
        setImportError(err.message);
        return;
      }
      lastExportedXmlRef.current = effectiveXml;
      modeler.get("canvas").zoom("fit-viewport");
    });
  }, [effectiveXml]);

  const addVersion = (versionXml: string, tag: string, fileName?: string, activate = false) => {
    const id = `cmmn-${Date.now()}`;
    setVersions((prev) => [
      {
        id,
        tag: tag.trim() || `v1.${prev.length}`,
        fileName,
        xml: versionXml,
        status: activate ? "ACTIVE" : "DRAFT",
        updatedAt: new Date().toLocaleTimeString("vi-VN"),
      },
      ...prev.map((v) => (activate && v.status === "ACTIVE" ? { ...v, status: "SUPERSEDED" as const } : v)),
    ]);
    setSelectedVersionId(id);
  };

  const activateVersion = (id: string) => {
    setVersions((prev) =>
      prev.map((v) => ({
        ...v,
        status: v.id === id ? "ACTIVE" : v.status === "ACTIVE" ? "SUPERSEDED" : v.status,
      })),
    );
    const chosen = versions.find((v) => v.id === id);
    if (chosen) {
      lastExportedXmlRef.current = "";
      onChange(chosen.xml);
      setSelectedVersionId(id);
    }
  };

  const handleImportFile = async (event: ChangeEvent<HTMLInputElement>): Promise<void> => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    const text = await file.text();
    lastExportedXmlRef.current = "";
    onChange(text);
    const tag = newTag.trim() || `v1.${versions.length}`;
    addVersion(text, tag, file.name, false);
    setNewTag(`v1.${versions.length + 1}`);
  };

  const handleDownloadXml = async (): Promise<void> => {
    const exported = (await exportXml()) ?? effectiveXml;
    const blob = new Blob([exported], { type: "application/xml" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "case-model.cmmn";
    link.click();
    URL.revokeObjectURL(url);
  };

  const runCommand = (action: "undo" | "redo" | "zoomIn" | "zoomOut" | "fit") => {
    const modeler = modelerRef.current;
    if (!modeler) return;
    if (action === "undo" || action === "redo") {
      modeler.get("commandStack")[action]();
      return;
    }
    const canvas = modeler.get("canvas");
    if (action === "fit") {
      canvas.zoom("fit-viewport");
    } else {
      const current = canvas.zoom();
      canvas.zoom(action === "zoomIn" ? current * 1.15 : current / 1.15);
    }
  };

  const activeVersion = versions.find((v) => v.status === "ACTIVE");

  return (
    <Stack spacing={2}>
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
            <Typography variant="subtitle2">CMMN 1.1 Case Modeler (cmmn-js)</Typography>
            <Chip size="small" color="info" label="OMG CMMN 1.1" />
            {activeVersion ? <Chip size="small" color="success" label={`Active: ${activeVersion.tag}`} /> : null}
          </Stack>

          <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap">
            <Button size="small" variant="outlined" onClick={() => runCommand("undo")}>Undo</Button>
            <Button size="small" variant="outlined" onClick={() => runCommand("redo")}>Redo</Button>
            <Button size="small" variant="outlined" onClick={() => runCommand("zoomOut")}>-</Button>
            <Button size="small" variant="outlined" onClick={() => runCommand("fit")}>Fit</Button>
            <Button size="small" variant="outlined" onClick={() => runCommand("zoomIn")}>+</Button>
            <input ref={fileInputRef} type="file" accept=".cmmn,.xml" style={{ display: "none" }} onChange={(e) => void handleImportFile(e)} />
            <Button size="small" variant="contained" onClick={() => fileInputRef.current?.click()}>
              Import .cmmn file
            </Button>
            <Button size="small" variant="outlined" onClick={() => void handleDownloadXml()}>Export CMMN</Button>
            {onSaveCaseModel ? (
              <Button
                size="small"
                variant="contained"
                disabled={saving}
                onClick={async () => {
                  const current = (await exportXml()) ?? effectiveXml;
                  await onSaveCaseModel(current);
                }}
              >
                {saving ? "Saving..." : "Save Case"}
              </Button>
            ) : null}
          </Stack>
        </Stack>

        {importError ? <Alert severity="error" sx={{ borderRadius: 0 }}>CMMN import error: {importError}</Alert> : null}
        <Box ref={containerRef} sx={{ height: 540, width: "100%", bgcolor: "#ffffff" }} />
      </Paper>

      <Paper variant="outlined" sx={{ p: 2 }}>
        <Stack direction="row" spacing={1.5} alignItems="center" justifyContent="space-between" flexWrap="wrap" sx={{ mb: 1.5 }}>
          <Box>
            <Typography variant="subtitle2">CMMN Versions ({versions.length})</Typography>
            <Typography variant="caption" color="text.secondary">
              1 project có thể lưu nhiều phiên bản CMMN — chỉ duy nhất 1 phiên bản được ACTIVE tại một thời điểm.
            </Typography>
          </Box>
          <Stack direction="row" spacing={1} alignItems="center">
            <TextField size="small" label="Version tag" value={newTag} onChange={(e) => setNewTag(e.target.value)} sx={{ width: 130 }} />
            <Button
              size="small"
              variant="outlined"
              onClick={async () => {
                const current = (await exportXml()) ?? effectiveXml;
                addVersion(current, newTag, undefined, false);
                setNewTag(`v1.${versions.length + 1}`);
              }}
            >
              Save as version
            </Button>
          </Stack>
        </Stack>

        <TableContainer component={Paper} variant="outlined" sx={{ borderRadius: 2 }}>
          <Table size="small">
            <TableHead>
              <TableRow>
                <TableCell>Tag</TableCell>
                <TableCell>Source</TableCell>
                <TableCell>Status</TableCell>
                <TableCell>Updated</TableCell>
                <TableCell align="right">Actions</TableCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {versions.map((v) => (
                <TableRow key={v.id} selected={v.id === selectedVersionId} hover>
                  <TableCell sx={{ fontWeight: 700 }}>{v.tag}</TableCell>
                  <TableCell sx={{ fontFamily: "monospace", fontSize: "0.78rem" }}>{v.fileName ?? "canvas"}</TableCell>
                  <TableCell>
                    <Chip
                      size="small"
                      color={v.status === "ACTIVE" ? "success" : v.status === "DRAFT" ? "warning" : "default"}
                      label={v.status}
                    />
                  </TableCell>
                  <TableCell>{v.updatedAt}</TableCell>
                  <TableCell align="right">
                    <Stack direction="row" spacing={1} justifyContent="flex-end">
                      <Button
                        size="small"
                        variant="outlined"
                        onClick={() => {
                          lastExportedXmlRef.current = "";
                          onChange(v.xml);
                          setSelectedVersionId(v.id);
                        }}
                      >
                        Open
                      </Button>
                      <Button
                        size="small"
                        variant={v.status === "ACTIVE" ? "outlined" : "contained"}
                        color="success"
                        disabled={v.status === "ACTIVE"}
                        onClick={() => activateVersion(v.id)}
                      >
                        {v.status === "ACTIVE" ? "Active" : "Set Active"}
                      </Button>
                    </Stack>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </TableContainer>
      </Paper>
    </Stack>
  );
}
