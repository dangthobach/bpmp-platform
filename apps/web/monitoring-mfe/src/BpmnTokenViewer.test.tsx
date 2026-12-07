import { render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { OdsThemeProvider } from "@ods/shared-ui";

const addMarker = vi.fn();
const addOverlay = vi.fn();
const clearOverlays = vi.fn();

vi.mock("bpmn-js/lib/NavigatedViewer", () => {
  return {
    default: class MockNavigatedViewer {
      importXML = vi.fn(async () => ({ warnings: [] }));
      get = vi.fn((service: string) => {
        if (service === "canvas") return { zoom: vi.fn(() => 1), addMarker };
        if (service === "overlays") return { add: addOverlay, clear: clearOverlays };
        if (service === "eventBus") return { on: vi.fn() };
        return {};
      });
      destroy = vi.fn();
    },
  };
});

import { BpmnTokenViewer } from "./BpmnTokenViewer";

describe("BpmnTokenViewer", () => {
  it("applies active, completed, and incident markers and token overlays", async () => {
    render(
      <OdsThemeProvider>
        <BpmnTokenViewer
          xml='<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"/>'
          tokens={[
            { nodeId: "Task_Done", completedCount: 2 },
            { nodeId: "Task_Run", activeCount: 3 },
            { nodeId: "Task_Err", incidentCount: 1 },
          ]}
        />
      </OdsThemeProvider>,
    );

    expect(screen.getByText("Process Instance Token Heatmap")).toBeTruthy();
    await waitFor(() => {
      expect(addMarker).toHaveBeenCalledWith("Task_Done", "bpmp-node-completed");
      expect(addMarker).toHaveBeenCalledWith("Task_Run", "bpmp-node-active");
      expect(addMarker).toHaveBeenCalledWith("Task_Err", "bpmp-node-incident");
      expect(addOverlay).toHaveBeenCalledTimes(3);
    });
  });
});
