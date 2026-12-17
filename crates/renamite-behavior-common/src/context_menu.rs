//! Context-menu models and command builders. Pure.

use glam::DVec2;
use renamite_animation::Animated;
use renamite_history::{EditorCommand, NodeTree, SelectionChange, ToolId, ToolOutput};
use renamite_model::{
    CompId, Document, FillRule, Node, NodeId, NodeKind, Parent, ShapeKind, StarKind, StyleKind,
    StylePaint, TextAlign, TextNode, node_supports_transform,
};
use smallvec::{SmallVec, smallvec};

/// One row (or submenu) in a context menu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Action {
        id: MenuAction,
        label: &'static str,
        enabled: bool,
        /// Material symbol hint for the host (needed in newer rel.).
        icon: Option<&'static str>,
    },
    Submenu {
        label: &'static str,
        children: Vec<MenuEntry>,
    },
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Rename,
    Duplicate,
    Clone,
    Delete,
    Cut,
    Copy,
    Paste,
    Group,
    Ungroup,
    ToggleVisible,
    ToggleLocked,
    BringForward,
    SendBackward,
    BringToFront,
    SendToBack,
    AddTrimPath,
    AddOffsetPath,
    AddRoundCorners,
    AddRepeater,
    AddZigZag,
    AddPuckerBloat,
    EditPath,
    CreateRect,
    CreateEllipse,
    CreateStar,
    CreateText,
    SwitchTool(ToolId),
    UseAsClipMask,
    ReleaseMask,
    ToggleMaskInverted,
    CenterPivot,
    SelectAllKeys,
    AddKeyAtPlayhead,
    SetEasing(renamite_animation::EasingPreset),
    ZoomTimelineIn,
    ZoomTimelineOut,
    FitTimeline,
}

#[derive(Clone)]
pub struct MenuContext<'a> {
    pub doc: &'a Document,
    pub selection: &'a [NodeId],
    pub comp: CompId,
    /// World position of the click (canvas menus); None for layers.
    pub world_pos: Option<DVec2>,
    pub has_clipboard: bool,
    pub current_paint: &'a StylePaint,
}

/// Right-click menu for a layers-panel row.
pub fn layers_menu(ctx: &MenuContext, row_id: NodeId) -> Vec<MenuEntry> {
    let n = ctx.doc.nodes.get(row_id);
    let locked = n.map(|n| n.locked).unwrap_or(true);
    let visible = n.map(|n| n.visible).unwrap_or(true);
    let is_group = n.is_some_and(|n| matches!(n.kind, NodeKind::Group | NodeKind::Layer(_)));
    let can_ungroup = is_group && n.map(|n| !n.children.is_empty()).unwrap_or(false);
    let multi = ctx.selection.len() > 1;

    let mut m = vec![
        action(MenuAction::Rename, "Rename", !locked),
        action(MenuAction::Duplicate, "Duplicate", true),
        action(MenuAction::Clone, "Clone (live link)", true),
        action(MenuAction::Delete, "Delete", !locked),
        MenuEntry::Separator,
        action(MenuAction::Cut, "Cut", !locked),
        action(MenuAction::Copy, "Copy", true),
        action(MenuAction::Paste, "Paste", ctx.has_clipboard),
        MenuEntry::Separator,
        action(
            MenuAction::ToggleVisible,
            if visible { "Hide" } else { "Show" },
            true,
        ),
        action(
            MenuAction::ToggleLocked,
            if locked { "Unlock" } else { "Lock" },
            true,
        ),
        MenuEntry::Separator,
        action(MenuAction::BringToFront, "Bring to Front", !locked),
        action(MenuAction::BringForward, "Bring Forward", !locked),
        action(MenuAction::SendBackward, "Send Backward", !locked),
        action(MenuAction::SendToBack, "Send to Back", !locked),
        MenuEntry::Separator,
        action(MenuAction::Group, "Group", multi && same_parent(ctx)),
        action(MenuAction::Ungroup, "Ungroup", can_ungroup && !locked),
    ];
    if let Some(n) = ctx.doc.nodes.get(row_id) {
        m.push(MenuEntry::Separator);
        match &n.kind {
            NodeKind::Mask(_) => {
                m.push(action(
                    MenuAction::ToggleMaskInverted,
                    "Invert Mask",
                    !locked,
                ));
                m.push(action(
                    MenuAction::ReleaseMask,
                    "Release Clipping Path",
                    !locked,
                ));
            }
            NodeKind::Shape(_) => {
                m.push(action(
                    MenuAction::UseAsClipMask,
                    "Use as Clipping Path",
                    !locked,
                ));
            }
            _ => {}
        }
    }
    m.push(MenuEntry::Separator);
    m.push(MenuEntry::Submenu {
        label: "Add modifier",
        children: vec![
            action(MenuAction::AddTrimPath, "Trim Path", !locked),
            action(MenuAction::AddOffsetPath, "Offset Path", !locked),
            action(MenuAction::AddRoundCorners, "Round Corners", !locked),
            action(MenuAction::AddRepeater, "Repeater", !locked),
            action(MenuAction::AddZigZag, "Zig Zag", !locked),
            action(MenuAction::AddPuckerBloat, "Pucker & Bloat", !locked),
        ],
    });
    m
}

