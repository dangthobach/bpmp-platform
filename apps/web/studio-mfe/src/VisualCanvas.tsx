import { useMemo, useState } from "react";
import { Box, Button, Chip, Divider, Paper, SectionCard, Stack, TextField, Typography } from "@ods/shared-ui";
import { canRemoveCanvasNode, inspectBpmn, insertParallelBranch, insertTaskBeforeEnd, removeCanvasNode, renameCanvasNode, type CanvasNode, type EditableTaskKind } from "./bpmnCanvas";

const labels: Record<string, string> = {
  startEvent: "Start event",
  endEvent: "End event",
  serviceTask: "Service task",
  userTask: "User task",
  scriptTask: "Script task",
  exclusiveGateway: "Exclusive gateway",
  parallelGateway: "Parallel gateway",
};

function nodeAccent(type: string): { border: string; bg: string; badge: string } {
  if (type === "startEvent") return { border: "#16a34a", bg: "#f0fdf4", badge: "#15803d" };
  if (type === "endEvent") return { border: "#dc2626", bg: "#fef2f2", badge: "#b91c1c" };
  if (type === "serviceTask") return { border: "#7c3aed", bg: "#f5f3ff", badge: "#6d28d9" };
  if (type.includes("Gateway")) return { border: "#d97706", bg: "#fffbeb", badge: "#b45309" };
  return { border: "#228255", bg: "#f3faf6", badge: "#176b45" };
}

