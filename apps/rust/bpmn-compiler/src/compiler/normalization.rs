use std::collections::{BTreeMap, BTreeSet};

use super::{
    DiagnosticKind, ParsedProcess, RawBoundaryTrigger, RawEbgBranch, RawNodeKind, SourceLocations,
    TimerKind, feel_parser::parse_feel_expression,
};

type LinkKey = (Option<String>, String);
type LinkCatchEntries = Vec<(String, usize)>;

/// Resolves BPMN intermediate Throw/Catch Link Events at compile time within each scope.
///
/// Each Throw Link (`<bpmn:linkEventDefinition name="X"/>`) is rewired directly to the
/// outgoing target of the unique Catch Link with the same `name` in the same scope,
/// removing both link nodes so runtime pays zero overhead.
pub(super) fn resolve_link_events(parsed: &mut ParsedProcess, locations: &SourceLocations) {
    let mut catch_links: BTreeMap<LinkKey, LinkCatchEntries> = BTreeMap::new();
    let mut throw_links: Vec<(String, Option<String>, String, usize)> = Vec::new();
    for (id, node) in &parsed.nodes {
        if let Some(RawBoundaryTrigger::Link { name }) = &node.event_trigger {
            match node.kind {
                RawNodeKind::IntermediateCatchEvent => {
                    catch_links
                        .entry((node.scope_id.clone(), name.clone()))
                        .or_default()
                        .push((id.clone(), node.offset));
                }
                RawNodeKind::IntermediateThrowEvent => {
                    throw_links.push((id.clone(), node.scope_id.clone(), name.clone(), node.offset));
                }
                _ => {}
            }
        }
    }
    if catch_links.is_empty() && throw_links.is_empty() {
        return;
    }

    let mut catch_targets: BTreeMap<(Option<String>, String), (String, String)> = BTreeMap::new();
    let mut removed_nodes = BTreeSet::new();
    for (key, entries) in &catch_links {
        if entries.len() > 1 || key.1.trim().is_empty() {
            let offset = entries.last().map_or(0, |(_, off)| *off);
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: entries
                        .last()
                        .map_or_else(|| "<link>".into(), |(id, _)| id.clone()),
                    detail: format!(
                        "link catch event {:?} must have a unique non-empty name per scope",
                        key.1
                    ),
                },
            ));
            continue;
        }
        let (catch_id, catch_offset) = &entries[0];
        let outgoing: Vec<_> = parsed
            .flows
            .iter()
            .filter(|flow| flow.source == *catch_id)
            .collect();
        if outgoing.len() != 1 {
            parsed.diagnostics.push(locations.diagnostic(
                *catch_offset,
                DiagnosticKind::InvalidOutgoingCount {
                    node_id: catch_id.clone(),
                    actual: outgoing.len(),
                },
            ));
            continue;
        }
        catch_targets.insert(key.clone(), (catch_id.clone(), outgoing[0].target.clone()));
    }

    for (throw_id, scope_id, name, offset) in throw_links {
        let key = (scope_id, name.clone());
        let Some((catch_id, target)) = catch_targets.get(&key) else {
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::UnresolvedReference {
                    flow_id: throw_id,
                    missing_id: format!("link:{name}"),
                },
            ));
            continue;
        };
        for flow in &mut parsed.flows {
            if flow.target == throw_id {
                flow.target.clone_from(target);
            }
        }
        removed_nodes.insert(throw_id);
        removed_nodes.insert(catch_id.clone());
    }

    parsed
        .flows
        .retain(|flow| !removed_nodes.contains(&flow.source));
    for id in removed_nodes {
        parsed.nodes.remove(&id);
    }
}