/// What a timeline menu needs to know about the surface under the pointer.
/// Deliberately not [`MenuContext`]: that one is canvas/layers shaped, and a
/// timeline menu has no document selection to speak of.
#[derive(Clone, Copy, Debug, Default)]
pub struct TimelineMenuContext {
    /// Keyframes currently selected.
    pub selected_keys: usize,
    /// A row sits under the pointer, so a key can be added at the playhead.
    pub row_under_pointer: bool,
    pub has_clipboard: bool,
}

/// Right-click / long-press menu for the timeline. Key operations come first
/// and only when something is selected; the view operations are always there so
/// a right click on empty ruler space is still useful.
pub fn timeline_menu(ctx: &TimelineMenuContext) -> Vec<MenuEntry> {
    let has_keys = ctx.selected_keys > 0;
    let mut m = Vec::new();
    if has_keys {
        m.push(action(MenuAction::Cut, "Cut keys", ctx.has_clipboard));
        m.push(action(MenuAction::Copy, "Copy keys", true));
        m.push(action(MenuAction::Paste, "Paste keys", ctx.has_clipboard));
        m.push(action(MenuAction::Duplicate, "Duplicate keys", true));
        m.push(action(MenuAction::Delete, "Delete keys", true));
        m.push(action(MenuAction::SelectAllKeys, "Select all keys", true));
        m.push(MenuEntry::Submenu {
            label: "Easing",
            children: vec![
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::Linear),
                    "Linear",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::EaseIn),
                    "Ease in",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::EaseOut),
                    "Ease out",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::EaseInOut),
                    "Ease in-out",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::Anticipate),
                    "Anticipate",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::Overshoot),
                    "Overshoot",
                    true,
                ),
                action(
                    MenuAction::SetEasing(renamite_animation::EasingPreset::Hold),
                    "Hold",
                    true,
                ),
            ],
        });
        m.push(MenuEntry::Separator);
    }
    if ctx.row_under_pointer {
        m.push(action(
            MenuAction::AddKeyAtPlayhead,
            "Add key at playhead",
            true,
        ));
    }
    m.push(MenuEntry::Submenu {
        label: "Zoom",
        children: vec![
            action(MenuAction::ZoomTimelineIn, "Zoom in", true),
            action(MenuAction::ZoomTimelineOut, "Zoom out", true),
            action(MenuAction::FitTimeline, "Fit to range", true),
        ],
    });
    m
}

/// Right-click menu for the viewport: empty canvas vs. an existing selection.
pub fn canvas_menu(ctx: &MenuContext) -> Vec<MenuEntry> {
    if ctx.selection.is_empty() {
        return empty_canvas_menu(ctx);
    }
    selection_canvas_menu(ctx)
}

fn empty_canvas_menu(ctx: &MenuContext) -> Vec<MenuEntry> {
    let mut m = vec![MenuEntry::Submenu {
        label: "Create",
        children: vec![
            action(MenuAction::CreateRect, "Rectangle", true),
            action(MenuAction::CreateEllipse, "Ellipse", true),
            action(MenuAction::CreateStar, "Star", true),
            action(MenuAction::CreateText, "Text", true),
        ],
    }];
    if ctx.has_clipboard {
        m.insert(0, action(MenuAction::Paste, "Paste", true));
        m.insert(1, MenuEntry::Separator);
    }
    m
}

