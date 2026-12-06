import { ProcessDefinition, BPMNNode } from './types/bpm';

function escapeXml(value: string | undefined | null): string {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function nodeDimensions(node: BPMNNode): { width: number; height: number } {
  if (node.type.includes('Event')) return { width: 36, height: 36 };
  if (node.type.includes('Gateway')) return { width: 50, height: 50 };
  if (node.type === 'dataStore' || node.type === 'dataObject') return { width: 48, height: 50 };
  return { width: 120, height: 64 };
}

/**
 * Generates BPMN 2.0 XML with full Camunda 8 (Zeebe), Flowable 7, and BPMNDI layout compatibility.
 */
export function generateBpmnXml(process: ProcessDefinition): string {
  const isCamunda = process.engine === 'Camunda';
  const safeKey = escapeXml(process.key || 'process_1');
  const safeName = escapeXml(process.name || process.key || 'Process');
  const namespaces = isCamunda
    ? `xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
  xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
  xmlns:zeebe="http://camunda.org/schema/zeebe/1.0"
  xmlns:modeler="http://camunda.org/schema/modeler/1.0"`
    : `xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"
  xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI"
  xmlns:dc="http://www.omg.org/spec/DD/20100524/DC"
  xmlns:di="http://www.omg.org/spec/DD/20100524/DI"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
  xmlns:flowable="http://flowable.org/bpmn"`;

  const pools = process.pools || [
    {
      id: `Pool_${safeKey}`,
      name: process.name,
      participantRef: `Participant_${safeKey}`,
      x: 30,
      y: 30,
      width: 1200,
      height: 700,
      lanes: [
        { id: 'Lane_RM', name: 'Cán Bộ Bán Hàng & Tiếp Nhận (RM / Sales)', actorRole: 'NCLOS SALE', actorType: 'HUMAN' as const, y: 30, height: 220 },
        { id: 'Lane_Underwriter', name: 'Thẩm Định & Kiểm Soát (Credit Underwriter)', actorRole: 'NCLOS B CO', actorType: 'HUMAN' as const, y: 250, height: 240 },
        { id: 'Lane_Core', name: 'Tự Động Hóa Core Banking (Workers / STP)', actorRole: 'ZEEBE_WORKER', actorType: 'SYSTEM' as const, y: 490, height: 240 },
      ],
    },
  ];

  const collaborationXml = `  <bpmn:collaboration id="Collaboration_${safeKey}">
${pools.map((pool) => `    <bpmn:participant id="${escapeXml(pool.id)}" name="${escapeXml(pool.name)}" processRef="${safeKey}" />`).join('\n')}
  </bpmn:collaboration>`;

  const laneSetXml = `    <bpmn:laneSet id="LaneSet_${safeKey}">
${pools
  .flatMap((p) => p.lanes)
  .map(
    (lane) => `      <bpmn:lane id="${escapeXml(lane.id)}" name="${escapeXml(lane.name)}">
${process.nodes
  .filter((n) => n.laneId === lane.id || (!n.laneId && lane.id.includes('Underwriter')))
  .map((n) => `        <bpmn:flowNodeRef>${escapeXml(n.id)}</bpmn:flowNodeRef>`)
  .join('\n')}
      </bpmn:lane>`,
  )
  .join('\n')}
    </bpmn:laneSet>`;

  const flowNodesXml = process.nodes
    .map((node) => {
      const extElements: string[] = [];
      const id = escapeXml(node.id);
      const name = escapeXml(node.name);

      if (isCamunda) {
        if (node.type === 'serviceTask' && (node.jobType || node.id)) {
          const jobType = escapeXml(node.jobType || `${node.id.toLowerCase()}-worker`);
          const retries = node.jobRetries ?? 3;
          extElements.push(`        <zeebe:taskDefinition type="${jobType}" retries="${retries}" />`);
        }
        if (node.type === 'userTask') {
          const candidateGroups = escapeXml(
            node.candidateGroups?.length ? node.candidateGroups.join(', ') : node.assigneeRole || 'NCLOS B CO',
          );
          extElements.push(`        <zeebe:assignmentDefinition candidateGroups="${candidateGroups}" />`);
          if (node.formKey) {
            extElements.push(`        <zeebe:formDefinition formKey="${escapeXml(node.formKey)}" />`);
          }
        }
        if (node.type === 'businessRuleTask') {
          const decisionId = escapeXml(node.calledDecision?.decisionId || `${node.id}_decision`);
          const resultVar = escapeXml(node.calledDecision?.resultVariable || 'decisionResult');
          extElements.push(`        <zeebe:calledDecision decisionId="${decisionId}" resultVariable="${resultVar}" />`);
        }
        if (node.type === 'callActivity') {
          const procId = escapeXml(node.calledElement?.processId || 'sub_process_contract');
          extElements.push(`        <zeebe:calledElement processId="${procId}" propagateAllChildVariables="true" />`);
        }
        if (node.ioMapping && (node.ioMapping.inputs.length > 0 || node.ioMapping.outputs.length > 0)) {
          const inputsXml = node.ioMapping.inputs
            .map((i) => `          <zeebe:input source="${escapeXml(i.source)}" target="${escapeXml(i.target)}" />`)
            .join('\n');
          const outputsXml = node.ioMapping.outputs
            .map((o) => `          <zeebe:output source="${escapeXml(o.source)}" target="${escapeXml(o.target)}" />`)
            .join('\n');
          extElements.push(`        <zeebe:ioMapping>\n${inputsXml}\n${outputsXml}\n        </zeebe:ioMapping>`);
        }
      } else {
        if (node.type === 'userTask') {
          const candidateGroups = escapeXml(
            node.candidateGroups?.length ? node.candidateGroups.join(',') : node.assigneeRole || 'NCLOS B CO',
          );
          extElements.push(`        <flowable:candidateGroups>${candidateGroups}</flowable:candidateGroups>`);
          if (node.formKey) {
            extElements.push(`        <flowable:formKey>${escapeXml(node.formKey)}</flowable:formKey>`);
          }
        }
        if (node.type === 'serviceTask') {
          extElements.push(`        <flowable:delegateExpression>\${${id}ServiceDelegate}</flowable:delegateExpression>`);
        }
      }

      if (node.executionListeners && node.executionListeners.length > 0) {
        node.executionListeners.forEach((l) => {
          extElements.push(
            `        <${isCamunda ? 'zeebe:executionListener' : 'flowable:executionListener'} event="${escapeXml(l.event)}" delegateExpression="${escapeXml(l.value)}" />`,
          );
        });
      }

      const extXml =
        extElements.length > 0
          ? `\n      <bpmn:extensionElements>\n${extElements.join('\n')}\n      </bpmn:extensionElements>`
          : '';

      const multiInstanceXml = node.multiInstance
        ? `\n      <bpmn:multiInstanceLoopCharacteristics isSequential="${node.multiInstance.isSequential}">
        ${node.multiInstance.inputCollection ? `<bpmn:loopDataInputRef>${escapeXml(node.multiInstance.inputCollection)}</bpmn:loopDataInputRef>` : ''}
        ${node.multiInstance.inputElement ? `<bpmn:inputDataItem name="${escapeXml(node.multiInstance.inputElement)}" />` : ''}
        ${node.multiInstance.completionCondition ? `<bpmn:completionCondition>${escapeXml(node.multiInstance.completionCondition)}</bpmn:completionCondition>` : ''}
      </bpmn:multiInstanceLoopCharacteristics>`
        : '';

      switch (node.type) {
        case 'startEvent':
        case 'messageStartEvent':
        case 'timerStartEvent':
          return `    <bpmn:startEvent id="${id}" name="${name}">${extXml}${multiInstanceXml}\n    </bpmn:startEvent>`;
        case 'userTask':
          return `    <bpmn:userTask id="${id}" name="${name}"${!isCamunda && node.assigneeRole ? ` flowable:candidateGroups="${escapeXml(node.assigneeRole)}"` : ''}>${extXml}${multiInstanceXml}\n    </bpmn:userTask>`;
        case 'serviceTask':
          return `    <bpmn:serviceTask id="${id}" name="${name}">${extXml}${multiInstanceXml}\n    </bpmn:serviceTask>`;
        case 'businessRuleTask':
          return `    <bpmn:businessRuleTask id="${id}" name="${name}">${extXml}\n    </bpmn:businessRuleTask>`;
        case 'scriptTask':
          return `    <bpmn:scriptTask id="${id}" name="${name}" scriptFormat="${escapeXml(node.scriptFormat || 'feel')}">
      <bpmn:script>${escapeXml(node.scriptBody || '// script expression')}</bpmn:script>${extXml}\n    </bpmn:scriptTask>`;
        case 'sendTask':
          return `    <bpmn:sendTask id="${id}" name="${name}">${extXml}\n    </bpmn:sendTask>`;
        case 'receiveTask':
          return `    <bpmn:receiveTask id="${id}" name="${name}" messageRef="Message_${id}">${extXml}\n    </bpmn:receiveTask>`;
        case 'callActivity':
          return `    <bpmn:callActivity id="${id}" name="${name}">${extXml}\n    </bpmn:callActivity>`;
        case 'exclusiveGateway':
          return `    <bpmn:exclusiveGateway id="${id}" name="${name}" />`;
        case 'parallelGateway':
          return `    <bpmn:parallelGateway id="${id}" name="${name}" />`;
        case 'inclusiveGateway':
          return `    <bpmn:inclusiveGateway id="${id}" name="${name}" />`;
        case 'eventBasedGateway':
          return `    <bpmn:eventBasedGateway id="${id}" name="${name}" />`;
        case 'intermediateCatchEvent':
        case 'intermediateTimerEvent':
        case 'intermediateMessageEvent':
          return `    <bpmn:intermediateCatchEvent id="${id}" name="${name}">${extXml}\n    </bpmn:intermediateCatchEvent>`;
        case 'boundaryTimerEvent':
          return `    <bpmn:boundaryEvent id="${id}" name="${name}" attachedToRef="${escapeXml(node.id.replace('boundary_', ''))}">
      <bpmn:timerEventDefinition />
    </bpmn:boundaryEvent>`;
        case 'boundaryErrorEvent':
          return `    <bpmn:boundaryEvent id="${id}" name="${name}" attachedToRef="${escapeXml(node.id.replace('boundary_', ''))}">
      <bpmn:errorEventDefinition errorCode="${escapeXml(node.errorCode || 'ERR_RETRY')}" />
    </bpmn:boundaryEvent>`;
        case 'endEvent':
        case 'terminateEndEvent':
        case 'errorEndEvent':
          return `    <bpmn:endEvent id="${id}" name="${name}">${node.type === 'terminateEndEvent' ? '\n      <bpmn:terminateEventDefinition />' : node.type === 'errorEndEvent' ? `\n      <bpmn:errorEventDefinition errorCode="${escapeXml(node.errorCode || 'ERR_END')}" />` : ''}\n    </bpmn:endEvent>`;
        case 'dataStore':
          return `    <bpmn:dataStoreReference id="${id}" name="${name}" />`;
        case 'dataObject':
          return `    <bpmn:dataObjectReference id="${id}" name="${name}" />`;
        case 'textAnnotation':
          return `    <bpmn:textAnnotation id="${id}">
      <bpmn:text>${name}</bpmn:text>
    </bpmn:textAnnotation>`;
        default:
          return `    <bpmn:task id="${id}" name="${name}">${extXml}\n    </bpmn:task>`;
      }
    })
    .join('\n');

  const sequenceFlowsXml = process.edges
    .map((e) => {
      const conditionXml = e.condition
        ? `\n      <bpmn:conditionExpression xsi:type="bpmn:tFormalExpression">${escapeXml(e.condition)}</bpmn:conditionExpression>`
        : '';
      return `    <bpmn:sequenceFlow id="${escapeXml(e.id)}" sourceRef="${escapeXml(e.source)}" targetRef="${escapeXml(e.target)}"${e.label ? ` name="${escapeXml(e.label)}"` : ''}>${conditionXml}\n    </bpmn:sequenceFlow>`;
    })
    .join('\n');

  const nodeMap = new Map(process.nodes.map((n) => [n.id, n]));
  const shapesXml = process.nodes
    .map((node) => {
      const { width, height } = nodeDimensions(node);
      return `      <bpmndi:BPMNShape id="${escapeXml(node.id)}_di" bpmnElement="${escapeXml(node.id)}">
        <dc:Bounds x="${Math.round(node.x)}" y="${Math.round(node.y)}" width="${width}" height="${height}" />
      </bpmndi:BPMNShape>`;
    })
    .join('\n');

  const edgesDiXml = process.edges
    .map((edge) => {
      const src = nodeMap.get(edge.source);
      const tgt = nodeMap.get(edge.target);
      if (!src || !tgt) return '';
      const srcDim = nodeDimensions(src);
      const tgtDim = nodeDimensions(tgt);
      const sx = Math.round(src.x + srcDim.width / 2);
      const sy = Math.round(src.y + srcDim.height / 2);
      const tx = Math.round(tgt.x + tgtDim.width / 2);
      const ty = Math.round(tgt.y + tgtDim.height / 2);
      return `      <bpmndi:BPMNEdge id="${escapeXml(edge.id)}_di" bpmnElement="${escapeXml(edge.id)}">
        <di:waypoint x="${sx}" y="${sy}" />
        <di:waypoint x="${tx}" y="${ty}" />
      </bpmndi:BPMNEdge>`;
    })
    .filter(Boolean)
    .join('\n');

  return `<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions ${namespaces}
  id="Definitions_${safeKey}"
  targetNamespace="http://bpmn.io/schema/bpmn"
  exporter="BPMP Studio Modeler"
  exporterVersion="2.0.0">
${collaborationXml}
  <bpmn:process id="${safeKey}" name="${safeName}" isExecutable="true">
${laneSetXml}
${flowNodesXml}
${sequenceFlowsXml}
  </bpmn:process>
  <bpmndi:BPMNDiagram id="BPMNDiagram_${safeKey}">
    <bpmndi:BPMNPlane id="BPMNPlane_${safeKey}" bpmnElement="${safeKey}">
${shapesXml}
${edgesDiXml}
    </bpmndi:BPMNPlane>
  </bpmndi:BPMNDiagram>
</bpmn:definitions>`;
}
