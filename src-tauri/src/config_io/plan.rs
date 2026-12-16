//! Pure decisions used while applying an imported configuration.
use crate::db::Tunnel;
use crate::router::rules::{RouterRule, RuleAction};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) struct TunnelChoice {
    /// None means a name conflict needs a fresh id for a copy.
    pub id: Option<Uuid>,
    pub name: String,
    pub is_update: bool,
}

pub(super) fn tunnel_choice(
    imported: &Tunnel,
    same_id: Option<&Tunnel>,
    same_name: Option<&Tunnel>,
    overwrite_name_conflicts: bool,
) -> TunnelChoice {
    let (id, is_update) = match (same_id, same_name) {
        (Some(e), _) => (Some(e.id), true),
        (None, Some(e)) if overwrite_name_conflicts => (Some(e.id), true),
        (None, Some(_)) => (None, false),
        (None, None) => (Some(imported.id), false),
    };
    let name = if !is_update && same_name.is_some() {
        format!("{} (imported)", imported.name)
    } else {
        imported.name.clone()
    };
    TunnelChoice {
        id,
        name,
        is_update,
    }
}

pub(super) fn remap_jump(imported: &Tunnel, id_map: &HashMap<Uuid, Uuid>) -> Option<(Uuid, Uuid)> {
    let jump = imported.jump_tunnel_id?;
    let &jump_target = id_map.get(&jump)?;
    let &target_id = id_map.get(&imported.id)?;
    (jump_target != jump).then_some((target_id, jump_target))
}

/// Points each rule's tunnel target at the id that tunnel ended up under.
pub(super) fn remap_rules(rules: &[RouterRule], id_map: &HashMap<Uuid, Uuid>) -> Vec<RouterRule> {
    rules
        .iter()
        .map(|r| {
            let mut rule = r.clone();
            rule.target_tunnel_id = r
                .target_tunnel_id
                .map(|id| id_map.get(&id).copied().unwrap_or(id));
            // A rule to a VPN this import did not create would point at
            // nothing: it comes in off, without a target.
            if rule.action == RuleAction::Vpn {
                match r.target_vpn_id.and_then(|id| id_map.get(&id)) {
                    Some(new) => rule.target_vpn_id = Some(*new),
                    None => {
                        rule.target_vpn_id = None;
                        rule.enabled = false;
                    }
                }
            }
            rule
        })
        .collect()
}