fn selection_canvas_menu(ctx: &MenuContext) -> Vec<MenuEntry> {
    let any_locked = ctx
        .selection
        .iter()
        .any(|id| ctx.doc.nodes.get(*id).map(|n| n.locked).unwrap_or(true));
    let multi = ctx.selection.len() > 1;
    let single = ctx.selection.first().copied();
    let is_path = single.is_some_and(|id| {
        matches!(
            ctx.doc.nodes.get(id).map(|n| &n.kind),
            Some(NodeKind::Shape(ShapeKind::Path(_)))
        ) || is_path_group(ctx.doc, id)
    });
    let can_ungroup = single.is_some_and(|id| {
        matches!(
            ctx.doc.nodes.get(id).map(|n| &n.kind),
            Some(NodeKind::Group | NodeKind::Layer(_))
        )
    });

    let mut m = vec![
        action(MenuAction::Cut, "Cut", !any_locked),
        action(MenuAction::Copy, "Copy", true),
        action(MenuAction::Paste, "Paste", ctx.has_clipboard),
        action(MenuAction::Duplicate, "Duplicate", true),
        action(MenuAction::Clone, "Clone (live link)", !any_locked),
        action(MenuAction::Delete, "Delete", !any_locked),
        MenuEntry::Separator,
        action(MenuAction::Group, "Group", multi && same_parent(ctx)),
        action(MenuAction::Ungroup, "Ungroup", can_ungroup && !any_locked),
        MenuEntry::Separator,
        MenuEntry::Submenu {
            label: "Add modifier",
            children: vec![
                action(
                    MenuAction::AddTrimPath,
                    "Trim Path",
                    !any_locked && single.is_some(),
                ),
                action(
                    MenuAction::AddOffsetPath,
                    "Offset Path",
                    !any_locked && single.is_some(),
                ),
                action(
                    MenuAction::AddRoundCorners,
                    "Round Corners",
                    !any_locked && single.is_some(),
                ),
                action(
                    MenuAction::AddRepeater,
                    "Repeater",
                    !any_locked && single.is_some(),
                ),
                action(
                    MenuAction::AddZigZag,
                    "Zig Zag",
                    !any_locked && single.is_some(),
                ),
                action(
                    MenuAction::AddPuckerBloat,
                    "Pucker & Bloat",
                    !any_locked && single.is_some(),
                ),
            ],
        },
    ];
    if is_path {
        m.push(MenuEntry::Separator);
        m.push(action(MenuAction::EditPath, "Edit path", true));
    }
    m.push(action(
        MenuAction::CenterPivot,
        "Center Pivot",
        single.is_some() && !any_locked,
    ));
    let single_kind = single.and_then(|id| ctx.doc.nodes.get(id)).map(|n| &n.kind);
    if !multi {
        match single_kind {
            Some(NodeKind::Mask(_)) => {
                m.push(MenuEntry::Separator);
                m.push(action(
                    MenuAction::ToggleMaskInverted,
                    "Invert Mask",
                    !any_locked,
                ));
                m.push(action(
                    MenuAction::ReleaseMask,
                    "Release Clipping Path",
                    !any_locked,
                ));
            }
            Some(NodeKind::Shape(_)) => {
                m.push(MenuEntry::Separator);
                m.push(action(
                    MenuAction::UseAsClipMask,
                    "Use as Clipping Path",
                    !any_locked,
                ));
            }
            _ => {}
        }
    }
    m
}

fn action(id: MenuAction, label: &'static str, enabled: bool) -> MenuEntry {
    MenuEntry::Action {
        id,
        label,
        enabled,
        icon: None,
    }
}

fn same_parent(ctx: &MenuContext) -> bool {
    let mut parent = None;
    for &id in ctx.selection {
        let Some((p, _)) = ctx.doc.locate(id) else {
            return false;
        };
        if parent.is_none() {
            parent = Some(p);
        } else if parent != Some(p) {
            return false;
        }
    }
    parent.is_some()
}