/// Absorbs `intermediateCatchEvent` / `receiveTask` targets immediately following an
/// `eventBasedGateway` into `RawNode.ebg_branches` and rewires the gateway's outgoing flows
/// to each branch's downstream target.
#[allow(clippy::too_many_lines)]
pub(super) fn normalize_event_based_gateways(
    parsed: &mut ParsedProcess,
    locations: &SourceLocations,
) {
    let ebg_ids: Vec<(String, usize)> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::EventBasedGateway)
        .map(|(id, node)| (id.clone(), node.offset))
        .collect();
    if ebg_ids.is_empty() {
        return;
    }

    let mut absorbed = BTreeSet::new();
    for (ebg_id, offset) in ebg_ids {
        let outgoing: Vec<(String, String)> = parsed
            .flows
            .iter()
            .filter(|flow| flow.source == ebg_id)
            .map(|flow| (flow.id.clone(), flow.target.clone()))
            .collect();
        if outgoing.len() < 2 {
            parsed.diagnostics.push(locations.diagnostic(
                offset,
                DiagnosticKind::InvalidOutgoingCount {
                    node_id: ebg_id,
                    actual: outgoing.len(),
                },
            ));
            continue;
        }
        let mut branches = Vec::new();
        let mut valid = true;
        for (flow_id, catch_id) in &outgoing {
            let Some(catch_node) = parsed.nodes.get(catch_id) else {
                valid = false;
                continue;
            };
            let trigger = match catch_node.kind {
                RawNodeKind::IntermediateCatchEvent => catch_node.event_trigger.clone(),
                RawNodeKind::ReceiveTask => catch_node
                    .message_ref
                    .clone()
                    .map(|message_ref| RawBoundaryTrigger::Message { message_ref }),
                _ => {
                    parsed.diagnostics.push(locations.diagnostic(
                        catch_node.offset,
                        DiagnosticKind::InvalidBoundaryEvent {
                            boundary_id: catch_id.clone(),
                            detail: format!(
                                "eventBasedGateway {ebg_id} outgoing target {catch_id} must be an intermediateCatchEvent or receiveTask"
                            ),
                        },
                    ));
                    valid = false;
                    continue;
                }
            };
            let Some(trigger) = trigger else {
                parsed.diagnostics.push(locations.diagnostic(
                    catch_node.offset,
                    DiagnosticKind::InvalidBoundaryEvent {
                        boundary_id: catch_id.clone(),
                        detail: "eventBasedGateway branch catch event must declare a trigger"
                            .into(),
                    },
                ));
                valid = false;
                continue;
            };
            let catch_out: Vec<String> = parsed
                .flows
                .iter()
                .filter(|flow| flow.source == *catch_id)
                .map(|flow| flow.target.clone())
                .collect();
            if catch_out.len() != 1 {
                parsed.diagnostics.push(locations.diagnostic(
                    catch_node.offset,
                    DiagnosticKind::InvalidOutgoingCount {
                        node_id: catch_id.clone(),
                        actual: catch_out.len(),
                    },
                ));
                valid = false;
                continue;
            }
            let downstream = catch_out[0].clone();
            branches.push((
                flow_id.clone(),
                RawEbgBranch {
                    catch_node_id: catch_id.clone(),
                    trigger,
                    target: downstream,
                    offset: catch_node.offset,
                },
            ));
        }
        if !valid {
            continue;
        }
        for (flow_id, branch) in &branches {
            if let Some(flow) = parsed.flows.iter_mut().find(|flow| flow.id == *flow_id) {
                flow.target.clone_from(&branch.target);
            }
            absorbed.insert(branch.catch_node_id.clone());
        }
        if let Some(node) = parsed.nodes.get_mut(&ebg_id) {
            node.ebg_branches = branches.into_iter().map(|(_, branch)| branch).collect();
        }
    }

    parsed
        .flows
        .retain(|flow| !absorbed.contains(&flow.source));
    for id in absorbed {
        parsed.nodes.remove(&id);
    }
}

