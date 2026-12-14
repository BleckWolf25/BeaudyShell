//! @file `a11y.rs`
//!
//! @version 0.1.0
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Parallel `AccessKit` semantic UI tree with `250ms` streaming log debounce.
//!
//! @since 13/12/2026
//! @updated 14/12/2026
// ---------- IMPORTS
use accesskit::{Live, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use bs_core::{CommandBlock, CommandStatus};
use bs_intellisense::RiskLevel;

use crate::layout::{CockpitLayout, RectPx};
use crate::state::CockpitState;

// ---------- CONSTANTS
/// Debounce window (`250ms`) throttling rapid streaming output announcements.
pub const STREAM_DEBOUNCE_MS: u64 = 250;

/// Accessibility node ID for the canvas root (`Role::Document`).
pub const ROOT_NODE_ID: NodeId = NodeId(1);

/// Accessibility node ID for the prompt editor (`Role::TextInput`).
pub const PROMPT_NODE_ID: NodeId = NodeId(2);

/// Accessibility node ID for the destructive guardrail alert region (`Role::Alert`).
pub const SAFETY_ALERT_NODE_ID: NodeId = NodeId(3);

/// Accessibility node ID for the pinned Telemetry Dock region (`Role::Complementary`).
pub const TELEMETRY_DOCK_NODE_ID: NodeId = NodeId(4);

/// Base ID offset for dynamically generated command block nodes.
const BLOCK_NODE_BASE: u64 = 1000;

/// Base ID offset for streaming output log nodes (`block_id * 2 + 1`).
const LOG_NODE_STRIDE: u64 = 2;

// ---------- TYPES
/// Debouncer preventing rapid build output from flooding screen readers.
#[derive(Debug, Default)]
pub struct AnnouncementThrottle {
    last_log_push_ms: u64,
}

/// Builds `accesskit::TreeUpdate` snapshots synchronized with [`CockpitState`].
#[derive(Debug, Default)]
pub struct A11yTreeBuilder {
    throttle: AnnouncementThrottle,
}

// ---------- METHODS
impl AnnouncementThrottle {
    /// Creates a new [`AnnouncementThrottle`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_log_push_ms: 0,
        }
    }

    /// Returns `true` when at least `250ms` have elapsed since the previous announcement.
    pub fn should_announce_stream(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.last_log_push_ms) >= STREAM_DEBOUNCE_MS {
            self.last_log_push_ms = now_ms;
            true
        } else {
            false
        }
    }
}

impl A11yTreeBuilder {
    /// Creates a new [`A11yTreeBuilder`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            throttle: AnnouncementThrottle::new(),
        }
    }

    /// Builds a complete [`TreeUpdate`] describing the canvas, blocks, prompt, and alerts.
    pub fn build_tree_update(
        &mut self,
        state: &CockpitState,
        layout: &CockpitLayout,
        now_ms: u64,
    ) -> TreeUpdate {
        let include_live_logs = self.throttle.should_announce_stream(now_ms);
        let mut nodes: Vec<(NodeId, Node)> = Vec::new();
        let mut root_children: Vec<NodeId> = Vec::new();

        for block_layout in &layout.blocks {
            if let Some(block) = state.blocks().get(block_layout.block_index) {
                let group_id = block_group_node_id(block);
                let log_id = block_log_node_id(block);
                root_children.push(group_id);

                let mut group = Node::new(Role::Group);
                group.set_label(format_block_label(block));
                group.set_bounds(to_ak_rect(block_layout.card_rect));
                group.set_children(vec![log_id]);
                nodes.push((group_id, group));

                let mut log = Node::new(Role::Log);
                log.set_bounds(to_ak_rect(block_layout.body_rect));
                if include_live_logs || !matches!(block.status, CommandStatus::Running) {
                    log.set_live(Live::Polite);
                    log.set_value(block.output.clone());
                }
                nodes.push((log_id, log));
            }
        }

        if let Some(dock_rect) = layout.telemetry_dock_rect {
            let mut dock = Node::new(Role::Complementary);
            dock.set_label("Telemetry Dock");
            dock.set_bounds(to_ak_rect(dock_rect));
            let mut dock_children = Vec::new();
            for pinned in &layout.pinned_blocks {
                if let Some(block) = state.blocks().get(pinned.block_index) {
                    let group_id = block_group_node_id(block);
                    dock_children.push(group_id);
                    let mut group = Node::new(Role::Group);
                    group.set_label(format_block_label(block));
                    group.set_bounds(to_ak_rect(pinned.card_rect));
                    nodes.push((group_id, group));
                }
            }
            dock.set_children(dock_children);
            nodes.push((TELEMETRY_DOCK_NODE_ID, dock));
            root_children.push(TELEMETRY_DOCK_NODE_ID);
        }

        let prompt_node = build_prompt_node(state, layout);
        nodes.push((PROMPT_NODE_ID, prompt_node));
        root_children.push(PROMPT_NODE_ID);

        let alert_node = build_safety_alert_node(state, layout);
        nodes.push((SAFETY_ALERT_NODE_ID, alert_node));
        root_children.push(SAFETY_ALERT_NODE_ID);

        let mut root = Node::new(Role::Document);
        root.set_label("BeaudyShell Terminal Cockpit");
        root.set_description(
            "Ctrl+Up/Down focus command blocks, Ctrl+Shift+C copy stdout, Ctrl+P pin watcher",
        );
        root.set_bounds(to_ak_rect(layout.canvas_rect));
        root.set_children(root_children);
        nodes.insert(0, (ROOT_NODE_ID, root));

        TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(ROOT_NODE_ID)),
            tree_id: TreeId::ROOT,
            focus: PROMPT_NODE_ID,
        }
    }
}