fn is_path_group(doc: &Document, id: NodeId) -> bool {
    let Some(n) = doc.nodes.get(id) else {
        return false;
    };
    if !matches!(n.kind, NodeKind::Group | NodeKind::Layer(_)) {
        return false;
    }
    n.children.iter().any(|c| {
        matches!(
            doc.nodes.get(*c).map(|x| &x.kind),
            Some(NodeKind::Shape(ShapeKind::Path(_)))
        )
    })
}

#[derive(Clone, Copy)]
enum Reorder {
    Forward,
    Backward,
    Front,
    Back,
}

#[derive(Clone, Copy)]
enum ModKind {
    Trim,
    Offset,
    Round,
    Repeater,
    ZigZag,
    PuckerBloat,
}

/// Convert a menu action into outputs. Host-owned actions (`Rename`,
/// `Cut`, `Copy`, `Paste`, `Duplicate`) return nothing here - the session
/// implements them so it can update the clipboard / focus the rename field.
pub fn dispatch_menu_action(ctx: &MenuContext, action: &MenuAction) -> Vec<ToolOutput> {
    match action {
        MenuAction::Delete => {
            if ctx.selection.is_empty() {
                return vec![];
            }
            let mut cmds = SmallVec::new();
            for &id in ctx.selection {
                cmds.push(EditorCommand::RemoveNode { id });
            }
            vec![
                ToolOutput::BeginTransaction("Delete".into()),
                ToolOutput::Commands(cmds),
                ToolOutput::CommitTransaction,
                ToolOutput::RequestSelection(SelectionChange::Set(vec![])),
            ]
        }

        MenuAction::ToggleVisible => toggle_flags(ctx, true, false),
        MenuAction::ToggleLocked => toggle_flags(ctx, false, true),
        MenuAction::BringForward => reorder(ctx, Reorder::Forward),
        MenuAction::SendBackward => reorder(ctx, Reorder::Backward),
        MenuAction::BringToFront => reorder(ctx, Reorder::Front),
        MenuAction::SendToBack => reorder(ctx, Reorder::Back),

        MenuAction::Group => group_selection(ctx),
        MenuAction::Ungroup => ungroup(ctx),

        MenuAction::AddTrimPath => add_mod(ctx, ModKind::Trim),
        MenuAction::AddOffsetPath => add_mod(ctx, ModKind::Offset),
        MenuAction::AddRoundCorners => add_mod(ctx, ModKind::Round),
        MenuAction::AddRepeater => add_mod(ctx, ModKind::Repeater),
        MenuAction::AddZigZag => add_mod(ctx, ModKind::ZigZag),
        MenuAction::AddPuckerBloat => add_mod(ctx, ModKind::PuckerBloat),

        MenuAction::EditPath => vec![ToolOutput::SwitchTool(ToolId::PathEdit)],

        MenuAction::UseAsClipMask => mask_command(
            ctx,
            |id, _| EditorCommand::ConvertToMask { id },
            "Use as clipping path",
            true,
        ),
        MenuAction::ReleaseMask => mask_command(
            ctx,
            |id, _| EditorCommand::ReleaseMask { id },
            "Release clipping path",
            true,
        ),
        MenuAction::ToggleMaskInverted => mask_command(
            ctx,
            |id, inverted| EditorCommand::SetMaskInverted { id, inverted },
            "Invert mask",
            true,
        ),

        MenuAction::CreateRect => create_primitive(ctx, Prim::Rect),
        MenuAction::CreateEllipse => create_primitive(ctx, Prim::Ellipse),
        MenuAction::CreateStar => create_primitive(ctx, Prim::Star),
        MenuAction::CreateText => create_primitive(ctx, Prim::Text),

        MenuAction::SwitchTool(t) => vec![ToolOutput::SwitchTool(*t)],

        // Host-side in the session: needs scene + playhead, unavailable here.
        MenuAction::CenterPivot => vec![],
        MenuAction::Clone => vec![],

        // Timeline actions need key selection, playhead and zoom state; the
        // session owns all three.
        MenuAction::SelectAllKeys
        | MenuAction::AddKeyAtPlayhead
        | MenuAction::SetEasing(_)
        | MenuAction::ZoomTimelineIn
        | MenuAction::ZoomTimelineOut
        | MenuAction::FitTimeline => vec![],

        MenuAction::Rename
        | MenuAction::Cut
        | MenuAction::Copy
        | MenuAction::Paste
        | MenuAction::Duplicate => vec![],
    }
}