pub(super) fn normalize_sub_processes(parsed: &mut ParsedProcess, locations: &SourceLocations) {
    // Validate EventSubProcesses (always retained, never inlined).
    let event_sub_ids: Vec<(String, usize)> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::EventSubProcess)
        .map(|(id, node)| (id.clone(), node.offset))
        .collect();
    for (event_sub_id, offset) in event_sub_ids {
        validate_event_sub_process_shape(parsed, &event_sub_id, offset, locations);
    }

    // Validate Transaction scopes (always retained, never inlined).
    let transaction_ids: Vec<(String, usize)> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::Transaction)
        .map(|(id, node)| (id.clone(), node.offset))
        .collect();
    for (tx_id, offset) in transaction_ids {
        validate_transaction_shape(parsed, &tx_id, offset, locations);
    }

    // Validate AdHocSubProcess scopes (always retained, never inlined).
    let ad_hoc_ids: Vec<(String, usize)> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::AdHocSubProcess)
        .map(|(id, node)| (id.clone(), node.offset))
        .collect();
    for (ad_hoc_id, offset) in ad_hoc_ids {
        validate_ad_hoc_sub_process_shape(parsed, &ad_hoc_id, offset, locations);
    }

    let mut subprocess_ids = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.kind == RawNodeKind::SubProcess)
        .map(|(id, node)| (scope_depth(parsed, id), id.clone(), node.offset))
        .collect::<Vec<_>>();
    subprocess_ids.sort_unstable_by(|left, right| right.0.cmp(&left.0));
    for (_, subprocess_id, offset) in subprocess_ids {
        let Some(shape) = validate_sub_process_shape(parsed, &subprocess_id, offset, locations)
        else {
            continue;
        };
        let Some(subprocess) = parsed.nodes.get(&subprocess_id).cloned() else {
            continue;
        };
        if should_retain_sub_process(parsed, &subprocess_id, &subprocess) {
            continue;
        }
        for flow in &mut parsed.flows {
            if flow.target == subprocess_id {
                flow.target.clone_from(&shape.entry_target);
            }
            if flow.target == shape.end_id {
                flow.target.clone_from(&shape.exit_target);
            }
        }
        parsed
            .flows
            .retain(|flow| flow.source != subprocess_id && flow.source != shape.start_id);
        parsed.nodes.remove(&subprocess_id);
        parsed.nodes.remove(&shape.start_id);
        parsed.nodes.remove(&shape.end_id);
        for node in parsed.nodes.values_mut() {
            if node.scope_id.as_deref() == Some(subprocess_id.as_str()) {
                node.scope_id.clone_from(&subprocess.scope_id);
            }
        }
        if let Some(entry) = parsed.nodes.get_mut(&shape.entry_target) {
            entry.properties.extend(subprocess.properties);
            entry.sla_milliseconds = match (entry.sla_milliseconds, subprocess.sla_milliseconds) {
                (None, outer) => outer,
                (inner, None) => inner,
                (Some(inner), Some(outer)) => Some(inner.min(outer)),
            };
        }
    }
}

struct SubProcessShape {
    start_id: String,
    end_id: String,
    entry_target: String,
    exit_target: String,
}

