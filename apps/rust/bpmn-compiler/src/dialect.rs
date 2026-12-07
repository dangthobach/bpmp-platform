//! BPMN dialect detection and canonical namespace registry.
//!
//! Recognizes BPMP canonical (`urn:bpmp:bpmn:v1` / legacy `urn:bpmp:wir:extension:v1`),
//! Camunda 8 (`zeebe:`), Camunda 7 (`camunda:`), Flowable (`flowable:`),
//! Activiti (`activiti:`), and plain BPMN 2.0 documents.

use std::collections::BTreeSet;
use std::fmt::{self, Display};

use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::NsReader;
use serde::Serialize;

pub const BPMP_CANONICAL_NAMESPACE: &str = "urn:bpmp:bpmn:v1";
pub const BPMP_LEGACY_NAMESPACE: &str = "urn:bpmp:wir:extension:v1";
pub const ZEEBE_NAMESPACE: &str = "http://camunda.org/schema/zeebe/1.0";
pub const CAMUNDA7_NAMESPACE: &str = "http://camunda.org/schema/1.0/bpmn";
pub const CAMUNDA_MODELER_NAMESPACE: &str = "http://camunda.org/schema/modeler/1.0";
pub const FLOWABLE_NAMESPACE: &str = "http://flowable.org/bpmn";
pub const ACTIVITI_NAMESPACE: &str = "http://activiti.org/bpmn";

/// Known BPMN extension dialects supported by the canonical compiler.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BpmnDialect {
    Bpmp,
    Camunda8,
    Camunda7,
    Flowable,
    Activiti,
    PlainBpmn,
}

impl Display for BpmnDialect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Bpmp => "bpmp",
            Self::Camunda8 => "camunda8",
            Self::Camunda7 => "camunda7",
            Self::Flowable => "flowable",
            Self::Activiti => "activiti",
            Self::PlainBpmn => "plain_bpmn",
        };
        formatter.write_str(label)
    }
}

/// Result of inspecting the root `<definitions>` element of a BPMN document.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct DialectDetection {
    pub dialect: BpmnDialect,
    pub vendor_namespaces: Vec<String>,
    pub exporter: Option<String>,
    pub execution_platform: Option<String>,
}

/// Fail-closed conflict reported when incompatible vendor namespaces are mixed.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct DialectConflictError {
    pub code: &'static str,
    pub detail: String,
    pub namespaces: Vec<String>,
}

/// Structured conversion summary emitted when translating a dialect to canonical BPMP.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct ConversionReport {
    pub dialect: BpmnDialect,
    pub source_namespaces: Vec<String>,
    pub mapped_elements: usize,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

/// Returns true when the namespace URI belongs to a BPMP canonical or legacy extension.
pub fn is_bpmp_namespace(uri: &str) -> bool {
    uri == BPMP_CANONICAL_NAMESPACE || uri == BPMP_LEGACY_NAMESPACE
}

/// Returns true when the namespace URI belongs to Camunda 8 (Zeebe).
pub fn is_camunda8_namespace(uri: &str) -> bool {
    uri == ZEEBE_NAMESPACE
}

/// Returns true when the namespace URI belongs to the Camunda 7 / Flowable / Activiti family.
pub fn is_camunda7_family_namespace(uri: &str) -> bool {
    matches!(uri, CAMUNDA7_NAMESPACE | FLOWABLE_NAMESPACE | ACTIVITI_NAMESPACE)
}