fn toggle_flags(ctx: &MenuContext, vis: bool, lock: bool) -> Vec<ToolOutput> {
    let mut cmds = SmallVec::new();
    for &id in ctx.selection {
        let Some(n) = ctx.doc.nodes.get(id) else {
            continue;
        };
        cmds.push(EditorCommand::SetNodeFlags {
            id,
            visible: vis.then_some(!n.visible),
            locked: lock.then_some(!n.locked),
        });
    }
    if cmds.is_empty() {
        return vec![];
    }
    let label = if vis { "Visibility" } else { "Lock" };
    vec![
        ToolOutput::BeginTransaction(label.into()),
        ToolOutput::Commands(cmds),
        ToolOutput::CommitTransaction,
    ]
}

fn mask_command<F: Fn(NodeId, bool) -> EditorCommand>(
    ctx: &MenuContext,
    build: F,
    label: &str,
    toggle_inverted: bool,
) -> Vec<ToolOutput> {
    let Some(&id) = ctx.selection.first() else {
        return vec![];
    };
    let inverted = match ctx.doc.nodes.get(id).map(|n| &n.kind) {
        Some(NodeKind::Mask(mask)) => mask.inverted,
        _ => false,
    };
    let cmd = build(id, if toggle_inverted { !inverted } else { inverted });
    vec![
        ToolOutput::BeginTransaction(label.into()),
        ToolOutput::Commands(smallvec![cmd]),
        ToolOutput::CommitTransaction,
    ]
}

fn reorder(ctx: &MenuContext, how: Reorder) -> Vec<ToolOutput> {
    let mut cmds = SmallVec::new();
    let mut parents: Vec<(Parent, Vec<NodeId>)> = Vec::new();
    for &id in ctx.selection {
        let Some((parent, _)) = ctx.doc.locate(id) else {
            continue;
        };
        match parents.iter_mut().find(|(known, _)| *known == parent) {
            Some((_, ids)) => ids.push(id),
            None => parents.push((parent, vec![id])),
        }
    }
    for (parent, mut ids) in parents {
        ids.sort_unstable();
        ids.dedup();
        let mut order = children_of(ctx.doc, parent);
        let original = order.clone();
        let mut moves: Vec<(NodeId, usize)> = Vec::new();
        // Every move shifts the indices after it, so simulate on `order`
        // instead of reusing positions resolved from the document.
        let mut sorted = ids.clone();
        sorted.sort_by_key(|id| order.iter().position(|x| x == id).unwrap_or(usize::MAX));
        match how {
            Reorder::Front => {
                for slot in 0..sorted.len() {
                    let id = sorted[slot];
                    let Some(current) = order.iter().position(|x| *x == id) else {
                        continue;
                    };
                    if current == slot {
                        continue;
                    }
                    moves.push((id, slot));
                    let node = order.remove(current);
                    order.insert(slot, node);
                }
            }
            Reorder::Back => {
                for id in sorted {
                    let Some(current) = order.iter().position(|x| *x == id) else {
                        continue;
                    };
                    let last = order.len() - 1;
                    if current == last {
                        continue;
                    }
                    moves.push((id, last));
                    let node = order.remove(current);
                    order.push(node);
                }
            }
            Reorder::Forward => {
                for id in sorted {
                    let Some(current) = order.iter().position(|x| *x == id) else {
                        continue;
                    };
                    if current == 0 || ids.contains(&order[current - 1]) {
                        continue;
                    }
                    moves.push((id, current - 1));
                    order.swap(current - 1, current);
                }
            }
            Reorder::Backward => {
                for id in sorted.into_iter().rev() {
                    let Some(current) = order.iter().position(|x| *x == id) else {
                        continue;
                    };
                    if current + 1 >= order.len() || ids.contains(&order[current + 1]) {
                        continue;
                    }
                    moves.push((id, current + 1));
                    order.swap(current, current + 1);
                }
            }
        }
        if order != original {
            cmds.extend(
                moves
                    .into_iter()
                    .map(|(id, index)| EditorCommand::MoveNode {
                        id,
                        new_parent: parent,
                        index,
                    }),
            );
        }
    }
    if cmds.is_empty() {
        return vec![];
    }
    vec![
        ToolOutput::BeginTransaction("Reorder".into()),
        ToolOutput::Commands(cmds),
        ToolOutput::CommitTransaction,
    ]
}

