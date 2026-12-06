import type { BPMNEdge, BPMNNode, ProcessDefinition } from './types/bpm';
import { parseBpmnXmlToProcessDefinition } from './bpmnXmlParser';

export type DiffStatus = 'ADDED' | 'REMOVED' | 'MODIFIED' | 'UNCHANGED';

export interface PropertyDiff {
  field: string;
  before: string;
  after: string;
}

export interface NodeDiff {
  id: string;
  name: string;
  type: string;
  status: DiffStatus;
  changes: PropertyDiff[];
}

export interface EdgeDiff {
  id: string;
  source: string;
  target: string;
  label: string;
  status: DiffStatus;
  changes: PropertyDiff[];
}

export interface XmlLineDiff {
  type: 'equal' | 'add' | 'remove';
  leftLine?: number;
  rightLine?: number;
  text: string;
}

export interface BpmnComparisonResult {
  nodes: NodeDiff[];
  edges: EdgeDiff[];
  summary: {
    nodesAdded: number;
    nodesRemoved: number;
    nodesModified: number;
    edgesAdded: number;
    edgesRemoved: number;
    edgesModified: number;
  };
  xmlDiff: XmlLineDiff[];
}

function compareNodeFields(left: BPMNNode, right: BPMNNode): PropertyDiff[] {
  const diffs: PropertyDiff[] = [];
  const check = (field: string, a: unknown, b: unknown) => {
    const sa = JSON.stringify(a ?? '');
    const sb = JSON.stringify(b ?? '');
    if (sa !== sb) {
      diffs.push({ field, before: String(a ?? ''), after: String(b ?? '') });
    }
  };
  check('name', left.name, right.name);
  check('type', left.type, right.type);
  check('laneId', left.laneId, right.laneId);
  check('assigneeRole', left.assigneeRole, right.assigneeRole);
  check('jobType', left.jobType, right.jobType);
  check('formKey', left.formKey, right.formKey);
  check('calledDecision', left.calledDecision?.decisionId, right.calledDecision?.decisionId);
  check('calledElement', left.calledElement?.processId, right.calledElement?.processId);
  check('multiInstance', left.multiInstance?.inputCollection, right.multiInstance?.inputCollection);
  return diffs;
}

function compareEdgeFields(left: BPMNEdge, right: BPMNEdge): PropertyDiff[] {
  const diffs: PropertyDiff[] = [];
  const check = (field: string, a: unknown, b: unknown) => {
    const sa = String(a ?? '');
    const sb = String(b ?? '');
    if (sa !== sb) diffs.push({ field, before: sa, after: sb });
  };
  check('source', left.source, right.source);
  check('target', left.target, right.target);
  check('label', left.label, right.label);
  check('condition', left.condition, right.condition);
  return diffs;
}

function diffXmlLines(leftXml: string, rightXml: string): XmlLineDiff[] {
  const left = leftXml.split(/\r?\n/);
  const right = rightXml.split(/\r?\n/);
  const result: XmlLineDiff[] = [];
  let i = 0;
  let j = 0;
  while (i < left.length || j < right.length) {
    if (i < left.length && j < right.length && left[i] === right[j]) {
      result.push({ type: 'equal', leftLine: i + 1, rightLine: j + 1, text: left[i] });
      i++;
      j++;
      continue;
    }
    const lookAheadRight = i < left.length ? right.slice(j + 1, j + 8).indexOf(left[i]) : -1;
    const lookAheadLeft = j < right.length ? left.slice(i + 1, i + 8).indexOf(right[j]) : -1;
    if (lookAheadRight >= 0 && (lookAheadLeft < 0 || lookAheadRight <= lookAheadLeft)) {
      result.push({ type: 'add', rightLine: j + 1, text: right[j] });
      j++;
    } else if (lookAheadLeft >= 0) {
      result.push({ type: 'remove', leftLine: i + 1, text: left[i] });
      i++;
    } else {
      if (i < left.length) {
        result.push({ type: 'remove', leftLine: i + 1, text: left[i] });
        i++;
      }
      if (j < right.length) {
        result.push({ type: 'add', rightLine: j + 1, text: right[j] });
        j++;
      }
    }
  }
  return result;
}

export function compareBpmnXml(
  leftXml: string,
  rightXml: string,
  leftMeta?: { id?: string; key?: string; name?: string },
  rightMeta?: { id?: string; key?: string; name?: string },
): BpmnComparisonResult {
  const leftDef: ProcessDefinition = parseBpmnXmlToProcessDefinition(leftXml || '<bpmn:definitions/>', leftMeta);
  const rightDef: ProcessDefinition = parseBpmnXmlToProcessDefinition(rightXml || '<bpmn:definitions/>', rightMeta);

  const leftNodes = new Map(leftDef.nodes.map((n) => [n.id, n]));
  const rightNodes = new Map(rightDef.nodes.map((n) => [n.id, n]));
  const allNodeIds = Array.from(new Set([...leftNodes.keys(), ...rightNodes.keys()]));

  const nodes: NodeDiff[] = allNodeIds.map((id) => {
    const l = leftNodes.get(id);
    const r = rightNodes.get(id);
    if (!l && r) {
      return { id, name: r.name, type: r.type, status: 'ADDED', changes: [] };
    }
    if (l && !r) {
      return { id, name: l.name, type: l.type, status: 'REMOVED', changes: [] };
    }
    const changes = compareNodeFields(l!, r!);
    return {
      id,
      name: r!.name || l!.name,
      type: r!.type,
      status: changes.length > 0 ? 'MODIFIED' : 'UNCHANGED',
      changes,
    };
  });

  const leftEdges = new Map(leftDef.edges.map((e) => [e.id, e]));
  const rightEdges = new Map(rightDef.edges.map((e) => [e.id, e]));
  const allEdgeIds = Array.from(new Set([...leftEdges.keys(), ...rightEdges.keys()]));

  const edges: EdgeDiff[] = allEdgeIds.map((id) => {
    const l = leftEdges.get(id);
    const r = rightEdges.get(id);
    if (!l && r) {
      return { id, source: r.source, target: r.target, label: r.label || '', status: 'ADDED', changes: [] };
    }
    if (l && !r) {
      return { id, source: l.source, target: l.target, label: l.label || '', status: 'REMOVED', changes: [] };
    }
    const changes = compareEdgeFields(l!, r!);
    return {
      id,
      source: r!.source,
      target: r!.target,
      label: r!.label || l!.label || '',
      status: changes.length > 0 ? 'MODIFIED' : 'UNCHANGED',
      changes,
    };
  });

  return {
    nodes,
    edges,
    summary: {
      nodesAdded: nodes.filter((n) => n.status === 'ADDED').length,
      nodesRemoved: nodes.filter((n) => n.status === 'REMOVED').length,
      nodesModified: nodes.filter((n) => n.status === 'MODIFIED').length,
      edgesAdded: edges.filter((e) => e.status === 'ADDED').length,
      edgesRemoved: edges.filter((e) => e.status === 'REMOVED').length,
      edgesModified: edges.filter((e) => e.status === 'MODIFIED').length,
    },
    xmlDiff: diffXmlLines(leftXml, rightXml),
  };
}
