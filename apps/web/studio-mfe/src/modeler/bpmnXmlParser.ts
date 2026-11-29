import type { BPMNEdge, BPMNNode, BPMNPoolDefinition, BPMNodeType, ProcessDefinition } from "./types/bpm";

const TAG_TO_NODE_TYPE: Record<string, BPMNodeType> = {
  startEvent: "startEvent",
  endEvent: "endEvent",
  userTask: "userTask",
  serviceTask: "serviceTask",
  businessRuleTask: "businessRuleTask",
  scriptTask: "scriptTask",
  sendTask: "sendTask",
  receiveTask: "receiveTask",
  callActivity: "callActivity",
  subProcess: "subProcess",
  exclusiveGateway: "exclusiveGateway",
  parallelGateway: "parallelGateway",
  inclusiveGateway: "inclusiveGateway",
  eventBasedGateway: "eventBasedGateway",
  intermediateCatchEvent: "intermediateCatchEvent",
  boundaryEvent: "boundaryTimerEvent",
};

function defaultDimensions(type: BPMNodeType): { width: number; height: number } {
  if (type.includes("Event")) return { width: 36, height: 36 };
  if (type.includes("Gateway")) return { width: 50, height: 50 };
  return { width: 150, height: 64 };
}

function localName(el: Element): string {
  return el.localName || el.tagName.replace(/^[^:]+:/, "");
}

function childElements(el: Element): Element[] {
  const out: Element[] = [];
  for (let i = 0; i < el.children.length; i += 1) {
    const child = el.children.item(i);
    if (child) out.push(child);
  }
  return out;
}

export function createStarterProcessDefinition(
  key = "new-process",
  name = "New Process",
  id = "",
): ProcessDefinition {
  return {
    id: id || key,
    key,
    name,
    version: 1,
    status: "draft",
    engine: "Camunda",
    creator: "studio",
    checkinUser: "studio",
    createdAt: new Date().toISOString().slice(0, 10),
    description: "BPMN 2.0 workflow authored in BPMP Studio",
    category: "Banking",
    nodes: [
      { id: "start", name: "Khởi tạo hồ sơ", type: "startEvent", x: 140, y: 260, width: 36, height: 36, laneId: "lane_sales", poolId: "pool_bank" },
      { id: "task_intake", name: "Tiếp nhận & Kiểm tra", type: "userTask", x: 280, y: 246, width: 150, height: 64, assigneeRole: "NCLOS SALE", laneId: "lane_sales", poolId: "pool_bank", slaHours: 8 },
      { id: "gw_check", name: "Đủ điều kiện?", type: "exclusiveGateway", x: 500, y: 253, width: 50, height: 50, laneId: "lane_sales", poolId: "pool_bank" },
      { id: "task_underwrite", name: "Thẩm định hồ sơ", type: "userTask", x: 620, y: 430, width: 150, height: 64, assigneeRole: "NCLOS B CO", laneId: "lane_underwriting", poolId: "pool_bank", slaHours: 24 },
      { id: "task_approve", name: "Phê duyệt tín dụng", type: "userTask", x: 850, y: 670, width: 150, height: 64, assigneeRole: "NCLOS CA", laneId: "lane_approver", poolId: "pool_bank", slaHours: 16 },
      { id: "task_core", name: "Tích hợp Core Banking", type: "serviceTask", x: 1080, y: 860, width: 150, height: 64, jobType: "core-banking-disburse", jobRetries: 3, laneId: "lane_automated", poolId: "pool_bank" },
      { id: "end", name: "Hoàn thành", type: "endEvent", x: 1300, y: 874, width: 36, height: 36, laneId: "lane_automated", poolId: "pool_bank" },
    ],
    edges: [
      { id: "flow_1", source: "start", target: "task_intake" },
      { id: "flow_2", source: "task_intake", target: "gw_check" },
      { id: "flow_3", source: "gw_check", target: "task_underwrite", label: "Hợp lệ" },
      { id: "flow_4", source: "task_underwrite", target: "task_approve", label: "Đạt" },
      { id: "flow_5", source: "task_approve", target: "task_core", label: "Phê duyệt" },
      { id: "flow_6", source: "task_core", target: "end" },
    ],
  };
}