fn children_of(doc: &Document, parent: Parent) -> Vec<NodeId> {
    match parent {
        Parent::Comp(c) => doc
            .compositions
            .get(c)
            .map(|c| c.children.clone())
            .unwrap_or_default(),
        Parent::Node(n) => doc
            .nodes
            .get(n)
            .map(|n| n.children.clone())
            .unwrap_or_default(),
    }
}

fn add_mod(ctx: &MenuContext, kind: ModKind) -> Vec<ToolOutput> {
    let Some(&target) = ctx.selection.first() else {
        return vec![];
    };
    let cmd = match kind {
        ModKind::Trim => crate::modifiers::cmd_add_trim_path_after(ctx.doc, target),
        ModKind::Offset => crate::modifiers::cmd_add_offset_path_after(ctx.doc, target, 10.0),
        ModKind::Round => crate::modifiers::cmd_add_round_corners_after(ctx.doc, target, 10.0),
        ModKind::Repeater => crate::modifiers::cmd_add_repeater_after(ctx.doc, target),
        ModKind::ZigZag => crate::modifiers::cmd_add_zigzag_after(ctx.doc, target),
        ModKind::PuckerBloat => crate::modifiers::cmd_add_pucker_bloat_after(ctx.doc, target, 50.0),
    };
    let Some(cmd) = cmd else {
        return vec![];
    };
    vec![
        ToolOutput::BeginTransaction("Add modifier".into()),
        ToolOutput::Commands(smallvec![cmd]),
        ToolOutput::CommitTransaction,
    ]
}

fn group_selection(ctx: &MenuContext) -> Vec<ToolOutput> {
    let ids: Vec<NodeId> = ctx.selection.to_vec();
    if ids.len() < 2 {
        return vec![];
    }
    let Some((parent, _)) = ctx.doc.locate(ids[0]) else {
        return vec![];
    };
    if ids
        .iter()
        .skip(1)
        .any(|&id| ctx.doc.locate(id).map(|(p, _)| p != parent).unwrap_or(true))
    {
        return vec![];
    }
    vec![
        ToolOutput::BeginTransaction("Group".into()),
        ToolOutput::Commands(smallvec![EditorCommand::GroupSelection {
            ids,
            parent,
            index: 0,
            group: None,
        }]),
        ToolOutput::CommitTransaction,
    ]
}

fn ungroup(ctx: &MenuContext) -> Vec<ToolOutput> {
    let Some(&id) = ctx.selection.first() else {
        return vec![];
    };
    let Some((g_parent, g_index)) = ctx.doc.locate(id) else {
        return vec![];
    };
    let Some(group) = ctx.doc.nodes.get(id) else {
        return vec![];
    };
    let kids: Vec<NodeId> = group.children.clone();
    if kids.is_empty() {
        return vec![];
    }
    let mut cmds = SmallVec::new();
    let group_transform = group.transform.clone();
    for (offset, k) in kids.into_iter().enumerate() {
        if let Some(kid) = ctx.doc.nodes.get(k)
            && node_supports_transform(&kid.kind)
        {
            let baked = group_transform.compose_parent(&kid.transform);
            if baked != kid.transform {
                cmds.push(EditorCommand::SetNodeTransform {
                    id: k,
                    transform: baked,
                });
            }
        }
        cmds.push(EditorCommand::MoveNode {
            id: k,
            new_parent: g_parent,
            index: g_index + offset,
        });
    }
    cmds.push(EditorCommand::RemoveNode { id });
    vec![
        ToolOutput::BeginTransaction("Ungroup".into()),
        ToolOutput::Commands(cmds),
        ToolOutput::CommitTransaction,
    ]
}

enum Prim {
    Rect,
    Ellipse,
    Star,
    Text,
}

fn centered_group(name: impl Into<String>, center: DVec2) -> Node {
    let mut group = Node::new(name, NodeKind::Group);
    group.transform.position = Animated::new(center);
    group.transform.anchor = Animated::new(center);
    group
}

