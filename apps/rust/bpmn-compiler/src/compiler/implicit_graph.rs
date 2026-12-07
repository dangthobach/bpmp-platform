//! B-06: Extracted implicit-merge and implicit-fork graph normalization pass.

use std::collections::{BTreeMap, BTreeSet};

use super::{ParsedProcess, RawFlow, RawNode, RawNodeKind};

fn synthetic_gateway(kind: RawNodeKind, scope_id: Option<String>, offset: usize) -> RawNode {
    RawNode {
        kind,
        task_type: None,
        input_type: None,
        output_type: None,
        decision_ref: None,
        sla_milliseconds: None,
        compensation_handler_id: None,
        requires_compensation: false,
        is_compensation_handler: false,
        default_flow_id: None,
        enum_values: Vec::new(),
        called_element: None,
        called_version: None,
        assignment_policy_ref: None,
        form_key: None,
        result_variable: None,
        implementation_ref: None,
        implementation_version: None,
        message_ref: None,
        is_interrupting: true,
        event_trigger: None,
        event_trigger_count: 0,
        scope_id,
        multi_instance: None,
        standard_loop: None,
        ad_hoc_ordering_sequential: false,
        ad_hoc_cancel_remaining: false,
        ad_hoc_completion_condition: None,
        input_mappings: Vec::new(),
        output_mappings: Vec::new(),
        properties: Vec::new(),
        listeners: Vec::new(),
        ebg_branches: Vec::new(),
        offset,
    }
}

pub(super) fn normalize_implicit_merges(parsed: &mut ParsedProcess) {
    let mut incoming_counts: BTreeMap<String, usize> = BTreeMap::new();
    for flow in &parsed.flows {
        *incoming_counts.entry(flow.target.clone()).or_insert(0) += 1;
    }

    let candidates: Vec<(String, Option<String>, usize)> = parsed
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            let count = incoming_counts.get(id).copied().unwrap_or(0);
            let is_activity = matches!(
                node.kind,
                RawNodeKind::ServiceTask
                    | RawNodeKind::UserTask
                    | RawNodeKind::ScriptTask
                    | RawNodeKind::DecisionTask
                    | RawNodeKind::ReceiveTask
                    | RawNodeKind::ManualTask
                    | RawNodeKind::CallActivity
                    | RawNodeKind::SubProcess
                    | RawNodeKind::Transaction
                    | RawNodeKind::AdHocSubProcess
                    | RawNodeKind::IntermediateCatchEvent
                    | RawNodeKind::IntermediateThrowEvent
            );
            if is_activity && count >= 2 {
                Some((id.clone(), node.scope_id.clone(), node.offset))
            } else {
                None
            }
        })
        .collect();

    for (target_id, scope_id, offset) in candidates {
        let gateway_id = format!("__implicit_merge_{target_id}");
        if parsed.nodes.contains_key(&gateway_id) {
            continue;
        }
        for flow in &mut parsed.flows {
            if flow.target == target_id {
                flow.target.clone_from(&gateway_id);
            }
        }
        parsed.nodes.insert(
            gateway_id.clone(),
            synthetic_gateway(RawNodeKind::ExclusiveGateway, scope_id, offset),
        );
        parsed.flows.push(RawFlow {
            id: format!("__implicit_merge_flow_{target_id}"),
            source: gateway_id,
            target: target_id,
            condition: None,
            is_default: false,
            offset,
        });
    }
}

pub(super) fn normalize_implicit_forks(parsed: &mut ParsedProcess) {
    let mut outgoing_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut has_conditional: BTreeSet<String> = BTreeSet::new();
    for flow in &parsed.flows {
        *outgoing_counts.entry(flow.source.clone()).or_insert(0) += 1;
        if flow.condition.is_some() || flow.is_default {
            has_conditional.insert(flow.source.clone());
        }
    }

    let candidates: Vec<(String, Option<String>, usize)> = parsed
        .nodes
        .iter()
        .filter_map(|(id, node)| {
            let count = outgoing_counts.get(id).copied().unwrap_or(0);
            let is_activity = matches!(
                node.kind,
                RawNodeKind::ServiceTask
                    | RawNodeKind::UserTask
                    | RawNodeKind::ScriptTask
                    | RawNodeKind::DecisionTask
                    | RawNodeKind::ReceiveTask
                    | RawNodeKind::ManualTask
                    | RawNodeKind::CallActivity
                    | RawNodeKind::SubProcess
                    | RawNodeKind::Transaction
                    | RawNodeKind::AdHocSubProcess
            );
            if is_activity && count >= 2 && !has_conditional.contains(id) {
                Some((id.clone(), node.scope_id.clone(), node.offset))
            } else {
                None
            }
        })
        .collect();

    for (source_id, scope_id, offset) in candidates {
        let gateway_id = format!("__implicit_fork_{source_id}");
        if parsed.nodes.contains_key(&gateway_id) {
            continue;
        }
        for flow in &mut parsed.flows {
            if flow.source == source_id {
                flow.source.clone_from(&gateway_id);
            }
        }
        parsed.nodes.insert(
            gateway_id.clone(),
            synthetic_gateway(RawNodeKind::ParallelGateway, scope_id, offset),
        );
        parsed.flows.push(RawFlow {
            id: format!("__implicit_fork_flow_{source_id}"),
            source: source_id,
            target: gateway_id,
            condition: None,
            is_default: false,
            offset,
        });
    }
}