fn validate_sub_process_shape(
    parsed: &mut ParsedProcess,
    subprocess_id: &str,
    offset: usize,
    locations: &SourceLocations,
) -> Option<SubProcessShape> {
    let children = parsed
        .nodes
        .iter()
        .filter(|(_, node)| node.scope_id.as_deref() == Some(subprocess_id))
        .map(|(id, node)| (id.clone(), node.kind))
        .collect::<Vec<_>>();
    let starts = children
        .iter()
        .filter(|(_, kind)| *kind == RawNodeKind::Start)
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    let ends = children
        .iter()
        .filter(|(_, kind)| *kind == RawNodeKind::End)
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    let incoming = parsed
        .flows
        .iter()
        .filter(|flow| flow.target == subprocess_id)
        .count();
    let outgoing = parsed
        .flows
        .iter()
        .filter(|flow| flow.source == subprocess_id)
        .collect::<Vec<_>>();
    let start_outgoing = starts.first().map_or(0, |start| {
        parsed
            .flows
            .iter()
            .filter(|flow| flow.source == *start)
            .count()
    });
    let end_incoming = ends.first().map_or(0, |end| {
        parsed
            .flows
            .iter()
            .filter(|flow| flow.target == *end)
            .count()
    });
    if starts.len() != 1
        || ends.len() != 1
        || incoming != 1
        || outgoing.len() != 1
        || start_outgoing != 1
        || end_incoming == 0
    {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: subprocess_id.to_owned(),
                detail: format!(
                    "inline normalization requires one outer entry/exit and one inner start/end; found starts={}, ends={}, incoming={incoming}, outgoing={}, start outgoing={start_outgoing}, end incoming={end_incoming}",
                    starts.len(),
                    ends.len(),
                    outgoing.len()
                ),
            },
        ));
        return None;
    }
    let start_id = starts.into_iter().next()?;
    let end_id = ends.into_iter().next()?;
    let entry_target = parsed
        .flows
        .iter()
        .find(|flow| flow.source == start_id)
        .map(|flow| flow.target.clone());
    let Some(entry_target) = entry_target else {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: subprocess_id.to_owned(),
                detail: "inner start event has no resolvable outgoing sequence flow".into(),
            },
        ));
        return None;
    };
    Some(SubProcessShape {
        start_id,
        end_id,
        entry_target,
        exit_target: outgoing.into_iter().next()?.target.clone(),
    })
}

fn validate_event_sub_process_shape(
    parsed: &mut ParsedProcess,
    event_sub_id: &str,
    offset: usize,
    locations: &SourceLocations,
) {
    let incoming = parsed
        .flows
        .iter()
        .filter(|flow| flow.target == event_sub_id)
        .count();
    let outgoing = parsed
        .flows
        .iter()
        .filter(|flow| flow.source == event_sub_id)
        .count();
    if incoming != 0 || outgoing != 0 {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: event_sub_id.to_owned(),
                detail: format!(
                    "event sub-process must have zero incoming/outgoing sequence flows; found incoming={incoming}, outgoing={outgoing}"
                ),
            },
        ));
    }
    let starts: Vec<(String, bool, bool)> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.scope_id.as_deref() == Some(event_sub_id) && node.kind == RawNodeKind::Start
        })
        .map(|(id, node)| {
            (
                id.clone(),
                node.event_trigger.is_some(),
                node.is_interrupting,
            )
        })
        .collect();
    let ends: Vec<String> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.scope_id.as_deref() == Some(event_sub_id) && node.kind == RawNodeKind::End
        })
        .map(|(id, _)| id.clone())
        .collect();
    if starts.len() != 1 || ends.is_empty() {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: event_sub_id.to_owned(),
                detail: format!(
                    "event sub-process requires one inner start event and at least one inner end event; found starts={}, ends={}",
                    starts.len(),
                    ends.len()
                ),
            },
        ));
        return;
    }
    let (start_id, has_trigger, is_interrupting) = &starts[0];
    if !*has_trigger {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: event_sub_id.to_owned(),
                detail: format!(
                    "event sub-process startEvent {start_id} must declare an event definition (timer, message, signal, error, escalation, or conditional)"
                ),
            },
        ));
        return;
    }
    let start_trigger = parsed
        .nodes
        .get(start_id)
        .and_then(|node| node.event_trigger.clone());
    if let Some(sub) = parsed.nodes.get_mut(event_sub_id) {
        sub.event_trigger = start_trigger;
        sub.is_interrupting = *is_interrupting;
    }
}

fn validate_transaction_shape(
    parsed: &mut ParsedProcess,
    tx_id: &str,
    offset: usize,
    locations: &SourceLocations,
) {
    let starts: Vec<String> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.scope_id.as_deref() == Some(tx_id) && node.kind == RawNodeKind::Start
        })
        .map(|(id, _)| id.clone())
        .collect();
    let ends: Vec<String> = parsed
        .nodes
        .iter()
        .filter(|(_, node)| {
            node.scope_id.as_deref() == Some(tx_id) && node.kind == RawNodeKind::End
        })
        .map(|(id, _)| id.clone())
        .collect();
    let incoming = parsed
        .flows
        .iter()
        .filter(|flow| flow.target == tx_id)
        .count();
    let outgoing = parsed
        .flows
        .iter()
        .filter(|flow| flow.source == tx_id)
        .count();
    if starts.len() != 1 || ends.is_empty() || incoming != 1 || outgoing != 1 {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: tx_id.to_owned(),
                detail: format!(
                    "transaction requires one outer entry/exit, one inner start, and at least one inner end; found starts={}, ends={}, incoming={incoming}, outgoing={outgoing}",
                    starts.len(),
                    ends.len()
                ),
            },
        ));
    }
}