fn create_primitive(ctx: &MenuContext, prim: Prim) -> Vec<ToolOutput> {
    let pos = ctx.world_pos.unwrap_or(DVec2::new(180.0, 180.0));
    let paint = ctx.current_paint.snapshot(0.0);
    let (name, shape): (&str, ShapeKind) = match prim {
        Prim::Rect => (
            "Rectangle",
            ShapeKind::Rect {
                pos: Animated::new(pos),
                size: Animated::new(DVec2::new(120.0, 120.0)),
                rounded: Animated::new(0.0),
            },
        ),
        Prim::Ellipse => (
            "Ellipse",
            ShapeKind::Ellipse {
                pos: Animated::new(pos),
                size: Animated::new(DVec2::new(120.0, 120.0)),
            },
        ),
        Prim::Star => (
            "Star",
            ShapeKind::Star {
                pos: Animated::new(pos),
                points: Animated::new(5.0),
                inner_r: Animated::new(48.0),
                outer_r: Animated::new(120.0),
                roundness: Animated::new(0.0),
                kind: StarKind::Star,
            },
        ),
        Prim::Text => return create_text(ctx, pos, paint),
    };

    vec![
        ToolOutput::BeginTransaction(format!("Create {name}")),
        ToolOutput::Commands(smallvec![EditorCommand::InsertNode {
            parent: Parent::Comp(ctx.comp),
            index: 0,
            tree: NodeTree::with_children(
                centered_group(name, pos),
                vec![
                    NodeTree::leaf(Node::new("Shape", NodeKind::Shape(shape))),
                    NodeTree::leaf(Node::new(
                        "Fill",
                        NodeKind::Style(StyleKind::Fill {
                            paint,
                            rule: FillRule::NonZero,
                        }),
                    )),
                ],
            ),
        }]),
        ToolOutput::CommitTransaction,
        ToolOutput::SwitchTool(ToolId::Select),
    ]
}

