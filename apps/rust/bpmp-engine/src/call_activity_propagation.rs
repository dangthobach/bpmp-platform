//! E-05: Hierarchical Call Activity lifecycle propagation (parent->child cancel/suspend/resume
//! and child->parent error/escalation bubbling across multi-level nested call hierarchies).

use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CallActivityState {
    Active,
    Suspended,
    Cancelled,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CallActivityLink {
    pub child_instance_id: String,
    pub parent_instance_id: String,
    pub parent_node_id: String,
    pub state: CallActivityState,
    pub handled_error_codes: Vec<String>,
    pub handled_escalation_codes: Vec<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ChildSignalOutcome {
    CaughtByParent {
        parent_instance_id: String,
        parent_node_id: String,
        code: String,
    },
    EscalatedToRoot {
        root_instance_id: String,
        code: String,
    },
}

/// Tracks active parent-child Call Activity trees and computes deterministic propagation actions.
#[derive(Debug, Default, Clone)]
pub struct CallActivityRegistry {
    by_child: BTreeMap<String, CallActivityLink>,
}

impl CallActivityRegistry {
    pub fn register_child(&mut self, link: CallActivityLink) {
        self.by_child.insert(link.child_instance_id.clone(), link);
    }

    /// Recursively collects all descendant child instance IDs under `parent_instance_id`
    /// and transitions them to `target_state` (Cancel / Suspend / Active).
    pub fn cascade_parent_state(
        &mut self,
        parent_instance_id: &str,
        target_state: CallActivityState,
    ) -> Vec<String> {
        let mut affected = Vec::new();
        let mut visited = BTreeSet::from([parent_instance_id.to_owned()]);
        let mut queue = vec![parent_instance_id.to_owned()];
        while let Some(current_parent) = queue.pop() {
            let children: Vec<String> = self
                .by_child
                .values()
                .filter(|link| {
                    link.parent_instance_id == current_parent
                        && !visited.contains(&link.child_instance_id)
                        && !matches!(
                            link.state,
                            CallActivityState::Completed | CallActivityState::Cancelled
                        )
                })
                .map(|link| link.child_instance_id.clone())
                .collect();
            for child_id in children {
                if !visited.insert(child_id.clone()) {
                    continue;
                }
                if let Some(link) = self.by_child.get_mut(&child_id) {
                    link.state = target_state;
                }
                affected.push(child_id.clone());
                queue.push(child_id);
            }
        }
        affected
    }

    /// Bubbles a child BPMN error or escalation upward until a parent Call Activity
    /// declares a matching boundary catch code (or reaches the root instance).
    pub fn propagate_child_error(
        &mut self,
        child_instance_id: &str,
        error_code: &str,
    ) -> ChildSignalOutcome {
        let mut current = child_instance_id.to_owned();
        let mut visited = BTreeSet::new();
        loop {
            if !visited.insert(current.clone()) {
                return ChildSignalOutcome::EscalatedToRoot {
                    root_instance_id: current,
                    code: error_code.to_owned(),
                };
            }
            let Some(link) = self.by_child.get_mut(&current) else {
                return ChildSignalOutcome::EscalatedToRoot {
                    root_instance_id: current,
                    code: error_code.to_owned(),
                };
            };
            link.state = CallActivityState::Failed;
            let parent_id = link.parent_instance_id.clone();
            let parent_node = link.parent_node_id.clone();
            let caught = link
                .handled_error_codes
                .iter()
                .any(|c| c == "*" || c == error_code);
            if caught {
                return ChildSignalOutcome::CaughtByParent {
                    parent_instance_id: parent_id,
                    parent_node_id: parent_node,
                    code: error_code.to_owned(),
                };
            }
            current = parent_id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascades_cancel_and_bubbles_errors_across_three_levels() {
        let mut reg = CallActivityRegistry::default();
        reg.register_child(CallActivityLink {
            child_instance_id: "level-2".into(),
            parent_instance_id: "level-1".into(),
            parent_node_id: "Call_L2".into(),
            state: CallActivityState::Active,
            handled_error_codes: vec!["ERR_CREDIT".into()],
            handled_escalation_codes: Vec::new(),
        });
        reg.register_child(CallActivityLink {
            child_instance_id: "level-3".into(),
            parent_instance_id: "level-2".into(),
            parent_node_id: "Call_L3".into(),
            state: CallActivityState::Active,
            handled_error_codes: Vec::new(),
            handled_escalation_codes: Vec::new(),
        });

        let outcome = reg.propagate_child_error("level-3", "ERR_CREDIT");
        assert_eq!(
            outcome,
            ChildSignalOutcome::CaughtByParent {
                parent_instance_id: "level-1".into(),
                parent_node_id: "Call_L2".into(),
                code: "ERR_CREDIT".into(),
            }
        );

        let cancelled = reg.cascade_parent_state("level-1", CallActivityState::Cancelled);
        assert_eq!(cancelled.len(), 2);
        assert!(cancelled.contains(&"level-2".to_owned()));
        assert!(cancelled.contains(&"level-3".to_owned()));
    }
}