fn validate_ad_hoc_sub_process_shape(
    parsed: &mut ParsedProcess,
    ad_hoc_id: &str,
    offset: usize,
    locations: &SourceLocations,
) {
    let incoming = parsed
        .flows
        .iter()
        .filter(|flow| flow.target == ad_hoc_id)
        .count();
    let outgoing = parsed
        .flows
        .iter()
        .filter(|flow| flow.source == ad_hoc_id)
        .count();
    let children_count = parsed
        .nodes
        .values()
        .filter(|node| node.scope_id.as_deref() == Some(ad_hoc_id))
        .count();
    if incoming != 1 || outgoing != 1 || children_count == 0 {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: ad_hoc_id.to_owned(),
                detail: format!(
                    "adHocSubProcess requires one incoming flow, one outgoing flow, and at least one contained activity; found incoming={incoming}, outgoing={outgoing}, children={children_count}"
                ),
            },
        ));
    }
    if let Some(cond) = parsed
        .nodes
        .get(ad_hoc_id)
        .and_then(|node| node.ad_hoc_completion_condition.as_deref())
        && let Err(detail) = parse_feel_expression(cond)
    {
        parsed.diagnostics.push(locations.diagnostic(
            offset,
            DiagnosticKind::InvalidSubProcess {
                subprocess_id: ad_hoc_id.to_owned(),
                detail: format!("invalid adHocSubProcess completionCondition: {detail}"),
            },
        ));
    }
}

fn should_retain_sub_process(
    parsed: &ParsedProcess,
    subprocess_id: &str,
    subprocess: &super::RawNode,
) -> bool {
    subprocess.multi_instance.is_some()
        || subprocess.requires_compensation
        || subprocess.compensation_handler_id.is_some()
        || parsed
            .boundary_events
            .iter()
            .any(|event| event.attached_to == subprocess_id)
        || parsed.nodes.values().any(|node| {
            node.kind == RawNodeKind::EventSubProcess
                && node.scope_id.as_deref() == Some(subprocess_id)
        })
}

fn scope_depth(parsed: &ParsedProcess, node_id: &str) -> usize {
    let mut depth = 0_usize;
    let mut scope = parsed
        .nodes
        .get(node_id)
        .and_then(|node| node.scope_id.as_deref());
    while let Some(scope_id) = scope {
        depth = depth.saturating_add(1);
        scope = parsed
            .nodes
            .get(scope_id)
            .and_then(|node| node.scope_id.as_deref());
    }
    depth
}