fn create_text(ctx: &MenuContext, pos: DVec2, paint: StylePaint) -> Vec<ToolOutput> {
    let mut text_node = Node::new(
        "Text",
        NodeKind::Text(TextNode {
            text: "Text".into(),
            size: Animated::new(48.0),
            align: TextAlign::Left,
            font: None,
            tracking: Animated::new(0.0),
            leading: Animated::new(0.0),
        }),
    );
    text_node.transform.position = Animated::new(pos);
    let tree = NodeTree::with_children(
        centered_group("Text", pos),
        vec![
            NodeTree::leaf(text_node),
            NodeTree::leaf(Node::new(
                "Fill",
                NodeKind::Style(StyleKind::Fill {
                    paint,
                    rule: FillRule::NonZero,
                }),
            )),
        ],
    );
    vec![
        ToolOutput::BeginTransaction("Create text".into()),
        ToolOutput::Commands(smallvec![EditorCommand::InsertNode {
            parent: Parent::Comp(ctx.comp),
            index: 0,
            tree,
        }]),
        ToolOutput::CommitTransaction,
        ToolOutput::SwitchTool(ToolId::Select),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attach(doc: &mut Document, parent: Parent, name: &str, kind: NodeKind) -> NodeId {
        let id = doc.create_node(Node::new(name, kind));
        let index = match parent {
            Parent::Comp(c) => doc.compositions[c].children.len(),
            Parent::Node(n) => doc.nodes[n].children.len(),
        };
        doc.attach(id, parent, index).unwrap();
        id
    }

    fn commands(outputs: &[ToolOutput]) -> Vec<&EditorCommand> {
        outputs
            .iter()
            .filter_map(|output| match output {
                ToolOutput::Commands(commands) => Some(commands.iter()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn moves(outputs: &[ToolOutput]) -> Vec<(NodeId, usize)> {
        commands(outputs)
            .into_iter()
            .filter_map(|command| match command {
                EditorCommand::MoveNode { id, index, .. } => Some((*id, *index)),
                _ => None,
            })
            .collect()
    }

    fn context<'a>(
        doc: &'a Document,
        selection: &'a [NodeId],
        paint: &'a StylePaint,
        main: CompId,
    ) -> MenuContext<'a> {
        MenuContext {
            doc,
            selection,
            comp: main,
            world_pos: None,
            has_clipboard: false,
            current_paint: paint,
        }
    }

    #[test]
    fn ungroup_keeps_child_order() {
        let mut doc = Document::empty();
        let main = doc.main;
        let group = attach(&mut doc, Parent::Comp(main), "Group", NodeKind::Group);
        let a = attach(&mut doc, Parent::Node(group), "A", NodeKind::Group);
        let b = attach(&mut doc, Parent::Node(group), "B", NodeKind::Group);
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let selection = [group];
        let ctx = context(&doc, &selection, &paint, main);
        assert_eq!(moves(&ungroup(&ctx)), vec![(a, 0), (b, 1)]);
    }

    #[test]
    fn ungroup_keeps_child_order_after_siblings() {
        let mut doc = Document::empty();
        let main = doc.main;
        attach(&mut doc, Parent::Comp(main), "Top", NodeKind::Group);
        attach(&mut doc, Parent::Comp(main), "Second", NodeKind::Group);
        let group = attach(&mut doc, Parent::Comp(main), "Group", NodeKind::Group);
        let a = attach(&mut doc, Parent::Node(group), "A", NodeKind::Group);
        let b = attach(&mut doc, Parent::Node(group), "B", NodeKind::Group);
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let selection = [group];
        let ctx = context(&doc, &selection, &paint, main);
        assert_eq!(moves(&ungroup(&ctx)), vec![(a, 2), (b, 3)]);
    }

    #[test]
    fn ungroup_bakes_group_transform() {
        let mut doc = Document::empty();
        let main = doc.main;
        let group = attach(&mut doc, Parent::Comp(main), "Group", NodeKind::Group);
        let child = attach(&mut doc, Parent::Node(group), "A", NodeKind::Group);
        doc.nodes[group].transform.position = Animated::new(DVec2::new(10.0, 20.0));
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let selection = [group];
        let ctx = context(&doc, &selection, &paint, main);
        let outputs = ungroup(&ctx);
        let baked = commands(&outputs)
            .into_iter()
            .find_map(|command| match command {
                EditorCommand::SetNodeTransform { id, transform } if *id == child => {
                    Some(transform)
                }
                _ => None,
            })
            .expect("child transform baked");
        assert_eq!(baked.position.value_at(0.0), DVec2::new(10.0, 20.0));
    }

    #[test]
    fn reorder_front_tracks_shifting_indices() {
        let mut doc = Document::empty();
        let main = doc.main;
        let ids = four_siblings(&mut doc);
        let selection = [ids[2], ids[1]];
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let ctx = context(&doc, &selection, &paint, main);
        assert_eq!(
            moves(&reorder(&ctx, Reorder::Front)),
            vec![(ids[1], 0), (ids[2], 1)]
        );
    }

    #[test]
    fn reorder_back_tracks_shifting_indices() {
        let mut doc = Document::empty();
        let main = doc.main;
        let ids = four_siblings(&mut doc);
        let selection = [ids[0], ids[1]];
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let ctx = context(&doc, &selection, &paint, main);
        assert_eq!(
            moves(&reorder(&ctx, Reorder::Back)),
            vec![(ids[0], 3), (ids[1], 3)]
        );
    }

    #[test]
    fn reorder_forward_keeps_selected_run_together() {
        let mut doc = Document::empty();
        let main = doc.main;
        let ids = four_siblings(&mut doc);
        let selection = [ids[0], ids[1]];
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let ctx = context(&doc, &selection, &paint, main);
        assert!(moves(&reorder(&ctx, Reorder::Forward)).is_empty());
    }

    #[test]
    fn reorder_ignores_duplicate_selection() {
        let mut doc = Document::empty();
        let main = doc.main;
        let ids = four_siblings(&mut doc);
        let selection = [ids[0], ids[0]];
        let paint = StylePaint::solid(renamite_model::Color::BLACK);
        let ctx = context(&doc, &selection, &paint, main);
        assert!(moves(&reorder(&ctx, Reorder::Front)).is_empty());
    }

    fn four_siblings(doc: &mut Document) -> Vec<NodeId> {
        let main = doc.main;
        (0..4)
            .map(|i| attach(doc, Parent::Comp(main), &format!("n{i}"), NodeKind::Group))
            .collect()
    }
}
