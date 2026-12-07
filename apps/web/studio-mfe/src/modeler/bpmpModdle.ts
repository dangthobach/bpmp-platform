/**
 * Canonical BPMP moddle descriptor for bpmn-js (`urn:bpmp:bpmn:v1`).
 * Kept in lockstep with `contracts/bpmn/bpmp-moddle.json` and
 * `apps/rust/bpmn-compiler/src/dialect.rs`.
 */
export const BPMP_CANONICAL_NAMESPACE = "urn:bpmp:bpmn:v1";

export const bpmpModdleDescriptor = {
  name: "BPMP Canonical BPMN Extensions",
  uri: BPMP_CANONICAL_NAMESPACE,
  prefix: "bpmp",
  xml: {
    tagAlias: "lowerCase",
  },
  types: [
    {
      name: "TaskDefinition",
      superClass: ["Element"],
      properties: [
        { name: "type", isAttr: true, type: "String" },
        { name: "retries", isAttr: true, type: "String" },
        { name: "implementationRef", isAttr: true, type: "String" },
        { name: "implementationVersion", isAttr: true, type: "String" },
        { name: "slaMilliseconds", isAttr: true, type: "Integer" },
      ],
    },
    {
      name: "AssignmentDefinition",
      superClass: ["Element"],
      properties: [
        { name: "assignee", isAttr: true, type: "String" },
        { name: "candidateGroups", isAttr: true, type: "String" },
        { name: "candidateUsers", isAttr: true, type: "String" },
        { name: "assignmentPolicyRef", isAttr: true, type: "String" },
        { name: "priority", isAttr: true, type: "String" },
      ],
    },
    {
      name: "FormDefinition",
      superClass: ["Element"],
      properties: [
        { name: "formKey", isAttr: true, type: "String" },
        { name: "formId", isAttr: true, type: "String" },
        { name: "bindingType", isAttr: true, type: "String" },
      ],
    },
    {
      name: "TaskSchedule",
      superClass: ["Element"],
      properties: [
        { name: "dueDate", isAttr: true, type: "String" },
        { name: "followUpDate", isAttr: true, type: "String" },
      ],
    },
    {
      name: "Subscription",
      superClass: ["Element"],
      properties: [{ name: "correlationKey", isAttr: true, type: "String" }],
    },
    {
      name: "IoMapping",
      superClass: ["Element"],
      properties: [
        { name: "inputParameters", type: "Input", isMany: true },
        { name: "outputParameters", type: "Output", isMany: true },
      ],
    },
    {
      name: "Input",
      superClass: ["Element"],
      properties: [
        { name: "source", isAttr: true, type: "String" },
        { name: "target", isAttr: true, type: "String" },
      ],
    },
    {
      name: "Output",
      superClass: ["Element"],
      properties: [
        { name: "source", isAttr: true, type: "String" },
        { name: "target", isAttr: true, type: "String" },
      ],
    },
    {
      name: "Async",
      superClass: ["Element"],
      properties: [
        { name: "before", isAttr: true, type: "Boolean", default: false },
        { name: "after", isAttr: true, type: "Boolean", default: false },
        { name: "exclusive", isAttr: true, type: "Boolean", default: true },
      ],
    },
    {
      name: "ExecutionListener",
      superClass: ["Element"],
      properties: [
        { name: "eventType", isAttr: true, type: "String" },
        { name: "type", isAttr: true, type: "String" },
        { name: "retries", isAttr: true, type: "String" },
      ],
    },
    {
      name: "TaskListener",
      superClass: ["Element"],
      properties: [
        { name: "eventType", isAttr: true, type: "String" },
        { name: "type", isAttr: true, type: "String" },
        { name: "retries", isAttr: true, type: "String" },
      ],
    },
    {
      name: "CalledElement",
      superClass: ["Element"],
      properties: [
        { name: "processId", isAttr: true, type: "String" },
        { name: "version", isAttr: true, type: "String" },
        { name: "propagateAllChildVariables", isAttr: true, type: "Boolean", default: true },
      ],
    },
    {
      name: "CalledDecision",
      superClass: ["Element"],
      properties: [
        { name: "decisionId", isAttr: true, type: "String" },
        { name: "resultVariable", isAttr: true, type: "String" },
      ],
    },
    {
      name: "Properties",
      superClass: ["Element"],
      properties: [{ name: "properties", type: "Property", isMany: true }],
    },
    {
      name: "Property",
      superClass: ["Element"],
      properties: [
        { name: "name", isAttr: true, type: "String" },
        { name: "value", isAttr: true, type: "String" },
        { name: "type", isAttr: true, type: "String" },
      ],
    },
  ],
  enumerations: [],
  associations: [],
};