/**
 * Exception-safe bidirectional parser from BPMN 2.0 XML into the Modeler's ProcessDefinition.
 * Preserves bpmndi:BPMNShape coordinates when present, and falls back to clean topological layout otherwise.
 */
export function parseBpmnXmlToProcessDefinition(
  xml: string,
  meta: { id?: string; key?: string; name?: string; version?: number; description?: string } = {},
): ProcessDefinition {
  const fallback = createStarterProcessDefinition(meta.key || "process", meta.name || "Untitled Process", meta.id || "");
  if (!xml || typeof xml !== "string" || typeof DOMParser === "undefined") {
    return fallback;
  }

  try {
    const parser = new DOMParser();
    const doc = parser.parseFromString(xml, "application/xml");
    if (doc.getElementsByTagName("parsererror").length > 0) {
      return fallback;
    }

    const allElements = Array.from(doc.getElementsByTagName("*"));
    const processEl = allElements.find((el) => localName(el) === "process");
    if (!processEl) {
      return fallback;
    }

    // Collect BPMNDI coordinates if present
    const boundsByRef = new Map<string, { x: number; y: number; width: number; height: number }>();
    for (const el of allElements) {
      if (localName(el) === "BPMNShape") {
        const ref = el.getAttribute("bpmnElement");
        const boundsEl = childElements(el).find((c) => localName(c) === "Bounds");
        if (ref && boundsEl) {
          const x = Number(boundsEl.getAttribute("x"));
          const y = Number(boundsEl.getAttribute("y"));
          const width = Number(boundsEl.getAttribute("width"));
          const height = Number(boundsEl.getAttribute("height"));
          if (Number.isFinite(x) && Number.isFinite(y)) {
            boundsByRef.set(ref, {
              x,
              y,
              width: Number.isFinite(width) && width > 0 ? width : 140,
              height: Number.isFinite(height) && height > 0 ? height : 64,
            });
          }
        }
      }
    }

    // Parse Pools & Lanes if present
    const laneByNodeId = new Map<string, { laneId: string; poolId: string }>();
    const pools: BPMNPoolDefinition[] = [];
    const participants = allElements.filter((el) => localName(el) === "participant");
    const laneSets = childElements(processEl).filter((el) => localName(el) === "laneSet");
    if (participants.length > 0 && laneSets.length > 0) {
      const firstParticipant = participants[0];
      if (firstParticipant) {
        const pId = firstParticipant.getAttribute("id") || "pool_main";
        const pBounds = boundsByRef.get(pId) ?? { x: 40, y: 120, width: 1200, height: 420 };
        const lanes: BPMNPoolDefinition["lanes"] = [];
        let cursorY = pBounds.y;
        for (const ls of laneSets) {
          for (const laneEl of childElements(ls).filter((c) => localName(c) === "lane")) {
            const laneId = laneEl.getAttribute("id") || `lane_${lanes.length + 1}`;
            const lBounds = boundsByRef.get(laneId);
            const height = lBounds?.height ?? 160;
            lanes.push({
              id: laneId,
              name: laneEl.getAttribute("name") || laneId,
              actorRole: laneId,
              actorType: "HUMAN",
              color: "#f8fafc",
              y: lBounds?.y ?? cursorY,
              height,
            });
            for (const refEl of childElements(laneEl).filter((c) => localName(c) === "flowNodeRef")) {
              const nodeRef = refEl.textContent?.trim();
              if (nodeRef) laneByNodeId.set(nodeRef, { laneId, poolId: pId });
            }
            cursorY += height;
          }
        }
        if (lanes.length > 0) {
          pools.push({
            id: pId,
            name: firstParticipant.getAttribute("name") || "Main Process Pool",
            participantRef: pId,
            x: pBounds.x,
            y: pBounds.y,
            width: pBounds.width,
            height: Math.max(pBounds.height, cursorY - pBounds.y),
            lanes,
          });
        }
      }
    }

    const nodes: BPMNNode[] = [];
    const edges: BPMNEdge[] = [];
    let autoIndex = 0;

    for (const child of childElements(processEl)) {
      const tag = localName(child);
      if (tag === "sequenceFlow") {
        const id = child.getAttribute("id") || `flow_${edges.length + 1}`;
        const source = child.getAttribute("sourceRef") || "";
        const target = child.getAttribute("targetRef") || "";
        if (!source || !target) continue;
        const condEl = childElements(child).find((c) => localName(c) === "conditionExpression");
        edges.push({
          id,
          source,
          target,
          label: child.getAttribute("name") || undefined,
          condition: condEl?.textContent?.trim() || undefined,
        });
        continue;
      }

      let mappedType = TAG_TO_NODE_TYPE[tag];
      if (!mappedType) continue;

      // Refine event subtype from child eventDefinition
      const childTags = new Set(childElements(child).map((c) => localName(c)));
      if (tag === "startEvent") {
        if (childTags.has("timerEventDefinition")) mappedType = "timerStartEvent";
        else if (childTags.has("messageEventDefinition")) mappedType = "messageStartEvent";
      } else if (tag === "endEvent") {
        if (childTags.has("terminateEventDefinition")) mappedType = "terminateEndEvent";
        else if (childTags.has("errorEventDefinition")) mappedType = "errorEndEvent";
      } else if (tag === "intermediateCatchEvent") {
        if (childTags.has("timerEventDefinition")) mappedType = "intermediateTimerEvent";
        else if (childTags.has("messageEventDefinition")) mappedType = "intermediateMessageEvent";
      } else if (tag === "boundaryEvent") {
        mappedType = childTags.has("errorEventDefinition") ? "boundaryErrorEvent" : "boundaryTimerEvent";
      }

      const id = child.getAttribute("id") || `${tag}_${autoIndex + 1}`;
      const name = child.getAttribute("name") || id;
      const dims = defaultDimensions(mappedType);
      const savedBounds = boundsByRef.get(id);
      const x = savedBounds ? savedBounds.x : 160 + (autoIndex % 6) * 210;
      const y = savedBounds ? savedBounds.y : 220 + Math.floor(autoIndex / 6) * 140;
      autoIndex += 1;

      const laneInfo = laneByNodeId.get(id);
      const node: BPMNNode = {
        id,
        name,
        type: mappedType,
        x,
        y,
        width: savedBounds?.width ?? dims.width,
        height: savedBounds?.height ?? dims.height,
        ...(laneInfo ? { poolId: laneInfo.poolId, laneId: laneInfo.laneId } : {}),
      };

      // Extract Zeebe / Camunda extension elements if present
      const extEl = childElements(child).find((c) => localName(c) === "extensionElements");
      if (extEl) {
        for (const extChild of childElements(extEl)) {
          const extTag = localName(extChild);
          if (extTag === "taskDefinition") {
            node.jobType = extChild.getAttribute("type") || undefined;
            const retries = Number(extChild.getAttribute("retries"));
            if (Number.isFinite(retries)) node.jobRetries = retries;
          } else if (extTag === "assignmentDefinition") {
            node.assigneeRole = extChild.getAttribute("assignee") || undefined;
            const groups = extChild.getAttribute("candidateGroups");
            if (groups) node.candidateGroups = groups.split(",").map((g) => g.trim()).filter(Boolean);
          } else if (extTag === "formDefinition") {
            node.formKey = extChild.getAttribute("formKey") || extChild.getAttribute("formId") || undefined;
          } else if (extTag === "calledDecision") {
            node.calledDecision = {
              decisionId: extChild.getAttribute("decisionId") || "",
              resultVariable: extChild.getAttribute("resultVariable") || "result",
            };
          }
        }
      }

      nodes.push(node);
    }

    if (nodes.length === 0) {
      return fallback;
    }

    const processKey = meta.key || processEl.getAttribute("id") || "process";
    const processName = meta.name || processEl.getAttribute("name") || processKey;

    return {
      id: meta.id || processKey,
      key: processKey,
      name: processName,
      version: meta.version ?? 1,
      status: "draft",
      engine: "Camunda",
      creator: "studio",
      checkinUser: "studio",
      createdAt: new Date().toISOString().slice(0, 10),
      description: meta.description || "BPMN 2.0 workflow",
      category: "Banking",
      nodes,
      edges,
      ...(pools.length > 0 ? { pools } : {}),
    };
  } catch {
    return fallback;
  }
}
