import { describe, expect, it } from "vitest";
import { detectBpmnDialect } from "./dialectDetector";

describe("detectBpmnDialect", () => {
  it("detects Camunda 8 (Zeebe) from xmlns:zeebe and executionPlatform", () => {
    const xml = `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:zeebe="http://camunda.org/schema/zeebe/1.0" xmlns:modeler="http://camunda.org/schema/modeler/1.0" exporter="Camunda Modeler" modeler:executionPlatform="Camunda Cloud"/>`;
    const res = detectBpmnDialect(xml);
    expect(res.ok).toBe(true);
    expect(res.dialect).toBe("camunda8");
    expect(res.exporter).toBe("Camunda Modeler");
    expect(res.executionPlatform).toBe("Camunda Cloud");
  });

  it("detects Camunda 7 from xmlns:camunda", () => {
    const xml = `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:camunda="http://camunda.org/schema/1.0/bpmn"/>`;
    const res = detectBpmnDialect(xml);
    expect(res.ok).toBe(true);
    expect(res.dialect).toBe("camunda7");
  });

  it("detects BPMP canonical and Plain BPMN", () => {
    const bpmp = detectBpmnDialect(
      `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmp="urn:bpmp:bpmn:v1"/>`,
    );
    expect(bpmp.ok).toBe(true);
    expect(bpmp.dialect).toBe("bpmp");

    const plain = detectBpmnDialect(
      `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"/>`,
    );
    expect(plain.ok).toBe(true);
    expect(plain.dialect).toBe("plain_bpmn");
  });

  it("fails closed with BPMP-C001 when Camunda 8 and Camunda 7 namespaces are mixed", () => {
    const mixed = `<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:zeebe="http://camunda.org/schema/zeebe/1.0" xmlns:camunda="http://camunda.org/schema/1.0/bpmn"/>`;
    const res = detectBpmnDialect(mixed);
    expect(res.ok).toBe(false);
    expect(res.conflictCode).toBe("BPMP-C001");
  });
});
