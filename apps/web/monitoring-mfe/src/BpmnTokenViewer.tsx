import { useEffect, useRef, useState, type ReactNode } from "react";
import NavigatedViewer from "bpmn-js/lib/NavigatedViewer";
import "bpmn-js/dist/assets/diagram-js.css";
import "bpmn-js/dist/assets/bpmn-js.css";
import { Alert, Box, Button, Chip, Paper, Stack, Typography } from "@ods/shared-ui";

export interface NodeTokenSummary {
  nodeId: string;
  activeCount?: number;
  completedCount?: number;
  incidentCount?: number;
}

export interface BpmnTokenViewerProps {
  xml: string;
  tokens: NodeTokenSummary[];
  title?: string;
  onSelectNode?: (nodeId: string) => void;
}

export function BpmnTokenViewer({
  xml,
  tokens,
  title = "Process Instance Token Heatmap",
  onSelectNode,
}: BpmnTokenViewerProps): ReactNode {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const viewerRef = useRef<NavigatedViewer | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const viewer = new NavigatedViewer({ container });
    viewerRef.current = viewer;

    if (onSelectNode) {
      const eventBus = viewer.get("eventBus") as {
        on: (event: string, cb: (evt: { element?: { id?: string } }) => void) => void;
      };
      eventBus.on("element.click", (evt) => {
        if (evt.element?.id) onSelectNode(evt.element.id);
      });
    }

    return () => {
      viewer.destroy();
      viewerRef.current = null;
    };
  }, [onSelectNode]);

  useEffect(() => {
    const viewer = viewerRef.current;
    if (!viewer || !xml.trim()) return;

    let cancelled = false;
    setError("");
    void viewer
      .importXML(xml)
      .then(() => {
        if (cancelled) return;
        const canvas = viewer.get("canvas") as {
          zoom: (level?: string | number) => number;
          addMarker: (id: string, marker: string) => void;
        };
        const overlays = viewer.get("overlays") as {
          clear: () => void;
          add: (
            elementId: string,
            type: string,
            config: { position: { top?: number; bottom?: number; left?: number; right?: number }; html: string },
          ) => void;
        };

        overlays.clear();
        for (const item of tokens) {
          const active = item.activeCount ?? 0;
          const completed = item.completedCount ?? 0;
          const incidents = item.incidentCount ?? 0;

          if (incidents > 0) {
            canvas.addMarker(item.nodeId, "bpmp-node-incident");
          } else if (active > 0) {
            canvas.addMarker(item.nodeId, "bpmp-node-active");
          } else if (completed > 0) {
            canvas.addMarker(item.nodeId, "bpmp-node-completed");
          }

          if (active > 0 || incidents > 0 || completed > 0) {
            const badgeColor = incidents > 0 ? "#dc2626" : active > 0 ? "#2563eb" : "#16a34a";
            const badgeText =
              incidents > 0
                ? `! ${incidents}`
                : active > 0
                  ? `${active}`
                  : `✓ ${completed}`;
            overlays.add(item.nodeId, "token-badge", {
              position: { bottom: 14, right: 14 },
              html: `<div style="background:${badgeColor};color:#fff;font-size:11px;font-weight:700;border-radius:10px;padding:1px 6px;box-shadow:0 1px 2px rgba(0,0,0,.25);white-space:nowrap;">${badgeText}</div>`,
            });
          }
        }
        canvas.zoom("fit-viewport");
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });

    return () => {
      cancelled = true;
    };
  }, [xml, tokens]);

  const zoom = (mode: "in" | "out" | "fit") => {
    const viewer = viewerRef.current;
    if (!viewer) return;
    const canvas = viewer.get("canvas") as { zoom: (level?: string | number) => number };
    if (mode === "fit") {
      canvas.zoom("fit-viewport");
      return;
    }
    const cur = canvas.zoom();
    canvas.zoom(mode === "in" ? cur * 1.15 : cur / 1.15);
  };

  return (
    <Paper variant="outlined" sx={{ overflow: "hidden" }}>
      <style>{`
        .bpmp-node-active .djs-visual > :nth-child(1) { stroke: #2563eb !important; stroke-width: 3px !important; fill: #eff6ff !important; }
        .bpmp-node-completed .djs-visual > :nth-child(1) { stroke: #16a34a !important; stroke-width: 2.5px !important; fill: #f0fdf4 !important; }
        .bpmp-node-incident .djs-visual > :nth-child(1) { stroke: #dc2626 !important; stroke-width: 3px !important; fill: #fef2f2 !important; }
      `}</style>
      <Stack
        direction="row"
        spacing={1}
        alignItems="center"
        justifyContent="space-between"
        flexWrap="wrap"
        sx={{ px: 2, py: 1, borderBottom: "1px solid", borderColor: "divider" }}
      >
        <Stack direction="row" spacing={1} alignItems="center">
          <Typography variant="subtitle2">{title}</Typography>
          <Chip size="small" color="info" label="Active" />
          <Chip size="small" color="success" label="Completed" />
          <Chip size="small" color="error" label="Incident" />
        </Stack>
        <Stack direction="row" spacing={1}>
          <Button size="small" variant="outlined" onClick={() => zoom("out")}>-</Button>
          <Button size="small" variant="outlined" onClick={() => zoom("fit")}>Fit</Button>
          <Button size="small" variant="outlined" onClick={() => zoom("in")}>+</Button>
        </Stack>
      </Stack>

      {error ? <Alert severity="error" sx={{ borderRadius: 0 }}>Viewer error: {error}</Alert> : null}
      <Box ref={containerRef} sx={{ height: 420, width: "100%", bgcolor: "#ffffff" }} />
    </Paper>
  );
}