// ---------- FUNCTIONS
/// Formats a block label matching `design.md` section 4 (`"WSL command: ..."`).
#[must_use]
pub fn format_block_label(block: &CommandBlock) -> String {
    let backend = block.backend.spoken_name();
    let status_phrase = match block.status {
        CommandStatus::Running => String::from("running"),
        CommandStatus::Succeeded => format!("succeeded in {} milliseconds", block.duration_ms),
        CommandStatus::Failed { exit_code } => {
            format!(
                "failed with exit code {exit_code} in {} milliseconds",
                block.duration_ms
            )
        }
        _ => String::from("unknown"),
    };
    format!("{backend} command: {}, {status_phrase}", block.command_text)
}

/// Constructs the `Role::TextInput` prompt node exposing backend, ghost text, and safety hints.
fn build_prompt_node(state: &CockpitState, layout: &CockpitLayout) -> Node {
    let mut node = Node::new(Role::TextInput);
    let backend_name = state.active_backend().spoken_name();
    let label = match state.ghost_text() {
        Some(ghost) => format!("{backend_name} prompt, suggestion: {ghost}"),
        None => format!("{backend_name} prompt"),
    };
    node.set_label(label);
    node.set_value(state.prompt_text());
    node.set_bounds(to_ak_rect(layout.prompt.input_rect));
    node
}

/// Constructs the `Role::Alert` live region for `--bs-crimson` destructive guardrails.
fn build_safety_alert_node(state: &CockpitState, layout: &CockpitLayout) -> Node {
    let mut node = Node::new(Role::Alert);
    node.set_bounds(to_ak_rect(layout.prompt.accent_strip_rect));
    if state.analysis().risk.level == RiskLevel::Destructive {
        node.set_live(Live::Assertive);
        let msg = state
            .analysis()
            .risk
            .reason
            .as_deref()
            .unwrap_or("Destructive command detected");
        node.set_label(msg);
    } else {
        node.set_live(Live::Off);
    }
    node
}

/// Converts [`RectPx`] into `accesskit::Rect`.
fn to_ak_rect(rect: RectPx) -> Rect {
    Rect::new(
        f64::from(rect.x),
        f64::from(rect.y),
        f64::from(rect.x + rect.width),
        f64::from(rect.y + rect.height),
    )
}

/// Derives a collision-free `NodeId` for a command block group.
const fn block_group_node_id(block: &CommandBlock) -> NodeId {
    NodeId(BLOCK_NODE_BASE + block.id.get() * LOG_NODE_STRIDE)
}

/// Derives a collision-free `NodeId` for a command block's streaming log child.
const fn block_log_node_id(block: &CommandBlock) -> NodeId {
    NodeId(BLOCK_NODE_BASE + block.id.get() * LOG_NODE_STRIDE + 1)
}

// ---------- TESTS
#[cfg(test)]
mod tests {
    use super::{
        A11yTreeBuilder, AnnouncementThrottle, Live, SAFETY_ALERT_NODE_ID, format_block_label,
    };
    use crate::layout::compute_layout;
    use bs_core::{FakeClock, TerminalEvent};
    use std::sync::Arc;

    // HAPPY PATH
    #[test]
    fn tree_update_formats_wsl_command_label_and_live_alert()
    -> Result<(), Box<dyn std::error::Error>> {
        let clock = Arc::new(FakeClock::new(1_000));
        let mut state = crate::state::CockpitState::new(clock.clone())?;

        for ch in "wsl: cargo check".chars() {
            state.apply(crate::state::CockpitAction::InsertChar(ch));
        }
        let dispatch = state.submit_command().ok_or("expected dispatch")?;
        clock.advance(184);
        state.handle_terminal_events(
            &dispatch.backend,
            &[TerminalEvent::CommandFinished { exit_code: 0 }],
        );

        let block = state.blocks().first().ok_or("expected first block")?;
        assert_eq!(
            format_block_label(block),
            "WSL command: cargo check, succeeded in 184 milliseconds"
        );

        for ch in "rm -rf /".chars() {
            state.apply(crate::state::CockpitAction::InsertChar(ch));
        }
        let layout = compute_layout(&state, 1280.0, 800.0);
        let mut builder = A11yTreeBuilder::new();
        let update = builder.build_tree_update(&state, &layout, 1_500);

        let alert = update
            .nodes
            .iter()
            .find(|(id, _)| *id == SAFETY_ALERT_NODE_ID)
            .map(|(_, node)| node)
            .ok_or("expected safety alert node")?;
        assert_eq!(alert.live(), Some(Live::Assertive));
        Ok(())
    }

    // EDGE CASES
    #[test]
    fn throttle_debounces_streaming_announcements_within_250ms() {
        let mut throttle = AnnouncementThrottle::new();
        assert!(throttle.should_announce_stream(250));
        assert!(!throttle.should_announce_stream(350));
        assert!(throttle.should_announce_stream(500));
    }
}