/// Detects the BPMN dialect from `<definitions>` namespace declarations and exporter metadata.
///
/// # Errors
///
/// Returns `BPMP-C001` when incompatible vendor dialects (such as Camunda 8 `zeebe:` and
/// Camunda 7 `camunda:`/`flowable:`) are mixed in the same BPMN document.
pub fn detect_dialect(xml_bytes: &[u8]) -> Result<DialectDetection, DialectConflictError> {
    let mut reader = NsReader::from_reader(xml_bytes);
    let decoder = reader.decoder();
    let mut buffer = Vec::new();
    let mut vendor_namespaces = BTreeSet::new();
    let mut detected_dialects = BTreeSet::new();
    let mut exporter = None;
    let mut execution_platform = None;

    loop {
        match reader.read_resolved_event_into(&mut buffer) {
            Ok((_, Event::Start(ref element) | Event::Empty(ref element))) => {
                if element.local_name().as_ref() == b"definitions" {
                    for attribute in element.attributes().flatten() {
                        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
                        let value = attribute
                            .decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder)
                            .map_or_else(|_| String::new(), std::borrow::Cow::into_owned);

                        if key == "xmlns" || key.starts_with("xmlns:") {
                            if let Some(dialect) = classify_namespace(&value) {
                                vendor_namespaces.insert(value);
                                detected_dialects.insert(dialect);
                            }
                        } else if attribute.key.local_name().as_ref() == b"exporter"
                            && !value.trim().is_empty()
                        {
                            exporter = Some(value);
                        } else if attribute.key.local_name().as_ref() == b"executionPlatform"
                            && !value.trim().is_empty()
                        {
                            execution_platform = Some(value);
                        }
                    }
                    break;
                }
            }
            Ok((_, Event::Eof)) | Err(_) => break,
            _ => {}
        }
        buffer.clear();
    }

    let has_c8 = detected_dialects.contains(&BpmnDialect::Camunda8);
    let has_c7_family = detected_dialects.contains(&BpmnDialect::Camunda7)
        || detected_dialects.contains(&BpmnDialect::Flowable)
        || detected_dialects.contains(&BpmnDialect::Activiti);

    if has_c8 && has_c7_family {
        let namespaces: Vec<String> = vendor_namespaces.into_iter().collect();
        return Err(DialectConflictError {
            code: "BPMP-C001",
            detail: format!(
                "conflicting BPMN dialects detected (Camunda 8 zeebe mixed with Camunda 7/Flowable/Activiti): {}",
                namespaces.join(", ")
            ),
            namespaces,
        });
    }

    let dialect = if has_c8 {
        BpmnDialect::Camunda8
    } else if detected_dialects.contains(&BpmnDialect::Camunda7) {
        BpmnDialect::Camunda7
    } else if detected_dialects.contains(&BpmnDialect::Flowable) {
        BpmnDialect::Flowable
    } else if detected_dialects.contains(&BpmnDialect::Activiti) {
        BpmnDialect::Activiti
    } else if detected_dialects.contains(&BpmnDialect::Bpmp) {
        BpmnDialect::Bpmp
    } else if let Some(platform) = execution_platform.as_deref() {
        classify_execution_platform(platform)
    } else {
        BpmnDialect::PlainBpmn
    };

    Ok(DialectDetection {
        dialect,
        vendor_namespaces: vendor_namespaces.into_iter().collect(),
        exporter,
        execution_platform,
    })
}

fn classify_namespace(uri: &str) -> Option<BpmnDialect> {
    match uri {
        BPMP_CANONICAL_NAMESPACE | BPMP_LEGACY_NAMESPACE => Some(BpmnDialect::Bpmp),
        ZEEBE_NAMESPACE => Some(BpmnDialect::Camunda8),
        CAMUNDA7_NAMESPACE => Some(BpmnDialect::Camunda7),
        FLOWABLE_NAMESPACE => Some(BpmnDialect::Flowable),
        ACTIVITI_NAMESPACE => Some(BpmnDialect::Activiti),
        _ => None,
    }
}

fn classify_execution_platform(platform: &str) -> BpmnDialect {
    let lower = platform.to_ascii_lowercase();
    if lower.contains("camunda cloud") || lower.contains("zeebe") || lower.contains("camunda 8") {
        BpmnDialect::Camunda8
    } else if lower.contains("camunda platform") || lower.contains("camunda 7") {
        BpmnDialect::Camunda7
    } else if lower.contains("flowable") {
        BpmnDialect::Flowable
    } else if lower.contains("activiti") {
        BpmnDialect::Activiti
    } else {
        BpmnDialect::PlainBpmn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_camunda8_zeebe_dialect() {
        let xml = br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:zeebe="http://camunda.org/schema/zeebe/1.0" xmlns:modeler="http://camunda.org/schema/modeler/1.0" exporter="Camunda Modeler" modeler:executionPlatform="Camunda Cloud"/>"#;
        let detected = detect_dialect(xml).expect("zeebe dialect should succeed");
        assert_eq!(detected.dialect, BpmnDialect::Camunda8);
        assert_eq!(detected.exporter.as_deref(), Some("Camunda Modeler"));
        assert_eq!(detected.execution_platform.as_deref(), Some("Camunda Cloud"));
    }

    #[test]
    fn detects_camunda7_dialect() {
        let xml = br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:camunda="http://camunda.org/schema/1.0/bpmn" modeler:executionPlatform="Camunda Platform" xmlns:modeler="http://camunda.org/schema/modeler/1.0"/>"#;
        let detected = detect_dialect(xml).expect("camunda7 dialect should succeed");
        assert_eq!(detected.dialect, BpmnDialect::Camunda7);
    }

    #[test]
    fn detects_bpmp_canonical_and_plain_bpmn() {
        let bpmp_xml = br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmp="urn:bpmp:bpmn:v1"/>"#;
        assert_eq!(detect_dialect(bpmp_xml).unwrap().dialect, BpmnDialect::Bpmp);

        let plain_xml = br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"/>"#;
        assert_eq!(detect_dialect(plain_xml).unwrap().dialect, BpmnDialect::PlainBpmn);
    }

    #[test]
    fn rejects_mixed_camunda8_and_camunda7_dialects_fail_closed() {
        let mixed = br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:zeebe="http://camunda.org/schema/zeebe/1.0" xmlns:camunda="http://camunda.org/schema/1.0/bpmn"/>"#;
        let err = detect_dialect(mixed).expect_err("mixed dialects must fail closed");
        assert_eq!(err.code, "BPMP-C001");
        assert!(err.detail.contains("conflicting BPMN dialects"));
    }
}