export function BpmnCanvas({ source, onChange }: { source: string; onChange: (value: string) => void }) {
  const inspection = useMemo(() => inspectBpmn(source), [source]);
  const [selectedId, setSelectedId] = useState("");
  const selected = inspection.nodes.find((node) => node.id === selectedId) ?? inspection.nodes[0];

  const add = (kind: EditableTaskKind) => {
    if (!selected) return;
    const changed = inspection.topology === "gateway" ? insertParallelBranch(source, selected.id, kind) : insertTaskBeforeEnd(source, kind);
    if (changed) {
      const next = inspectBpmn(changed);
      const created = next.nodes.find((item) => !inspection.nodes.some((existing) => existing.id === item.id));
      if (created) setSelectedId(created.id);
      onChange(changed);
    }
  };

  const renderNode = (item: CanvasNode) => {
    const isSelected = selected?.id === item.id;
    const accent = nodeAccent(item.type);
    return (
      <Button
        key={item.id}
        type="button"
        variant={isSelected ? "contained" : "outlined"}
        disabled={!inspection.editable}
        onClick={() => setSelectedId(item.id)}
        sx={{
          display: "grid",
          gap: 0.35,
          minWidth: 168,
          p: 1.5,
          borderRadius: 2,
          textTransform: "none",
          textAlign: "left",
          borderWidth: isSelected ? 2 : 1.5,
          borderColor: isSelected ? "primary.main" : accent.border,
          bgcolor: isSelected ? "primary.main" : accent.bg,
          color: isSelected ? "#ffffff" : "#1e293b",
          boxShadow: isSelected ? "0 4px 12px rgba(34,130,85,0.22)" : "0 1px 2px rgba(15,23,42,0.05)",
          "&:hover": {
            bgcolor: isSelected ? "primary.dark" : "#ffffff",
            borderColor: accent.border,
          },
        }}
      >
        <Typography component="strong" sx={{ fontSize: "0.72rem", fontWeight: 800, textTransform: "uppercase", letterSpacing: "0.04em", color: isSelected ? "#dcfce7" : accent.badge }}>
          {labels[item.type] ?? item.type}
        </Typography>
        <Typography component="span" sx={{ fontSize: "0.875rem", fontWeight: 700, color: "inherit" }}>
          {item.name || item.id}
        </Typography>
        <Typography component="small" sx={{ fontSize: "0.72rem", fontFamily: "monospace", opacity: 0.8, color: "inherit" }}>
          {item.id}
        </Typography>
      </Button>
    );
  };

  const statusText = inspection.editable ? (inspection.topology === "gateway" ? "Gateway flow" : "Editable path") : "Source view";

  return (
    <SectionCard
      title="Process canvas"
      subtitle="Linear paths and paired one-level gateways are editable. Use Modeler IDE for full Pools, Swimlanes & multi-branch BPMN."
      action={<Chip role="status" size="small" label={statusText} color={inspection.editable ? "success" : "default"} variant="outlined" />}
    >
      <Stack spacing={2.5} aria-label="Visual BPMN editor">
        {inspection.reason ? (
          <Typography role="status" variant="body2" color="text.secondary">
            {inspection.reason}
          </Typography>
        ) : null}

        <Paper
          variant="outlined"
          sx={{
            p: 3,
            borderRadius: 2,
            bgcolor: "#fafcfa",
            backgroundImage: "radial-gradient(#cbd5e1 1px, transparent 1px)",
            backgroundSize: "18px 18px",
            overflowX: "auto",
          }}
        >
          <Stack direction="row" spacing={1.5} sx={{ alignItems: "center", minHeight: 110 }} aria-label="BPMN flow">
            {inspection.topology === "gateway" && inspection.branches ? (
              <Stack spacing={1.5} alignItems="center" sx={{ width: "100%" }}>
                {renderNode(inspection.nodes[0]!)}
                <Typography color="text.secondary" fontWeight={700}>↓</Typography>
                {renderNode(inspection.nodes[1]!)}
                <Stack direction="row" spacing={2} alignItems="stretch" sx={{ flexWrap: "wrap", justifyContent: "center" }}>
                  {inspection.branches.map((branch, index) => (
                    <Paper variant="outlined" key={branch[0]!.id} sx={{ p: 1.5, display: "grid", gap: 1, borderRadius: 2, bgcolor: "#ffffff" }}>
                      <Chip size="small" label={`Path ${index + 1}`} variant="outlined" />
                      {renderNode(branch[0]!)}
                      <Typography variant="caption" color="text.secondary" align="center">Join</Typography>
                    </Paper>
                  ))}
                </Stack>
                {renderNode(inspection.nodes.at(-2)!)}
                <Typography color="text.secondary" fontWeight={700}>↓</Typography>
                {renderNode(inspection.nodes.at(-1)!)}
              </Stack>
            ) : (
              inspection.nodes.map((item, index) => (
                <Stack key={item.id} direction="row" spacing={1.5} alignItems="center">
                  {index > 0 ? <Typography aria-hidden="true" sx={{ color: "#64748b", fontWeight: 800, fontSize: "1.1rem" }}>→</Typography> : null}
                  {renderNode(item)}
                </Stack>
              ))
            )}
          </Stack>
        </Paper>

        <Divider />

        <Stack direction={{ xs: "column", md: "row" }} spacing={2.5} justifyContent="space-between" alignItems={{ md: "flex-start" }}>
          <Stack spacing={1}>
            <Typography variant="caption" color="text.secondary" sx={{ fontWeight: 700, textTransform: "uppercase", letterSpacing: "0.05em" }}>
              Quick Insert
            </Typography>
            <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 1 }}>
              <Button type="button" variant="outlined" size="small" disabled={!inspection.editable || inspection.topology !== "linear"} onClick={() => add("serviceTask")}>
                Add service task
              </Button>
              <Button type="button" variant="outlined" size="small" disabled={!inspection.editable || inspection.topology !== "linear"} onClick={() => add("userTask")}>
                Add user task
              </Button>
              {inspection.topology === "gateway" && selected?.id === inspection.splitGatewayId && selected?.type === "parallelGateway" ? (
                <Button type="button" variant="outlined" size="small" disabled={inspection.branches!.length >= 8} onClick={() => add("serviceTask")}>
                  Add parallel path
                </Button>
              ) : null}
            </Stack>
          </Stack>

          {selected ? (
            <Paper variant="outlined" sx={{ p: 2, borderRadius: 2, bgcolor: "#fbfdfb", minWidth: { xs: "100%", md: 320 } }}>
              <Stack spacing={1.5}>
                <Stack direction="row" justifyContent="space-between" alignItems="center">
                  <Typography variant="subtitle2" sx={{ fontWeight: 750 }}>Selected element</Typography>
                  <Chip size="small" label={labels[selected.type] ?? selected.type} variant="outlined" />
                </Stack>
                <TextField
                  size="small"
                  fullWidth
                  label="Display name"
                  inputProps={{ "aria-label": "Canvas element name" }}
                  disabled={!inspection.editable}
                  value={selected.name}
                  onChange={(event) => {
                    const changed = renameCanvasNode(source, selected.id, event.target.value);
                    if (changed) onChange(changed);
                  }}
                />
                <Stack direction="row" justifyContent="space-between" alignItems="center">
                  <Typography variant="caption" color="text.secondary" sx={{ fontFamily: "monospace" }}>
                    ID: {selected.id}
                  </Typography>
                  {selected.type !== "startEvent" && selected.type !== "endEvent" ? (
                    <Button
                      type="button"
                      size="small"
                      color="error"
                      variant="outlined"
                      disabled={!canRemoveCanvasNode(source, selected.id)}
                      onClick={() => {
                        const changed = removeCanvasNode(source, selected.id);
                        if (changed) { setSelectedId(""); onChange(changed); }
                      }}
                    >
                      Remove element
                    </Button>
                  ) : <Box />}
                </Stack>
              </Stack>
            </Paper>
          ) : null}
        </Stack>
      </Stack>
    </SectionCard>
  );
}
