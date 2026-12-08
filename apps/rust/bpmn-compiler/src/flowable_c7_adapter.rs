//! Flowable / Camunda 7 / Activiti BPMN 2.0 extension adapter and unknown-extension policy.
//!
//! Normalizes safe C7/Flowable attributes (`assignee`, `candidateGroups`, `candidateUsers`,
//! `formKey`, `topic`, `dueDate`, `priority`, `asyncBefore`, `asyncAfter`, `exclusive`) into
//! canonical `urn:bpmp:bpmn:v1` extension properties, and fails closed with `BPMP-C201` on
//! unsupported Java delegate attributes (`class`, `delegateExpression`).

use bpmp_domain_core::CompilationProfile;

/// Policy governing unrecognized non-BPMN extension elements/attributes.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum UnknownExtensionPolicy {
    /// Strict profile: reject unknown extension elements/attributes.
    Reject,
    /// Standard profile: emit a conversion warning and preserve metadata.
    WarnAndPreserve,
}

impl UnknownExtensionPolicy {
    pub const fn for_profile(profile: CompilationProfile) -> Self {
        match profile {
            CompilationProfile::Strict => Self::Reject,
            CompilationProfile::Standard => Self::WarnAndPreserve,
        }
    }
}

/// Canonical mapping outcome for a Flowable / Camunda 7 / Activiti extension attribute.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum FlowableAttributeMapping {
    /// Mapped to a canonical `(element_name, property_name, value)` triple under `urn:bpmp:bpmn:v1`.
    Canonical {
        element_name: &'static str,
        property_name: &'static str,
        value: String,
    },
    /// Explicitly unsupported Java runtime hook (`BPMP-C201`).
    UnsupportedJavaDelegate {
        code: &'static str,
        attribute: String,
        detail: String,
    },
    /// Unknown attribute governed by [`UnknownExtensionPolicy`].
    Unknown { attribute: String },
}

/// Maps a single Flowable / Camunda 7 / Activiti attribute local name + value into
/// canonical BPMP extension metadata.
pub fn map_c7_flowable_attribute(local_name: &str, value: &str) -> FlowableAttributeMapping {
    let trimmed = value.trim();
    match local_name {
        "topic" => FlowableAttributeMapping::Canonical {
            element_name: "taskDefinition",
            property_name: "type",
            value: trimmed.to_owned(),
        },
        "assignee" => FlowableAttributeMapping::Canonical {
            element_name: "assignmentDefinition",
            property_name: "assignee",
            value: trimmed.to_owned(),
        },
        "candidateGroups" => FlowableAttributeMapping::Canonical {
            element_name: "assignmentDefinition",
            property_name: "candidateGroups",
            value: trimmed.to_owned(),
        },
        "candidateUsers" => FlowableAttributeMapping::Canonical {
            element_name: "assignmentDefinition",
            property_name: "candidateUsers",
            value: trimmed.to_owned(),
        },
        "priority" => FlowableAttributeMapping::Canonical {
            element_name: "assignmentDefinition",
            property_name: "priority",
            value: trimmed.to_owned(),
        },
        "formKey" => FlowableAttributeMapping::Canonical {
            element_name: "formDefinition",
            property_name: "formKey",
            value: trimmed.to_owned(),
        },
        "dueDate" => FlowableAttributeMapping::Canonical {
            element_name: "taskSchedule",
            property_name: "dueDate",
            value: trimmed.to_owned(),
        },
        "followUpDate" => FlowableAttributeMapping::Canonical {
            element_name: "taskSchedule",
            property_name: "followUpDate",
            value: trimmed.to_owned(),
        },
        "asyncBefore" | "async" => FlowableAttributeMapping::Canonical {
            element_name: "asyncContinuation",
            property_name: "before",
            value: trimmed.to_owned(),
        },
        "asyncAfter" => FlowableAttributeMapping::Canonical {
            element_name: "asyncContinuation",
            property_name: "after",
            value: trimmed.to_owned(),
        },
        "exclusive" => FlowableAttributeMapping::Canonical {
            element_name: "asyncContinuation",
            property_name: "exclusive",
            value: trimmed.to_owned(),
        },
        "class" | "delegateExpression" => FlowableAttributeMapping::UnsupportedJavaDelegate {
            code: "BPMP-C201",
            attribute: local_name.to_owned(),
            detail: format!(
                "Java delegate attribute '{local_name}=\"{trimmed}\"' is not executable on BPMP; migrate to bpmp:taskDefinition@type external worker or WASM module"
            ),
        },
        _ => FlowableAttributeMapping::Unknown {
            attribute: local_name.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_flowable_and_c7_attributes_to_canonical_bpmp() {
        assert_eq!(
            map_c7_flowable_attribute("topic", "credit-check"),
            FlowableAttributeMapping::Canonical {
                element_name: "taskDefinition",
                property_name: "type",
                value: "credit-check".into(),
            }
        );
        assert_eq!(
            map_c7_flowable_attribute("formKey", "loan_intake_v1"),
            FlowableAttributeMapping::Canonical {
                element_name: "formDefinition",
                property_name: "formKey",
                value: "loan_intake_v1".into(),
            }
        );
        assert!(matches!(
            map_c7_flowable_attribute("delegateExpression", "${loanService}"),
            FlowableAttributeMapping::UnsupportedJavaDelegate {
                code: "BPMP-C201",
                ..
            }
        ));
    }

    #[test]
    fn selects_unknown_extension_policy_by_profile() {
        assert_eq!(
            UnknownExtensionPolicy::for_profile(CompilationProfile::Strict),
            UnknownExtensionPolicy::Reject
        );
        assert_eq!(
            UnknownExtensionPolicy::for_profile(CompilationProfile::Standard),
            UnknownExtensionPolicy::WarnAndPreserve
        );
    }
}