#[allow(clippy::too_many_lines)]
pub(super) fn resolve_boundary_targets(parsed: &mut ParsedProcess, locations: &SourceLocations) {
    for boundary in &mut parsed.boundary_events {
        if boundary.trigger_count != 1 {
            parsed.diagnostics.push(locations.diagnostic(
                boundary.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: boundary.id.clone(),
                    detail: format!(
                        "must declare exactly one event definition, found {}",
                        boundary.trigger_count
                    ),
                },
            ));
            continue;
        }
        if boundary.is_compensation {
            continue;
        }
        if !parsed.nodes.contains_key(&boundary.attached_to) {
            parsed.diagnostics.push(locations.diagnostic(
                boundary.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: boundary.id.clone(),
                    detail: format!("attached activity {} does not exist", boundary.attached_to),
                },
            ));
            continue;
        }
        let outgoing = parsed
            .flows
            .iter()
            .filter(|flow| flow.source == boundary.id)
            .collect::<Vec<_>>();
        if outgoing.len() != 1 {
            parsed.diagnostics.push(locations.diagnostic(
                boundary.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: boundary.id.clone(),
                    detail: format!(
                        "must have exactly one outgoing sequence flow, found {}",
                        outgoing.len()
                    ),
                },
            ));
            continue;
        }
        if boundary.trigger.is_none() {
            parsed.diagnostics.push(locations.diagnostic(
                boundary.offset,
                DiagnosticKind::InvalidBoundaryEvent {
                    boundary_id: boundary.id.clone(),
                    detail: "must declare timer, error, message, or compensation definition".into(),
                },
            ));
            continue;
        }
        match boundary.trigger.as_ref() {
            Some(RawBoundaryTrigger::Timer { kind, expression })
                if *kind == TimerKind::Unspecified || expression.trim().is_empty() =>
            {
                parsed.diagnostics.push(
                    locations.diagnostic(
                        boundary.offset,
                        DiagnosticKind::InvalidBoundaryEvent {
                            boundary_id: boundary.id.clone(),
                            detail:
                                "timer requires one non-empty timeDate, timeDuration, or timeCycle"
                                    .into(),
                        },
                    ),
                );
                continue;
            }
            Some(RawBoundaryTrigger::Message { message_ref }) if message_ref.trim().is_empty() => {
                parsed.diagnostics.push(locations.diagnostic(
                    boundary.offset,
                    DiagnosticKind::InvalidBoundaryEvent {
                        boundary_id: boundary.id.clone(),
                        detail: "message event requires messageRef".into(),
                    },
                ));
                continue;
            }
            Some(RawBoundaryTrigger::Signal { signal_ref }) if signal_ref.trim().is_empty() => {
                parsed.diagnostics.push(locations.diagnostic(
                    boundary.offset,
                    DiagnosticKind::InvalidBoundaryEvent {
                        boundary_id: boundary.id.clone(),
                        detail: "signal event requires signalRef".into(),
                    },
                ));
                continue;
            }
            Some(RawBoundaryTrigger::Conditional { expression }) => {
                if let Err(detail) = parse_feel_expression(expression) {
                    parsed.diagnostics.push(locations.diagnostic(
                        boundary.offset,
                        DiagnosticKind::InvalidBoundaryEvent {
                            boundary_id: boundary.id.clone(),
                            detail: format!("invalid conditional expression: {detail}"),
                        },
                    ));
                    continue;
                }
            }
            Some(RawBoundaryTrigger::Cancel) => {
                let attached_is_tx = parsed
                    .nodes
                    .get(&boundary.attached_to)
                    .is_some_and(|node| node.kind == RawNodeKind::Transaction);
                if !attached_is_tx {
                    parsed.diagnostics.push(locations.diagnostic(
                        boundary.offset,
                        DiagnosticKind::InvalidBoundaryEvent {
                            boundary_id: boundary.id.clone(),
                            detail: "cancel boundaryEvent may only attach to a transaction".into(),
                        },
                    ));
                    continue;
                }
                if !boundary.cancel_activity {
                    parsed.diagnostics.push(locations.diagnostic(
                        boundary.offset,
                        DiagnosticKind::InvalidBoundaryEvent {
                            boundary_id: boundary.id.clone(),
                            detail: "cancel boundaryEvent must be interrupting (cancelActivity=true)"
                                .into(),
                        },
                    ));
                    continue;
                }
            }
            _ => {}
        }
        let Some(target) = outgoing.first().map(|flow| flow.target.clone()) else {
            continue;
        };
        boundary.target = Some(target);
    }
    let boundary_ids = parsed
        .boundary_events
        .iter()
        .filter(|boundary| !boundary.is_compensation && boundary.target.is_some())
        .map(|boundary| boundary.id.as_str())
        .collect::<BTreeSet<_>>();
    parsed
        .flows
        .retain(|flow| !boundary_ids.contains(flow.source.as_str()));
}
