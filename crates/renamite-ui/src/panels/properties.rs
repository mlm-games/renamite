//! Properties inspector: sections, scrubbable numbers, color swatch, keyframe diamonds.
//!
//! Pure data (rows, diamond state, edit commands) comes from
//! `renamite_behavior_common::inspect`; this panel only renders rows and routes
//! pointer drag / click into those helpers. Every edit goes through the shared
//! `resolve_property_edit` authoring loop (static vs key-at-playhead + record).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kurbo::{Point as KurboPoint, Shape as _};
use renamite_animation::{Angle, Frame};
use renamite_behavior_common::inspect::{
    DiamondState, PropKind, PropRow, apply_value_to_each, cmd_set_value, cmd_toggle_key,
    props_for_node, props_for_selection,
};
use renamite_behavior_common::modifiers::{
    cmd_add_offset_path_after, cmd_add_pucker_bloat_after, cmd_add_repeater_after,
    cmd_add_round_corners_after, cmd_add_trim_path_after, cmd_add_warp_after, cmd_add_zigzag_after,
};
use renamite_behavior_common::stroke::{
    WIDTH_PROFILE_PRESETS, cmd_add_stroke_dash_pair, cmd_clear_stroke_profile,
    cmd_disable_stroke_dash, cmd_enable_stroke_dash, cmd_remove_stroke_dash_pair,
    cmd_seed_stroke_profile,
};
use renamite_history::{EditorCommand, ToolOutput, resolve_property_edit};
use renamite_model::{
    Color, GradientKind, GradientStop, GradientStops, NodeId, NodeKind, PropPath, ShapeKind,
    StyleKind, StylePaint, Value, node_world_affine,
};
use repose_core::input::PointerEvent;
use repose_core::{
    AlignItems, Dp, DpSize, FocusRequester, ImeAction, KeyboardCapitalization, KeyboardOptions,
    KeyboardType, Modifier, Overflow, PaddingValues, UnitExt, View, remember_with_key,
    request_frame, theme,
};
use repose_material::material3::{
    IconButton, IconButtonConfig, TooltipBox, TooltipConfig, TooltipState,
};
use repose_ui::scroll::{ScrollArea, remember_scroll_state};
use repose_ui::{Box, Column, FlowRow, FlowRowConfig, Row, Text, TextStyle, ViewExt};
use smallvec::smallvec;

use crate::components::{CompactIconAction, PanelHeader, SectionDrag};
use crate::session::{
    EditorMode, InspectorDrag, PickerTarget, Session, SessionRef, overlay_anchor,
};
use crate::symbols::{AppIcon, Symbols};

/// Opt a section card into the panel's drag-to-reorder list.
///
/// `id` is the order key. It must be stable across selections, so it cannot
/// embed a `NodeId` the way the collapse-state key does.
fn section_drag(
    session: SessionRef,
    id: impl Into<String>,
    label: impl Into<String>,
) -> Option<SectionDrag> {
    let id = id.into();
    let label = label.into();
    Some(SectionDrag {
        id: id.clone(),
        label,
        on_drop: Rc::new(move |dragged, after| {
            session
                .borrow_mut()
                .move_property_section(dragged, &id, after);
        }),
    })
}

pub fn PropertiesPanel(session: SessionRef) -> View {
    let th = theme();
    let (rows, playhead, record, ids, inspect_ids, diamond_quiet) = {
        let s = session.borrow();
        let ids = s.selection.nodes.clone();
        let playhead = Frame(s.playback.head.round() as i64);
        let diamond_quiet = s.mode == EditorMode::Design;
        // Design mode never keyframes: central `record_for_writes` gate.
        let record = s.record_for_writes();
        let inspect_ids: Vec<NodeId> = if ids.len() == 1 {
            let raw = ids[0];
            let id = painted_shape_for_style(&s, raw)
                .or_else(|| {
                    let unwrapped = effective_inspect_id(&s.file.document, raw);
                    painted_shape_for_style(&s, unwrapped).or(Some(unwrapped))
                })
                .unwrap_or(raw);
            vec![id]
        } else {
            ids.clone()
        };
        let rows = props_for_selection(&s.file.document, &inspect_ids, playhead);
        (rows, playhead, record, ids, inspect_ids, diamond_quiet)
    };

    if ids.is_empty() {
        let (comp_id, comp_name, size, rate, range) = {
            let s = session.borrow();
            let comp_id = s.file.document.main;
            let comp = &s.file.document.compositions[comp_id];
            (comp_id, comp.name.clone(), comp.size, comp.rate, comp.range)
        };
        let comp_section = {
            let th = theme();
            let duration = (range.1.0 - range.0.0).max(0);
            crate::components::CollapsibleSection(
                "composition_props",
                format!("Composition, {comp_name}"),
                vec![],
                Column(Modifier::new().fill_max_width()).child((
                    // Name row
                    Row(Modifier::new()
                        .fill_max_width()
                        .padding_values(PaddingValues {
                            left: Dp(12.0),
                            right: Dp(8.0),
                            top: Dp(6.0),
                            bottom: Dp(2.0),
                        })
                        .gap(Dp(8.0))
                        .align_items(AlignItems::CENTER))
                    .child((
                        Text("Name")
                            .size(th.typography.body_medium)
                            .color(th.on_surface)
                            .modifier(Modifier::new().width(Dp(96.0))),
                        Box(Modifier::new().width(Dp(176.0))).child(
                            crate::components::AppTextField(
                                format!("comp_name_{comp_id:?}"),
                                comp_name.clone(),
                                "Name",
                                false,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        let name = text.trim().to_string();
                                        if name.is_empty() {
                                            return;
                                        }
                                        let mut s = session.borrow_mut();
                                        s.apply_outputs(smallvec![
                                            ToolOutput::BeginTransaction(
                                                "Set composition name".into()
                                            ),
                                            ToolOutput::Commands(smallvec![
                                                EditorCommand::SetCompositionName {
                                                    comp: comp_id,
                                                    name: name.clone(),
                                                }
                                            ]),
                                            ToolOutput::CommitTransaction,
                                        ]);
                                    }
                                },
                            ),
                        ),
                    )),
                    Row(Modifier::new()
                        .fill_max_width()
                        .padding_values(PaddingValues {
                            left: Dp(12.0),
                            right: Dp(8.0),
                            top: Dp(6.0),
                            bottom: Dp(6.0),
                        })
                        .gap(Dp(8.0))
                        .align_items(AlignItems::CENTER))
                    .child((
                        Text("Size")
                            .size(th.typography.body_medium)
                            .color(th.on_surface)
                            .modifier(Modifier::new().width(Dp(96.0))),
                        Box(Modifier::new().width(Dp(84.0))).child(
                            crate::components::AppTextField(
                                format!("comp_w_{comp_id:?}"),
                                size.0.to_string(),
                                "W",
                                true,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        if let Ok(w) = text.trim().parse::<u32>() {
                                            let mut s = session.borrow_mut();
                                            let h = s.file.document.compositions[comp_id].size.1;
                                            s.apply_outputs(smallvec![
                                                ToolOutput::BeginTransaction(
                                                    "Set composition size".into()
                                                ),
                                                ToolOutput::Commands(smallvec![
                                                    EditorCommand::SetCompositionSize {
                                                        comp: comp_id,
                                                        size: (w.max(1), h.max(1)),
                                                    }
                                                ]),
                                                ToolOutput::CommitTransaction,
                                            ]);
                                        }
                                    }
                                },
                            ),
                        ),
                        Text("x")
                            .size(th.typography.body_medium)
                            .color(th.on_surface_variant),
                        Box(Modifier::new().width(Dp(84.0))).child(
                            crate::components::AppTextField(
                                format!("comp_h_{comp_id:?}"),
                                size.1.to_string(),
                                "H",
                                true,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        if let Ok(h) = text.trim().parse::<u32>() {
                                            let mut s = session.borrow_mut();
                                            let w = s.file.document.compositions[comp_id].size.0;
                                            s.apply_outputs(smallvec![
                                                ToolOutput::BeginTransaction(
                                                    "Set composition size".into()
                                                ),
                                                ToolOutput::Commands(smallvec![
                                                    EditorCommand::SetCompositionSize {
                                                        comp: comp_id,
                                                        size: (w.max(1), h.max(1)),
                                                    }
                                                ]),
                                                ToolOutput::CommitTransaction,
                                            ]);
                                        }
                                    }
                                },
                            ),
                        ),
                        Text("px")
                            .size(th.typography.label_medium)
                            .color(th.on_surface_variant),
                    )),
                    // Frame rate: editable fps (num, den=1)
                    Row(Modifier::new()
                        .fill_max_width()
                        .padding_values(PaddingValues {
                            left: Dp(12.0),
                            right: Dp(8.0),
                            top: Dp(2.0),
                            bottom: Dp(6.0),
                        })
                        .gap(Dp(8.0))
                        .align_items(AlignItems::CENTER))
                    .child((
                        Text("Frame rate")
                            .size(th.typography.body_medium)
                            .color(th.on_surface)
                            .modifier(Modifier::new().width(Dp(96.0))),
                        Box(Modifier::new().width(Dp(84.0))).child(
                            crate::components::AppTextField(
                                format!("comp_fps_{comp_id:?}"),
                                rate.num.to_string(),
                                "fps",
                                true,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        if let Ok(num) = text.trim().parse::<u32>() {
                                            let mut s = session.borrow_mut();
                                            s.apply_outputs(smallvec![
                                                ToolOutput::BeginTransaction(
                                                    "Set frame rate".into()
                                                ),
                                                ToolOutput::Commands(smallvec![
                                                    EditorCommand::SetCompositionRate {
                                                        comp: comp_id,
                                                        rate: renamite_animation::FrameRate {
                                                            num: num.max(1),
                                                            den: 1,
                                                        },
                                                    }
                                                ]),
                                                ToolOutput::CommitTransaction,
                                            ]);
                                        }
                                    }
                                },
                            ),
                        ),
                        Text(format!("/{} fps", rate.den))
                            .size(th.typography.label_medium)
                            .color(th.on_surface_variant),
                    )),
                    // Range: editable In / Out
                    Row(Modifier::new()
                        .fill_max_width()
                        .padding_values(PaddingValues {
                            left: Dp(12.0),
                            right: Dp(8.0),
                            top: Dp(4.0),
                            bottom: Dp(4.0),
                        })
                        .gap(Dp(8.0))
                        .align_items(AlignItems::CENTER))
                    .child((
                        Text("Range")
                            .size(th.typography.body_medium)
                            .color(th.on_surface)
                            .modifier(Modifier::new().width(Dp(96.0))),
                        Box(Modifier::new().width(Dp(84.0))).child(
                            crate::components::AppTextField(
                                format!("comp_in_{comp_id:?}"),
                                range.0.0.to_string(),
                                "In",
                                true,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        if let Ok(v) = text.trim().parse::<i64>() {
                                            let mut s = session.borrow_mut();
                                            s.apply_outputs(smallvec![
                                                ToolOutput::BeginTransaction(
                                                    "Set composition range".into()
                                                ),
                                                ToolOutput::Commands(smallvec![
                                                    EditorCommand::SetCompositionRange {
                                                        comp: comp_id,
                                                        start: Some(Frame(v)),
                                                        end: None,
                                                    }
                                                ]),
                                                ToolOutput::CommitTransaction,
                                            ]);
                                        }
                                    }
                                },
                            ),
                        ),
                        Text("–")
                            .size(th.typography.body_medium)
                            .color(th.on_surface_variant),
                        Box(Modifier::new().width(Dp(84.0))).child(
                            crate::components::AppTextField(
                                format!("comp_out_{comp_id:?}"),
                                range.1.0.to_string(),
                                "Out",
                                true,
                                32.0,
                                {
                                    let session = session.clone();
                                    move |text: String| {
                                        if let Ok(v) = text.trim().parse::<i64>() {
                                            let mut s = session.borrow_mut();
                                            s.apply_outputs(smallvec![
                                                ToolOutput::BeginTransaction(
                                                    "Set composition range".into()
                                                ),
                                                ToolOutput::Commands(smallvec![
                                                    EditorCommand::SetCompositionRange {
                                                        comp: comp_id,
                                                        start: None,
                                                        end: Some(Frame(v)),
                                                    }
                                                ]),
                                                ToolOutput::CommitTransaction,
                                            ]);
                                        }
                                    }
                                },
                            ),
                        ),
                    )),
                    Row(Modifier::new()
                        .fill_max_width()
                        .padding_values(PaddingValues {
                            left: Dp(12.0),
                            right: Dp(12.0),
                            top: Dp(2.0),
                            bottom: Dp(8.0),
                        })
                        .gap(Dp(8.0)))
                    .child((
                        Box(Modifier::new().width(Dp(96.0))),
                        Text(format!("{duration} frames"))
                            .size(th.typography.label_medium)
                            .color(th.on_surface_variant),
                    )),
                )),
                None,
            )
        };
        return Column(Modifier::new().fill_max_size()).child((
            PanelHeader(Symbols::settings, "Properties", vec![]),
            Text("No selection")
                .size(th.typography.body_medium)
                .color(th.on_surface_variant)
                .modifier(Modifier::new().padding(Dp(16.0))),
            if session.borrow().show_hints() {
                Text("Select a layer on the canvas or in Layers to edit its properties.")
                    .size(th.typography.body_small)
                    .color(th.on_surface_variant)
                    .modifier(Modifier::new().padding_values(repose_core::PaddingValues {
                        left: Dp(16.0),
                        right: Dp(16.0),
                        top: Dp(0.0),
                        bottom: Dp(12.0),
                    }))
            } else {
                Box(Modifier::new())
            },
            comp_section,
        ));
    }

    let title = if ids.len() == 1 {
        session
            .borrow()
            .file
            .document
            .nodes
            .get(ids[0])
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "Properties".into())
    } else {
        format!("{} layers", ids.len())
    };

    let mut sections: Vec<(&str, Vec<PropRow>)> = Vec::new();
    for row in rows {
        // Merge by name, not just against the tail: a section order key must be
        // unique or two cards end up welded together when reordering.
        match sections
            .iter_mut()
            .find(|(name, _)| *name == row.desc.section)
        {
            Some((_, props)) => props.push(row),
            None => sections.push((row.desc.section, vec![row])),
        }
    }

    let mut header_actions: Vec<View> = vec![crate::CompactSwatchButton(session.clone())];
    if !diamond_quiet {
        header_actions.push(CompactIconAction(
            if record {
                Symbols::stop_circle
            } else {
                Symbols::radio_button_unchecked
            },
            if record {
                "Stop recording keys"
            } else {
                "Record keys on edit"
            },
            {
                let session = session.clone();
                move || {
                    let mut s = session.borrow_mut();
                    s.record = !s.record;
                    s.revision = s.revision.wrapping_add(1);
                    request_frame();
                }
            },
        ));
    }
    let mut children: Vec<View> = vec![PanelHeader(Symbols::settings, title, header_actions)];
    if ids.len() == 1
        && let Some(v) = identity_section(session.clone(), ids[0])
    {
        children.push(v);
    }
    // Use effective inspect id for shape/text appearance and modifier routing
    let inspect_id_opt = if ids.len() == 1 {
        Some(inspect_ids[0])
    } else {
        None
    };
    let generic_target_ids = if ids.len() == 1 {
        inspect_ids.clone()
    } else {
        ids.clone()
    };
    let build_prop_section = |section: &str, props: &[PropRow]| -> (String, View) {
        let id = format!("props:{section}");
        let view = crate::components::CollapsibleSection(
            format!("props_section_{section}"),
            section,
            vec![],
            Column(Modifier::new().fill_max_width()).child(
                props
                    .iter()
                    .map(|prop| {
                        PropRowView(
                            session.clone(),
                            generic_target_ids.clone(),
                            prop.clone(),
                            playhead,
                            record,
                            diamond_quiet,
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            section_drag(session.clone(), id.clone(), section),
        );
        (id, view)
    };
    let mut transform: Vec<(String, View)> = Vec::new();
    let mut content: Vec<(String, View)> = Vec::new();
    let mut appearance: Vec<(String, View)> = Vec::new();
    let mut modifier: Vec<(String, View)> = Vec::new();
    if let Some(inspect_id) = inspect_id_opt {
        let app_opt = {
            let s = session.borrow();
            appearance_for(&s, inspect_id)
        };
        if let Some(app) = app_opt {
            if let Some(fill_id) = app.fill {
                if let Some((paint_id, v)) = paint_section_for_style(
                    session.clone(),
                    app.shape_for_axis,
                    fill_id,
                    playhead,
                    record,
                ) {
                    appearance.push((paint_id, v));
                }
                if let Some(v) = style_prop_rows(
                    session.clone(),
                    fill_id,
                    playhead,
                    record,
                    diamond_quiet,
                    "Fill",
                ) {
                    appearance.push(("style:Fill".into(), v));
                }
            }
            if let Some(stroke_id) = app.stroke {
                if let Some((paint_id, v)) = paint_section_for_style(
                    session.clone(),
                    app.shape_for_axis,
                    stroke_id,
                    playhead,
                    record,
                ) {
                    appearance.push((paint_id, v));
                }
                if let Some(v) = style_prop_rows(
                    session.clone(),
                    stroke_id,
                    playhead,
                    record,
                    diamond_quiet,
                    "Stroke",
                ) {
                    appearance.push(("style:Stroke".into(), v));
                }
                if let Some(v) =
                    stroke_dash_section(session.clone(), stroke_id, playhead, record, diamond_quiet)
                {
                    appearance.push(("dash".into(), v));
                }
                if let Some(v) = stroke_width_profile_section(session.clone(), stroke_id) {
                    appearance.push(("width_profile".into(), v));
                }
            }
            let mut chips: Vec<View> = Vec::new();
            match app.fill {
                None => chips.push(style_action_chip(
                    session.clone(),
                    app.shape_for_axis,
                    StyleAction::Add(StyleAdd::Fill),
                )),
                Some(_) => chips.push(style_action_chip(
                    session.clone(),
                    app.shape_for_axis,
                    StyleAction::Remove(StyleAdd::Fill),
                )),
            }
            match app.stroke {
                None => chips.push(style_action_chip(
                    session.clone(),
                    app.shape_for_axis,
                    StyleAction::Add(StyleAdd::Stroke),
                )),
                Some(_) => chips.push(style_action_chip(
                    session.clone(),
                    app.shape_for_axis,
                    StyleAction::Remove(StyleAdd::Stroke),
                )),
            }
            appearance.push((
                "style_actions".to_owned(),
                crate::components::CollapsibleSection(
                    "add_style_section",
                    "Appearance",
                    vec![],
                    FlowRow(
                        Modifier::new()
                            .fill_max_width()
                            .padding_values(PaddingValues {
                                left: Dp(12.0),
                                right: Dp(12.0),
                                top: Dp(8.0),
                                bottom: Dp(8.0),
                            })
                            .gap(Dp(8.0)),
                        FlowRowConfig::default(),
                    )
                    .child(chips),
                    section_drag(session.clone(), "style_actions", "Appearance"),
                ),
            ));
        } else if let Some((paint_id, v)) =
            paint_section(session.clone(), &[inspect_id], playhead, record)
        {
            appearance.push((paint_id, v));
            if let Some(section) =
                stroke_dash_section(session.clone(), inspect_id, playhead, record, diamond_quiet)
            {
                appearance.push(("dash".into(), section));
            }
        } else if let Some(section) =
            stroke_dash_section(session.clone(), inspect_id, playhead, record, diamond_quiet)
        {
            appearance.push(("dash".into(), section));
        }
    }

    let showed_text_section = if let Some(inspect_id) = inspect_id_opt {
        match text_section(session.clone(), inspect_id) {
            Some(section) => {
                content.push(("text".into(), section));
                true
            }
            None => false,
        }
    } else {
        false
    };

    if let Some(inspect_id) = inspect_id_opt
        && let Some(section) = image_meta_section(session.clone(), inspect_id)
    {
        content.push(("image".into(), section));
    }

    for (section, props) in sections {
        // Skip duplicate Fill/Stroke generic sections when paint already shown via style_prop_rows,
        // and skip Text when the dedicated text_section already covers size/align.
        let skip_duplicate = if let Some(id) = inspect_id_opt {
            match section {
                "Fill" | "Stroke" => {
                    let s = session.borrow();
                    appearance_for(&s, id).is_some()
                }
                "Text" => showed_text_section,
                _ => false,
            }
        } else {
            false
        };
        if skip_duplicate {
            continue;
        }
        let (id, view) = build_prop_section(section, &props);
        // Same grouping the panel has always shipped, so an untouched session
        // renders byte-for-byte the layout it did before.
        match section {
            "Transform" => transform.push((id, view)),
            "Shape" | "Text" | "Image" | "Mask" => content.push((id, view)),
            "Fill" | "Stroke" => appearance.push((id, view)),
            _ => modifier.push((id, view)),
        }
    }

    let mut cards: Vec<(String, View)> = Vec::new();
    cards.append(&mut transform);
    cards.append(&mut content);
    cards.append(&mut appearance);
    cards.append(&mut modifier);

    {
        let mut order: Vec<String> = cards.iter().map(|(id, _)| id.clone()).collect();
        session.borrow_mut().sort_property_sections(&mut order);
        let rank = |id: &String| order.iter().position(|k| k == id).unwrap_or(usize::MAX);
        cards.sort_by_key(|(id, _)| rank(id));
    }

    for (_, view) in cards {
        children.push(view);
    }

    if let Some(inspect_id) = inspect_id_opt
        && let Some(v) = add_modifier_row(session.clone(), inspect_id)
    {
        children.push(v);
    }

    if !ids.is_empty() {
        children.push(align_section(session.clone(), ids.len()));
        children.push(canvas_section(session.clone()));
    }

    if let Some(inspect_id) = inspect_id_opt {
        if let Some(v) = layer_section(session.clone(), inspect_id) {
            children.push(v);
        }
        if let Some(v) = precomp_section(session.clone(), inspect_id) {
            children.push(v);
        }
        if let Some(v) = use_section(session.clone(), inspect_id) {
            children.push(v);
        }
        if inspect_id != ids[0] {
            if let Some(v) = layer_section(session.clone(), ids[0]) {
                children.push(v);
            }
            if let Some(v) = precomp_section(session.clone(), ids[0]) {
                children.push(v);
            }
            if let Some(v) = use_section(session.clone(), ids[0]) {
                children.push(v);
            }
        }
    }

    let header = children.remove(0);
    Column(Modifier::new().fill_max_size()).child((
        header,
        ScrollArea(
            Modifier::new().fill_max_size(),
            remember_scroll_state("properties_scroll"),
            Column(Modifier::new().fill_max_width()).child(children),
        ),
    ))
}

fn PropRowView(
    session: SessionRef,
    ids: Vec<NodeId>,
    row: PropRow,
    playhead: Frame,
    record: bool,
    diamond_quiet: bool,
) -> View {
    let th = theme();
    let path = row.desc.path.clone();
    let mixed = row.mixed;
    let label = if mixed {
        format!("{} · Mixed", row.desc.label)
    } else {
        row.desc.label.to_string()
    };

    // Enum fields aren't Animated<T>: render a dedicated toggle row
    // instead of the generic scrub + diamond layout.
    if let PropKind::Enum2 { a_label, b_label } = &row.desc.kind
        && let Value::I64(v) = &row.value
    {
        return enum2_row(
            session,
            ids,
            path.clone(),
            row.desc.label,
            *v as usize,
            a_label,
            b_label,
        );
    }
    if let PropKind::Enum3 { labels } = &row.desc.kind
        && let Value::I64(v) = &row.value
    {
        return enum3_row(
            session,
            ids,
            path.clone(),
            row.desc.label,
            *v as usize,
            *labels,
        );
    }

    // Bool fields aren't Animated<T> either (e.g. `mask.inverted`).
    if let PropKind::Bool = &row.desc.kind
        && let Value::Bool(v) = &row.value
    {
        return bool_toggle_row(session, ids, path.clone(), row.desc.label, *v);
    }

    Row(Modifier::new()
        .min_height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        diamond_button(
            session.clone(),
            ids.clone(),
            path.clone(),
            row.diamond,
            playhead,
            diamond_quiet,
        ),
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        Box(Modifier::new().flex_grow(1.0)).child(match (&row.desc.kind, &row.value) {
            (PropKind::F64 { step, min, max }, Value::F64(v)) => scrub_f64_w(
                session, ids, path, *v, *step, *min, *max, playhead, record, 0, 64.0,
            ),
            (PropKind::Angle, Value::Angle(a)) => scrub_f64_w(
                session, ids, path, a.0, 1.0, None, None, playhead, record, 0, 64.0,
            ),
            (PropKind::Angle, Value::F64(v)) => scrub_f64_w(
                session, ids, path, *v, 1.0, None, None, playhead, record, 0, 64.0,
            ),
            (PropKind::DVec2, Value::DVec2(v)) => {
                dvec2_editor(session, ids, path, *v, playhead, record)
            }
            (PropKind::Color, Value::Color(c)) => {
                color_row(session, ids, path, *c, playhead, record)
            }
            (kind, value) => {
                #[cfg(debug_assertions)]
                log::warn!(
                    "PropRowView mismatch: {kind:?} vs {value:?} path={}",
                    path.as_str()
                );
                Text("-").size(th.typography.body_medium).color(th.error)
            }
        }),
    ))
}

/// Keyframe diamond: filled at playhead (remove on click), outline otherwise
/// (add at playhead). Always routes through `resolve_property_edit` semantics.
///
/// In Design mode the diamonds go quiet: props without keys render a spacer
/// (no affordance) and already-keyed props render at 40% opacity so authoring
/// static art doesn't look like keyframing.
fn diamond_button(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    state: DiamondState,
    playhead: Frame,
    diamond_quiet: bool,
) -> View {
    // Design mode never keyframes: inert spacer regardless of key state.
    if diamond_quiet {
        return Box(Modifier::new().width(Dp(32.0)));
    }

    // Material Symbols "Outlined" ships no filled shapes - `circle` and
    // `fiber_manual_record` both render as rings much like
    // `radio_button_unchecked` - so shape alone cannot say "keyed". `stop_circle`
    // (ring plus a filled square) is the one glyph here that reads as distinct,
    // and the playhead state is carried on top of it by colour.
    let (sym, tip) = match state {
        DiamondState::Empty => (Symbols::radio_button_unchecked, "Add keyframe"),
        DiamondState::HasKeys => (Symbols::stop_circle, "Add keyframe at playhead"),
        DiamondState::AtPlayhead => (Symbols::stop_circle, "Remove keyframe"),
    };
    let key = format!("diamond_{}", path.as_str());
    let tooltip_state = remember_with_key(key, TooltipState::new);
    let color = if state == DiamondState::AtPlayhead {
        theme().primary
    } else {
        theme().on_surface_variant
    };

    TooltipBox(
        tip,
        tooltip_state.clone(),
        Modifier::new(),
        IconButton(
            AppIcon(sym, 20.0).color(color),
            {
                let session = session.clone();
                move || {
                    let mut s = session.borrow_mut();
                    let mut cmds = Vec::new();
                    for &id in &ids {
                        if let Some(c) = cmd_toggle_key(&s.file.document, id, &path, playhead) {
                            cmds.push(c);
                        }
                    }
                    if cmds.is_empty() {
                        return;
                    }
                    s.apply_outputs(smallvec![
                        ToolOutput::BeginTransaction("Keyframe".into()),
                        ToolOutput::Commands(cmds.into()),
                        ToolOutput::CommitTransaction,
                    ]);
                }
            },
            IconButtonConfig {
                container_size: Some(DpSize::new(32.0.dp(), 32.0.dp())),
                ..Default::default()
            },
        ),
        TooltipConfig::default(),
    )
}

/// Height of the inspector's numeric fields, matching the fixed-width fields
/// (image crop, and so on) so a row never changes size when it starts editing.
/// Tall enough to be a comfortable touch target and to hold a body-medium line
/// plus the field padding.
const NUM_FIELD_HEIGHT: f32 = 36.0;

/// How many frames the click-to-type editor may ask for focus before it gives
/// up and waits for a tap. The requester's target id only exists after layout
/// and the focus tracker only flips after the paint that grants it, so the
/// first couple of frames always miss.
const NUM_EDIT_FOCUS_TRIES: u32 = 3;

#[allow(clippy::too_many_arguments)]
fn scrub_f64_w(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    value: f64,
    step: f64,
    min: Option<f64>,
    max: Option<f64>,
    playhead: Frame,
    record: bool,
    channel: usize,
    min_width: f32,
) -> View {
    let th = theme();
    let label = format!("{value:.3}");

    // Click-to-type editing: a tap on the value opens a single-line input that
    // commits on Enter and reverts on Escape. Dragging still scrubs.
    let key = format!("numedit_{}_{}", path.as_str(), channel);
    let editing: Rc<RefCell<bool>> = remember_with_key(format!("{key}_ed"), || RefCell::new(false));
    let draft: Rc<RefCell<String>> =
        remember_with_key(format!("{key}_dr"), || RefCell::new(label.clone()));
    let focus: Rc<Cell<bool>> = remember_with_key(format!("{key}_fs"), || Cell::new(false));
    let focus_tries: Rc<Cell<u32>> = remember_with_key(format!("{key}_ft"), || Cell::new(0));
    let focus_requester: Rc<FocusRequester> =
        remember_with_key(format!("{key}_fr"), FocusRequester::new);

    let commit = {
        let session = session.clone();
        let ids = ids.clone();
        let path = path.clone();
        let editing = editing.clone();
        move |text: String| {
            let parsed = text.trim().parse::<f64>().ok();
            let mut s = session.borrow_mut();
            if let Some(v) = parsed {
                let origin = current_value(&s, &ids, &path, channel);
                let new_v = apply_channel(&origin, channel, |_| {
                    let mut vv = v;
                    if let Some(lo) = min {
                        vv = vv.max(lo);
                    }
                    if let Some(hi) = max {
                        vv = vv.min(hi);
                    }
                    vv
                });
                let cmds =
                    apply_value_to_each(&s.file.document, &ids, &path, new_v, playhead, record);
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Edit property".into()),
                    ToolOutput::Commands(cmds.into()),
                    ToolOutput::CommitTransaction,
                ]);
            }
            drop(s);
            *editing.borrow_mut() = false;
            request_frame();
        }
    };

    // Idle state: the same chrome, box and width every other property field
    // wears, so opening the editor neither reveals a field that wasn't there nor
    // resizes the row. The width is definite, not intrinsic - a content-sized
    // field re-measures against the platform's text layout once focused and
    // jumps to whatever width that reports.
    let idle = Box(crate::components::field_container(
        Modifier::new()
            .width(Dp(min_width))
            .height(Dp(NUM_FIELD_HEIGHT))
            .padding_values(crate::components::field_padding())
            .cursor(repose_core::CursorIcon::EwResize)
            .on_pointer_down({
                let session = session.clone();
                let ids = ids.clone();
                let path = path.clone();
                move |pe: PointerEvent| {
                    let mut s = session.borrow_mut();
                    if ids.is_empty() {
                        return;
                    }
                    let origins = ids
                        .iter()
                        .map(|id| {
                            s.file
                                .document
                                .value_at(*id, &path, s.playback.head)
                                .unwrap_or(Value::F64(0.0))
                        })
                        .collect::<Vec<_>>();
                    s.inspector_drag = Some(InspectorDrag {
                        path: path.clone(),
                        channel,
                        ids: ids.clone(),
                        origins,
                        press_x: pe.position.x,
                        txn: false,
                    });
                }
            })
            .on_pointer_move({
                let session = session.clone();
                let path = path.clone();
                move |pe: PointerEvent| {
                    let mut s = session.borrow_mut();
                    let Some(drag) = s.inspector_drag.clone() else {
                        return;
                    };
                    if drag.path != path || drag.channel != channel {
                        return;
                    }
                    let dx = (pe.position.x - drag.press_x) as f64;
                    let mult = if pe.modifiers.shift { 0.1 } else { 1.0 };
                    let delta = dx * step * mult;
                    let mut outs = smallvec![];
                    if !drag.txn {
                        outs.push(ToolOutput::BeginTransaction("Edit property".into()));
                        if let Some(d) = s.inspector_drag.as_mut() {
                            d.txn = true;
                        }
                    }
                    let mut cmds: Vec<EditorCommand> = Vec::new();
                    for (id, origin) in drag.ids.iter().zip(drag.origins.iter()) {
                        if s.file
                            .document
                            .nodes
                            .get(*id)
                            .and_then(|n| n.prop_ref(&path))
                            .is_none()
                        {
                            continue;
                        }
                        let new_v = apply_channel(origin, channel, |o| {
                            let mut v = o + delta;
                            if let Some(lo) = min {
                                v = v.max(lo);
                            }
                            if let Some(hi) = max {
                                v = v.min(hi);
                            }
                            v
                        });
                        cmds.push(cmd_set_value(
                            &s.file.document,
                            *id,
                            &path,
                            new_v,
                            playhead,
                            record,
                        ));
                    }
                    outs.push(ToolOutput::Commands(cmds.into()));
                    s.apply_outputs(outs);
                }
            })
            .on_pointer_up({
                let session = session.clone();
                let editing = editing.clone();
                let draft = draft.clone();
                let focus_tries = focus_tries.clone();
                let label = label.clone();
                move |_pe: PointerEvent| {
                    let mut s = session.borrow_mut();
                    let was_drag = s.inspector_drag.take().map(|d| d.txn).unwrap_or(false);
                    if was_drag {
                        s.apply_outputs(smallvec![ToolOutput::CommitTransaction]);
                    }
                    drop(s);
                    // A tap (no scrub) opens the exact-value editor.
                    if !was_drag {
                        focus_tries.set(0);
                        *draft.borrow_mut() = label.clone();
                        *editing.borrow_mut() = true;
                        request_frame();
                    }
                }
            })
            .on_pointer_cancel({
                let session = session.clone();
                move |pe: PointerEvent| {
                    pe.consume();
                    let mut s = session.borrow_mut();
                    let was_txn = s.inspector_drag.take().map(|d| d.txn).unwrap_or(false);
                    if was_txn {
                        s.apply_outputs(smallvec![ToolOutput::CancelTransaction]);
                    }
                }
            })
            .on_pointer_leave({
                let session = session.clone();
                move |_pe: PointerEvent| {
                    let mut s = session.borrow_mut();
                    // Only abandon an open scrub txn; a press without movement
                    // (tap-to-edit) has `txn == false` and must not be cleared
                    // here or the following pointer-up would open the editor
                    // twice / lose the tap.
                    let is_txn = s.inspector_drag.as_ref().is_some_and(|d| d.txn);
                    if is_txn {
                        let _ = s.inspector_drag.take();
                        s.apply_outputs(smallvec![ToolOutput::CancelTransaction]);
                    }
                }
            }),
        false,
    ))
    .child(
        Text(label.clone())
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .single_line()
            // The field's own rounded clip is the border box, so an unbreakable
            // value like `-117.195` would run under the padding and get sliced by
            // the border. A bounds clip on the text node itself cuts it at the
            // content box instead.
            .modifier(Modifier::new().overflow(Overflow::Clip)),
    );

    if *editing.borrow() {
        if !focus.get() {
            let tries = focus_tries.get();
            if tries < NUM_EDIT_FOCUS_TRIES {
                focus_tries.set(tries + 1);
                focus_requester.request_focus();
            }
        }
        return Box(Modifier::new().width(Dp(min_width))).child(
            crate::components::AppTextFieldWith(
                key.clone(),
                draft.borrow().clone(),
                String::new(),
                true,
                NUM_FIELD_HEIGHT,
                crate::components::TextFieldOpts {
                    on_submit: Some(Rc::new(commit) as Rc<dyn Fn(String)>),
                    on_cancel: Some(Rc::new({
                        let editing = editing.clone();
                        move |_| {
                            *editing.borrow_mut() = false;
                            request_frame();
                        }
                    }) as Rc<dyn Fn(String)>),
                    keyboard_options: Some(KeyboardOptions {
                        keyboard_type: KeyboardType::Decimal,
                        capitalization: KeyboardCapitalization::None,
                        ime_action: ImeAction::Done,
                        auto_correct_enabled: Some(false),
                        ..KeyboardOptions::DEFAULT
                    }),
                    focus_requester: Some(focus_requester.clone()),
                    focus_tracker: Some(focus.clone()),
                },
                {
                    let draft = draft.clone();
                    move |text: String| *draft.borrow_mut() = text
                },
            ),
        );
    }

    idle
}

fn dvec2_editor(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    v: glam::DVec2,
    playhead: Frame,
    record: bool,
) -> View {
    let th = theme();
    Row(Modifier::new().gap(Dp(6.0)).align_items(AlignItems::CENTER)).child((
        Text("X")
            .size(th.typography.label_medium)
            .color(th.on_surface_variant),
        scrub_f64_w(
            session.clone(),
            ids.clone(),
            path.clone(),
            v.x,
            1.0,
            None,
            None,
            playhead,
            record,
            0,
            64.0,
        ),
        Text("Y")
            .size(th.typography.label_medium)
            .color(th.on_surface_variant),
        scrub_f64_w(
            session, ids, path, v.y, 1.0, None, None, playhead, record, 1, 64.0,
        ),
    ))
}

fn color_row(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    c: renamite_model::Color,
    playhead: Frame,
    record: bool,
) -> View {
    let th = theme();
    // The swatch is the primary affordance; RGBA channel scrubbing is tucked
    // behind a disclosure so the row reads "Color [swatch] #FFCC00 100%".
    let open: Rc<RefCell<bool>> = remember_with_key(format!("colorrow_{}", path.as_str()), || {
        RefCell::new(false)
    });
    let hex = format!(
        "#{:02X}{:02X}{:02X}",
        (c.r * 255.0) as u8,
        (c.g * 255.0) as u8,
        (c.b * 255.0) as u8
    );
    let alpha_pct = (c.a * 100.0).round() as i64;
    let pressed: Rc<Cell<glam::DVec2>> =
        remember_with_key(format!("colorrow_pressed_{}", path.as_str()), || {
            Cell::new(glam::DVec2::ZERO)
        });

    // When a single node is selected, the swatch opens the color picker.
    // Style nodes target their own color; any other Color prop (image tint,
    // etc.) targets the generic prop so the picker can write it.
    let picker_target = if ids.len() == 1 {
        match &session
            .borrow()
            .file
            .document
            .nodes
            .get(ids[0])
            .map(|n| &n.kind)
        {
            Some(NodeKind::Style(StyleKind::Fill { .. }))
            | Some(NodeKind::Style(StyleKind::Stroke { .. })) => {
                Some(PickerTarget::StyleColor { style_id: ids[0] })
            }
            Some(_) => Some(PickerTarget::Prop {
                id: ids[0],
                path: path.clone(),
            }),
            None => None,
        }
    } else {
        None
    };

    let swatch = Box(Modifier::new()
        .width(Dp(20.0))
        .height(Dp(20.0))
        .clip_rounded(Dp(4.0))
        .border(Dp(1.0), th.outline_variant, Dp(4.0))
        .background(repose_core::Color(
            (c.r * 255.0) as u8,
            (c.g * 255.0) as u8,
            (c.b * 255.0) as u8,
            (c.a * 255.0) as u8,
        ))
        .on_pointer_down({
            // The picker anchors where the press landed, not where the release
            // did, so a drag off the swatch that ends back on it still opens at
            // the point the user aimed at.
            let pressed = pressed.clone();
            move |pe: PointerEvent| pressed.set(overlay_anchor(&pe))
        })
        .on_click({
            let session = session.clone();
            let color = c;
            let picker_target = picker_target.clone();
            let pressed = pressed.clone();
            move || {
                if let Some(target) = picker_target.clone() {
                    session
                        .borrow_mut()
                        .open_color_picker(target, color, pressed.get());
                }
            }
        }));

    let is_open = *open.borrow();
    let summary = Row(Modifier::new().gap(Dp(6.0)).align_items(AlignItems::CENTER)).child((
        swatch,
        Text(hex)
            .size(th.typography.body_medium)
            .color(th.on_surface),
        Text(format!("{alpha_pct}%"))
            .size(th.typography.body_medium)
            .color(th.on_surface_variant),
        Box(Modifier::new().flex_grow(1.0)),
        Text("RGBA")
            .size(th.typography.label_medium)
            .color(if is_open {
                th.primary
            } else {
                th.on_surface_variant
            })
            .modifier(
                Modifier::new()
                    .padding_values(PaddingValues {
                        left: Dp(8.0),
                        right: Dp(8.0),
                        top: Dp(3.0),
                        bottom: Dp(3.0),
                    })
                    .background(if is_open {
                        th.secondary_container
                    } else {
                        th.surface
                    })
                    .clip_rounded(Dp(999.0))
                    .on_click({
                        let open = open.clone();
                        move || {
                            let next = !*open.borrow();
                            *open.borrow_mut() = next;
                            request_frame();
                        }
                    }),
            ),
    ));

    let mut children: Vec<View> = vec![summary];
    if is_open {
        children.push(
            Row(Modifier::new().gap(Dp(4.0)).align_items(AlignItems::CENTER)).child((
                Text("R")
                    .size(th.typography.label_medium)
                    .color(th.on_surface_variant),
                scrub_f64_w(
                    session.clone(),
                    ids.clone(),
                    path.clone(),
                    c.r,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    0,
                    44.0,
                ),
                Text("G")
                    .size(th.typography.label_medium)
                    .color(th.on_surface_variant),
                scrub_f64_w(
                    session.clone(),
                    ids.clone(),
                    path.clone(),
                    c.g,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    1,
                    44.0,
                ),
                Text("B")
                    .size(th.typography.label_medium)
                    .color(th.on_surface_variant),
                scrub_f64_w(
                    session.clone(),
                    ids.clone(),
                    path.clone(),
                    c.b,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    2,
                    44.0,
                ),
                Text("A")
                    .size(th.typography.label_medium)
                    .color(th.on_surface_variant),
                scrub_f64_w(
                    session,
                    ids,
                    path,
                    c.a,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    3,
                    44.0,
                ),
            )),
        );
    }
    Column(Modifier::new().fill_max_width()).child(children)
}

fn current_value(s: &Session, ids: &[NodeId], path: &PropPath, _ch: usize) -> Value {
    s.file
        .document
        .value_at(ids[0], path, s.playback.head)
        .unwrap_or(Value::F64(0.0))
}

fn apply_channel(origin: &Value, channel: usize, f: impl FnOnce(f64) -> f64) -> Value {
    match origin {
        Value::F64(v) => Value::F64(f(*v)),
        Value::Angle(a) => Value::Angle(Angle(f(a.0))),
        Value::DVec2(v) => {
            let mut n = *v;
            if channel == 0 {
                n.x = f(v.x);
            } else {
                n.y = f(v.y);
            }
            Value::DVec2(n)
        }
        Value::Color(c) => {
            let mut c = *c;
            match channel {
                0 => c.r = f(c.r),
                1 => c.g = f(c.g),
                2 => c.b = f(c.b),
                _ => c.a = f(c.a),
            }
            Value::Color(c)
        }
        Value::Stops(s) => {
            // Channel encodes (stop_index * 5 + component) where component
            // 0 = offset, 1..=4 = r,g,b,a.
            let mut s = s.clone();
            let stop = channel / 5;
            let comp = channel % 5;
            if let Some(st) = s.0.get_mut(stop) {
                match comp {
                    0 => st.offset = f(st.offset).clamp(0.0, 1.0),
                    1 => st.color.r = f(st.color.r).clamp(0.0, 1.0),
                    2 => st.color.g = f(st.color.g).clamp(0.0, 1.0),
                    3 => st.color.b = f(st.color.b).clamp(0.0, 1.0),
                    _ => st.color.a = f(st.color.a).clamp(0.0, 1.0),
                }
            }
            Value::Stops(s)
        }
        other => other.clone(),
    }
}

/// Row of "Add <modifier>" buttons shown when exactly one shape is selected.
/// Trim Path applies to any shape; Round Corners is gated to rect/path (the
/// corner-bearing shapes - ellipse/star/polygon have their own roundness).
fn add_modifier_row(session: SessionRef, id: NodeId) -> Option<View> {
    let shape_id = {
        let s = session.borrow();
        let doc = &s.file.document;
        match &doc.nodes.get(id)?.kind {
            NodeKind::Shape(_) => id,
            NodeKind::Group | NodeKind::Layer(_) => {
                let c = primary_content_in_group(doc, id)?;
                match doc.nodes.get(c).map(|n| &n.kind) {
                    Some(NodeKind::Shape(_)) => c,
                    _ => return None,
                }
            }
            _ => return None,
        }
    };
    let can_round = {
        let s = session.borrow();
        matches!(
            &s.file.document.nodes.get(shape_id)?.kind,
            NodeKind::Shape(ShapeKind::Rect { .. } | ShapeKind::Path(_))
        )
    };
    let id = shape_id;

    let mut buttons: Vec<View> = Vec::new();
    buttons.push(modifier_chip("Trim Path", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            if let Some(cmd) = cmd_add_trim_path_after(&s.file.document, id) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Trim Path".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));
    buttons.push(modifier_chip("Offset Path", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            if let Some(cmd) = cmd_add_offset_path_after(&s.file.document, id, 10.0) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Offset Path".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));
    if can_round {
        buttons.push(modifier_chip("Round Corners", {
            let session = session.clone();
            move || {
                let mut s = session.borrow_mut();
                if let Some(cmd) = cmd_add_round_corners_after(&s.file.document, id, 10.0) {
                    s.apply_outputs(smallvec![
                        ToolOutput::BeginTransaction("Add Round Corners".into()),
                        ToolOutput::Commands(smallvec![cmd]),
                        ToolOutput::CommitTransaction,
                    ]);
                }
            }
        }));
    }
    buttons.push(modifier_chip("Repeater", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            if let Some(cmd) = cmd_add_repeater_after(&s.file.document, id) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Repeater".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));
    buttons.push(modifier_chip("Warp", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            // The pin lands at the shape's centre, where a pin usually starts.
            let at = s
                .file
                .document
                .nodes
                .get(id)
                .map(|n| n.transform.position.base)
                .unwrap_or(glam::DVec2::ZERO);
            if let Some(cmd) = cmd_add_warp_after(&s.file.document, id, at) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Warp".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));
    buttons.push(modifier_chip("Zig Zag", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            if let Some(cmd) = cmd_add_zigzag_after(&s.file.document, id) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Zig Zag".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));
    buttons.push(modifier_chip("Pucker & Bloat", {
        let session = session.clone();
        move || {
            let mut s = session.borrow_mut();
            if let Some(cmd) = cmd_add_pucker_bloat_after(&s.file.document, id, 50.0) {
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Add Pucker & Bloat".into()),
                    ToolOutput::Commands(smallvec![cmd]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        }
    }));

    Some(crate::components::CollapsibleSection(
        "add_modifier_section",
        "Modifiers",
        vec![],
        FlowRow(
            Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(12.0),
                    top: Dp(8.0),
                    bottom: Dp(8.0),
                })
                .gap(Dp(8.0)),
            FlowRowConfig::default(),
        )
        .child(buttons),
        None,
    ))
}

fn modifier_chip(label: &'static str, on_click: impl Fn() + 'static) -> View {
    let th = theme();
    Box(Modifier::new()
        .padding_values(PaddingValues {
            left: Dp(10.0),
            right: Dp(10.0),
            top: Dp(6.0),
            bottom: Dp(6.0),
        })
        .background(th.surface_container_high)
        .clip_rounded(Dp(999.0))
        .border(Dp(1.0), th.outline_variant.with_alpha(140), Dp(999.0))
        .on_click(on_click))
    .child(
        Row(Modifier::new().gap(Dp(6.0)).align_items(AlignItems::CENTER)).child((
            AppIcon(Symbols::add, 18.0),
            Text(label).size(th.typography.label_medium),
        )),
    )
}

enum StyleAdd {
    Fill,
    Stroke,
}

enum StyleAction {
    Add(StyleAdd),
    Remove(StyleAdd),
}

fn style_action_chip(session: SessionRef, shape_id: NodeId, action: StyleAction) -> View {
    let (label, icon) = match action {
        StyleAction::Add(StyleAdd::Fill) => ("Add fill", Symbols::add),
        StyleAction::Add(StyleAdd::Stroke) => ("Add stroke", Symbols::add),
        StyleAction::Remove(StyleAdd::Fill) => ("Remove fill", Symbols::delete),
        StyleAction::Remove(StyleAdd::Stroke) => ("Remove stroke", Symbols::delete),
    };
    let th = theme();
    Box(Modifier::new()
        .padding_values(PaddingValues {
            left: Dp(10.0),
            right: Dp(10.0),
            top: Dp(6.0),
            bottom: Dp(6.0),
        })
        .background(th.surface_container_high)
        .clip_rounded(Dp(999.0))
        .border(Dp(1.0), th.outline_variant.with_alpha(140), Dp(999.0))
        .on_click({
            let session = session.clone();
            move || {
                let mut s = session.borrow_mut();
                let doc = &s.file.document;
                let (cmd, tx_label) = match action {
                    StyleAction::Add(StyleAdd::Fill) => {
                        let paint = s.current_paint.snapshot(s.playback.head);
                        (
                            renamite_behavior_common::fill::cmd_add_fill_after(
                                doc, shape_id, paint,
                            ),
                            "Add fill",
                        )
                    }
                    StyleAction::Add(StyleAdd::Stroke) => (
                        renamite_behavior_common::stroke::cmd_add_stroke_after(
                            doc,
                            shape_id,
                            s.current_paint.snapshot(s.playback.head),
                            4.0,
                        ),
                        "Add stroke",
                    ),
                    StyleAction::Remove(StyleAdd::Fill) => (
                        renamite_behavior_common::fill::cmd_remove_fill_for_shape(doc, shape_id),
                        "Remove fill",
                    ),
                    StyleAction::Remove(StyleAdd::Stroke) => (
                        renamite_behavior_common::stroke::cmd_remove_stroke_for_shape(
                            doc, shape_id,
                        ),
                        "Remove stroke",
                    ),
                };
                if let Some(cmd) = cmd {
                    s.apply_outputs(smallvec![
                        ToolOutput::BeginTransaction(tx_label.into()),
                        ToolOutput::Commands(smallvec![cmd]),
                        ToolOutput::CommitTransaction,
                    ]);
                }
            }
        }))
    .child(
        Row(Modifier::new().gap(Dp(6.0)).align_items(AlignItems::CENTER)).child((
            AppIcon(icon, 18.0),
            Text(label).size(th.typography.label_medium),
        )),
    )
}

/// Two-segment toggle for `PropKind::Enum2` (diamond-less, non-animatable).
fn enum2_row(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    label: &'static str,
    current: usize,
    a_label: &'static str,
    b_label: &'static str,
) -> View {
    let th = theme();
    Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        Box(Modifier::new().width(Dp(32.0))), // diamond spacer
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        enum2_segment(
            session.clone(),
            ids.clone(),
            path.clone(),
            current,
            0,
            a_label,
        ),
        enum2_segment(session, ids, path, current, 1, b_label),
    ))
}

fn enum3_row(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    label: &'static str,
    current: usize,
    labels: [&'static str; 3],
) -> View {
    let th = theme();
    Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        Box(Modifier::new().width(Dp(32.0))), // diamond spacer
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        enum3_segment(
            session.clone(),
            ids.clone(),
            path.clone(),
            current,
            0,
            labels[0],
        ),
        enum3_segment(
            session.clone(),
            ids.clone(),
            path.clone(),
            current,
            1,
            labels[1],
        ),
        enum3_segment(session, ids, path, current, 2, labels[2]),
    ))
}

fn bool_toggle_row(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    label: &'static str,
    value: bool,
) -> View {
    let th = theme();
    Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        Box(Modifier::new().width(Dp(32.0))), // diamond spacer
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        bool_toggle_segment(
            session.clone(),
            ids.clone(),
            path.clone(),
            value,
            false,
            label,
        ),
        bool_toggle_segment(session, ids, path, value, true, label),
    ))
}

fn bool_toggle_segment(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    current: bool,
    value: bool,
    row_label: &'static str,
) -> View {
    let th = theme();
    let active = current == value;
    // Use specific labels for known bools
    let label = match path.as_str() {
        "mask.inverted" => {
            if value {
                "Inverted"
            } else {
                "Normal"
            }
        }
        "zigzag.smooth" => {
            if value {
                "Smooth"
            } else {
                "Corner"
            }
        }
        _ => {
            if value {
                "On"
            } else {
                "Off"
            }
        }
    };
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .clip_rounded(Dp(6.0))
                .on_click({
                    let session = session.clone();
                    let ids = ids.clone();
                    let path = path.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        let cmds: Vec<_> = ids
                            .iter()
                            .copied()
                            .filter_map(|id| {
                                renamite_behavior_common::inspect::cmd_set_discrete(
                                    &s.file.document,
                                    id,
                                    &path,
                                    if value { 1 } else { 0 },
                                )
                            })
                            .collect();
                        if cmds.is_empty() {
                            return;
                        }
                        let tx = format!("Toggle {row_label}");
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction(tx),
                            ToolOutput::Commands(cmds.into()),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
        )
}

fn enum2_segment(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    current: usize,
    index: usize,
    label: &'static str,
) -> View {
    let th = theme();
    let active = current == index;
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .clip_rounded(Dp(6.0))
                .on_click({
                    let session = session.clone();
                    let ids = ids.clone();
                    let path = path.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        let cmds: Vec<EditorCommand> = ids
                            .iter()
                            .copied()
                            .filter_map(|id| {
                                renamite_behavior_common::inspect::cmd_set_discrete(
                                    &s.file.document,
                                    id,
                                    &path,
                                    index as i64,
                                )
                            })
                            .collect();
                        if cmds.is_empty() {
                            return;
                        }
                        let tx = format!("Set {}", path.as_str());
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction(tx),
                            ToolOutput::Commands(cmds.into()),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
        )
}

fn enum3_segment(
    session: SessionRef,
    ids: Vec<NodeId>,
    path: PropPath,
    current: usize,
    index: usize,
    label: &'static str,
) -> View {
    let th = theme();
    let active = current == index;
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .clip_rounded(Dp(6.0))
                .on_click({
                    let session = session.clone();
                    let ids = ids.clone();
                    let path = path.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        let cmds: Vec<EditorCommand> = ids
                            .iter()
                            .copied()
                            .filter_map(|id| {
                                renamite_behavior_common::inspect::cmd_set_discrete(
                                    &s.file.document,
                                    id,
                                    &path,
                                    index as i64,
                                )
                            })
                            .collect();
                        if cmds.is_empty() {
                            return;
                        }
                        let tx = format!("Set {}", path.as_str());
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction(tx),
                            ToolOutput::Commands(cmds.into()),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
        )
}

fn text_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (text_id, content, font, fonts) = {
        let session = session.borrow();
        let doc = &session.file.document;
        match &doc.nodes.get(id)?.kind {
            NodeKind::Text(t) => (id, t.text.clone(), t.font.clone(), doc.font_families()),
            // The text tool wraps Text + Fill in a group, and the session
            // auto-selects the group it created; editing a group that holds
            // exactly one Text child edits that text.
            NodeKind::Group => {
                let children = doc.nodes.get(id)?.children.clone();
                let mut text_ids = children.into_iter().filter(|cid| {
                    matches!(
                        doc.nodes.get(*cid).map(|n| &n.kind),
                        Some(NodeKind::Text(_))
                    )
                });
                let text_id = text_ids.next()?;
                if text_ids.next().is_some() {
                    return None;
                }
                let NodeKind::Text(t) = &doc.nodes.get(text_id)?.kind else {
                    return None;
                };
                (text_id, t.text.clone(), t.font.clone(), doc.font_families())
            }
            _ => return None,
        }
    };
    let th = theme();

    // Font-family chips: "Default" (None) plus every embedded project font.
    let mut chips: Vec<View> = vec![font_chip(
        session.clone(),
        text_id,
        "Default".to_string(),
        None,
        font.is_none(),
    )];
    for family in fonts {
        let active = font.as_deref() == Some(family.as_str());
        chips.push(font_chip(
            session.clone(),
            text_id,
            family.clone(),
            Some(family),
            active,
        ));
    }

    // Size / Align rows are folded into the Text section so the generic
    // `props_for_selection` "Text" section can be skipped.
    let (size_align_rows, playhead, record, diamond_quiet) = {
        let s = session.borrow();
        let ph = Frame(s.playback.head.round() as i64);
        let quiet = s.mode == EditorMode::Design;
        let rec = s.record_for_writes();
        let rows = props_for_node(&s.file.document, text_id, ph)
            .into_iter()
            .filter(|r| r.desc.section == "Text")
            .collect::<Vec<_>>();
        (rows, ph, rec, quiet)
    };

    Some(crate::components::CollapsibleSection(
        "text_section",
        "Text",
        vec![],
        Column(Modifier::new().fill_max_width()).child((
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(4.0),
                }))
            .child(crate::components::AppTextField(
                format!("text_content_{text_id:?}"),
                content,
                "Text content",
                false,
                96.0,
                {
                    let session = session.clone();
                    move |text: String| {
                        let mut s = session.borrow_mut();
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Edit text".into()),
                            ToolOutput::Commands(smallvec![EditorCommand::SetTextContent {
                                id: text_id,
                                text
                            }]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                },
            )),
            Text("Font")
                .size(th.typography.body_medium)
                .color(th.on_surface)
                .modifier(Modifier::new().padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(8.0),
                    bottom: Dp(4.0),
                })),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(6.0)))
            .child(chips),
            Column(Modifier::new().fill_max_width()).child(
                size_align_rows
                    .iter()
                    .map(|prop| {
                        PropRowView(
                            session.clone(),
                            vec![text_id],
                            prop.clone(),
                            playhead,
                            record,
                            diamond_quiet,
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
        )),
        section_drag(session.clone(), "text", "Text"),
    ))
}

fn primary_content_in_group(doc: &renamite_model::Document, id: NodeId) -> Option<NodeId> {
    let node = doc.nodes.get(id)?;
    if !matches!(node.kind, NodeKind::Group | NodeKind::Layer(_)) {
        return None;
    }
    let mut content = node.children.iter().copied().filter(|&cid| {
        matches!(
            doc.nodes.get(cid).map(|n| &n.kind),
            Some(NodeKind::Shape(_) | NodeKind::Text(_) | NodeKind::Image(_))
        )
    });
    let first = content.next()?;
    if content.next().is_some() {
        return None;
    }
    Some(first)
}

fn effective_inspect_id(doc: &renamite_model::Document, id: NodeId) -> NodeId {
    primary_content_in_group(doc, id).unwrap_or(id)
}

fn align_section(session: SessionRef, selection_len: usize) -> View {
    use renamite_behavior_common::align::{AlignAnchor, AlignOp};
    use renamite_behavior_common::context_menu::MenuAction;
    fn chip(label: &'static str, on_click: impl Fn() + 'static) -> View {
        let th = theme();
        Box(Modifier::new()
            .padding_values(PaddingValues {
                left: Dp(10.0),
                right: Dp(10.0),
                top: Dp(6.0),
                bottom: Dp(6.0),
            })
            .background(th.surface_container_high)
            .clip_rounded(Dp(999.0))
            .border(Dp(1.0), th.outline_variant.with_alpha(140), Dp(999.0))
            .on_click(on_click))
        .child(Text(label).size(th.typography.label_medium))
    }
    let mut rows: Vec<View> = Vec::new();
    let multi = selection_len > 1;
    if multi {
        let mut selection_chips: Vec<View> = vec![
            chip("Left", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Left, AlignAnchor::Selection)
                }
            }),
            chip("H Center", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::HCenter, AlignAnchor::Selection)
                }
            }),
            chip("Right", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Right, AlignAnchor::Selection)
                }
            }),
            chip("Top", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Top, AlignAnchor::Selection)
                }
            }),
            chip("V Center", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::VCenter, AlignAnchor::Selection)
                }
            }),
            chip("Bottom", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Bottom, AlignAnchor::Selection)
                }
            }),
        ];
        if selection_len > 2 {
            selection_chips.push(chip("Distribute H", {
                let session = session.clone();
                move || session.borrow_mut().distribute_selection(true)
            }));
            selection_chips.push(chip("Distribute V", {
                let session = session.clone();
                move || session.borrow_mut().distribute_selection(false)
            }));
        }
        rows.push(align_row("Selection", selection_chips));
    }
    rows.push(align_row(
        "Page",
        vec![
            chip("Left", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Left, AlignAnchor::Page)
                }
            }),
            chip("Center", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::HCenter, AlignAnchor::Page)
                }
            }),
            chip("Right", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Right, AlignAnchor::Page)
                }
            }),
            chip("Top", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Top, AlignAnchor::Page)
                }
            }),
            chip("Middle", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::VCenter, AlignAnchor::Page)
                }
            }),
            chip("Bottom", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Bottom, AlignAnchor::Page)
                }
            }),
            chip("Center page", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .align_selection(AlignOp::Center, AlignAnchor::Page)
                }
            }),
        ],
    ));
    rows.push(align_row(
        "Arrange",
        vec![
            chip("Front", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .run_menu_action(MenuAction::BringToFront)
                }
            }),
            chip("Forward", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .run_menu_action(MenuAction::BringForward)
                }
            }),
            chip("Backward", {
                let session = session.clone();
                move || {
                    session
                        .borrow_mut()
                        .run_menu_action(MenuAction::SendBackward)
                }
            }),
            chip("Back", {
                let session = session.clone();
                move || session.borrow_mut().run_menu_action(MenuAction::SendToBack)
            }),
            chip("Flip H", {
                let session = session.clone();
                move || session.borrow_mut().flip_selection(true)
            }),
            chip("Flip V", {
                let session = session.clone();
                move || session.borrow_mut().flip_selection(false)
            }),
        ],
    ));
    crate::components::CollapsibleSection(
        "align_section",
        "Align & Arrange",
        vec![],
        Column(Modifier::new().fill_max_width()).child(rows),
        None,
    )
}

fn align_row(label: &'static str, chips: Vec<View>) -> View {
    let th = theme();
    Row(Modifier::new()
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(4.0),
            bottom: Dp(4.0),
        })
        .gap(Dp(8.0))
        .align_items(AlignItems::CENTER))
    .child((
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface_variant)
            .modifier(Modifier::new().width(Dp(96.0))),
        FlowRow(
            Modifier::new().flex_grow(1.0).gap(Dp(8.0)),
            FlowRowConfig::default(),
        )
        .child(chips),
    ))
}

fn canvas_section(session: SessionRef) -> View {
    use crate::session::GuideAxis;
    let (show_grid, show_guides, snapping, snap_grid, snap_guides, snap_objects, spacing, guides) = {
        let s = session.borrow();
        (
            s.viewport.show_grid,
            s.viewport.show_guides,
            s.viewport.snapping_enabled,
            s.viewport.snap_to_grid,
            s.viewport.snap_to_guides,
            s.viewport.snap_to_objects,
            s.viewport.grid_spacing,
            s.viewport.guides.clone(),
        )
    };
    let mut rows: Vec<View> = Vec::new();
    rows.push(align_row(
        "Canvas",
        vec![
            align_chip(
                session.clone(),
                if show_grid { "Grid on" } else { "Grid off" },
                move |s| {
                    s.viewport.show_grid = !s.viewport.show_grid;
                    s.repaint();
                },
            ),
            align_chip(
                session.clone(),
                if show_guides {
                    "Guides on"
                } else {
                    "Guides off"
                },
                move |s| {
                    s.viewport.show_guides = !s.viewport.show_guides;
                    s.repaint();
                },
            ),
            align_chip(
                session.clone(),
                if snapping { "Snap on" } else { "Snap off" },
                move |s| {
                    s.viewport.snapping_enabled = !s.viewport.snapping_enabled;
                    s.repaint();
                },
            ),
        ],
    ));
    rows.push(align_row(
        "Snap",
        vec![
            align_chip(
                session.clone(),
                if snap_grid { "Grid on" } else { "Grid off" },
                move |s| {
                    s.viewport.snap_to_grid = !s.viewport.snap_to_grid;
                    s.repaint();
                },
            ),
            align_chip(
                session.clone(),
                if snap_guides {
                    "Guides on"
                } else {
                    "Guides off"
                },
                move |s| {
                    s.viewport.snap_to_guides = !s.viewport.snap_to_guides;
                    s.repaint();
                },
            ),
            align_chip(
                session.clone(),
                if snap_objects {
                    "Objects on"
                } else {
                    "Objects off"
                },
                move |s| {
                    s.viewport.snap_to_objects = !s.viewport.snap_to_objects;
                    s.repaint();
                },
            ),
        ],
    ));
    rows.push(align_row(
        "Grid",
        vec![
            Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                String::from("grid_spacing"),
                format!("{}", spacing.x.round() as i64),
                String::from("px"),
                true,
                32.0,
                {
                    let session = session.clone();
                    move |text: String| {
                        if let Ok(v) = text.trim().parse::<f64>() {
                            let mut s = session.borrow_mut();
                            let y = s.viewport.grid_spacing.y;
                            s.viewport.set_grid_spacing(glam::DVec2::new(v, y));
                        }
                    }
                },
            )),
            align_chip(session.clone(), "Clear guides", move |s| {
                s.viewport.clear_guides();
            }),
        ],
    ));
    if !guides.is_empty() {
        let guide_rows: Vec<View> = guides
            .iter()
            .enumerate()
            .take(8)
            .map(|(i, g)| {
                let label = match g.axis {
                    GuideAxis::Horizontal => format!("H {i}: {:.1}", g.position),
                    GuideAxis::Vertical => format!("V {i}: {:.1}", g.position),
                };
                guide_chip(session.clone(), label, i)
            })
            .collect();
        rows.push(align_row("Guides", guide_rows));
    }
    crate::components::CollapsibleSection(
        "canvas_section",
        "Canvas & Guides",
        vec![],
        Column(Modifier::new().fill_max_width()).child(rows),
        None,
    )
}

fn guide_chip(session: SessionRef, label: String, index: usize) -> View {
    let th = theme();
    let label: &'static str = Box::leak(label.into_boxed_str());
    Box(Modifier::new()
        .padding_values(PaddingValues {
            left: Dp(10.0),
            right: Dp(10.0),
            top: Dp(6.0),
            bottom: Dp(6.0),
        })
        .background(th.surface_container_high)
        .clip_rounded(Dp(999.0))
        .border(Dp(1.0), th.outline_variant.with_alpha(140), Dp(999.0))
        .on_click(move || {
            let mut s = session.borrow_mut();
            if index < s.viewport.guides.len() {
                s.viewport.guides.remove(index);
                s.repaint();
            }
        }))
    .child(Text(label).size(th.typography.label_medium))
}

fn align_chip(
    session: SessionRef,
    label: &'static str,
    on_click: impl Fn(&mut crate::session::Session) + 'static,
) -> View {
    let th = theme();
    Box(Modifier::new()
        .padding_values(PaddingValues {
            left: Dp(10.0),
            right: Dp(10.0),
            top: Dp(6.0),
            bottom: Dp(6.0),
        })
        .background(th.surface_container_high)
        .clip_rounded(Dp(999.0))
        .border(Dp(1.0), th.outline_variant.with_alpha(140), Dp(999.0))
        .on_click(move || {
            on_click(&mut session.borrow_mut());
        }))
    .child(Text(label).size(th.typography.label_medium))
}

fn identity_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (name, kind_label, visible, locked) = {
        let s = session.borrow();
        let n = s.file.document.nodes.get(id)?;
        (n.name.clone(), kind_label(&n.kind), n.visible, n.locked)
    };
    let th = theme();
    Some(crate::components::CollapsibleSection(
        format!("identity_{id:?}"),
        kind_label,
        vec![
            visibility_toggle(session.clone(), id, visible),
            lock_toggle(session.clone(), id, locked),
        ],
        Column(Modifier::new().fill_max_width()).child(
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(6.0),
                    bottom: Dp(6.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Name")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(176.0))).child(crate::components::AppTextField(
                    format!("node_name_{id:?}"),
                    name,
                    "Name",
                    false,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            let name = text.trim().to_string();
                            if name.is_empty() {
                                return;
                            }
                            let mut s = session.borrow_mut();
                            if s.file
                                .document
                                .nodes
                                .get(id)
                                .map(|n| n.locked)
                                .unwrap_or(true)
                            {
                                return;
                            }
                            s.apply_outputs(smallvec![
                                ToolOutput::BeginTransaction("Rename".into()),
                                ToolOutput::Commands(smallvec![EditorCommand::SetNodeName {
                                    id,
                                    name,
                                }]),
                                ToolOutput::CommitTransaction,
                            ]);
                        }
                    },
                )),
            )),
        ),
        None,
    ))
}

fn kind_label(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Group => "Group",
        NodeKind::Layer(_) => "Layer",
        NodeKind::Shape(_) => "Shape",
        NodeKind::Style(_) => "Style",
        NodeKind::Modifier(_) => "Modifier",
        NodeKind::Text(_) => "Text",
        NodeKind::Image(_) => "Image",
        NodeKind::Precomp { .. } => "Precomp",
        NodeKind::Use { .. } => "Use",
        NodeKind::Mask(_) => "Mask",
    }
}

fn visibility_toggle(session: SessionRef, id: NodeId, visible: bool) -> View {
    CompactIconAction(
        if visible {
            Symbols::visibility
        } else {
            Symbols::visibility_off
        },
        "Toggle visibility",
        {
            let session = session.clone();
            move || {
                let mut s = session.borrow_mut();
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Toggle visibility".into()),
                    ToolOutput::Commands(smallvec![
                        renamite_behavior_common::layers::cmd_toggle_visible(id, visible)
                    ]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        },
    )
}

fn lock_toggle(session: SessionRef, id: NodeId, locked: bool) -> View {
    CompactIconAction(
        if locked {
            Symbols::lock
        } else {
            Symbols::lock_open
        },
        "Toggle lock",
        {
            let session = session.clone();
            move || {
                let mut s = session.borrow_mut();
                s.apply_outputs(smallvec![
                    ToolOutput::BeginTransaction("Toggle lock".into()),
                    ToolOutput::Commands(smallvec![
                        renamite_behavior_common::layers::cmd_toggle_locked(id, locked)
                    ]),
                    ToolOutput::CommitTransaction,
                ]);
            }
        },
    )
}

fn normalize_image_crop(mut c: glam::DVec4) -> glam::DVec4 {
    c.z = c.z.clamp(0.05, 1.0);
    c.w = c.w.clamp(0.05, 1.0);
    c.x = c.x.clamp(0.0, 1.0 - c.z);
    c.y = c.y.clamp(0.0, 1.0 - c.w);
    c
}

/// One selectable font-family chip in the text properties section.
fn image_meta_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (name, width, height, mime) = {
        let session = session.borrow();
        let doc = &session.file.document;
        let NodeKind::Image(img) = &doc.nodes.get(id)?.kind else {
            return None;
        };
        let image = doc.image_asset(img.asset())?;
        (
            image.name.clone(),
            image.width,
            image.height,
            image.mime.clone(),
        )
    };

    let crop = {
        let s = session.borrow();
        let doc = &s.file.document;
        let NodeKind::Image(img) = &doc.nodes.get(id)?.kind else {
            return None;
        };
        img.crop()
    };

    let th = theme();
    let mut children: Vec<View> = Vec::new();

    for (label, value) in [
        ("Name", name),
        ("Dimensions", format!("{width}x{height} px")),
        ("Type", mime),
    ] {
        children.push(
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(12.0),
                    top: Dp(2.0),
                    bottom: Dp(2.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text(label)
                    .size(th.typography.label_small)
                    .color(th.on_surface_variant),
                Text(value)
                    .size(th.typography.body_small)
                    .color(th.on_surface),
            )),
        );
    }

    children.push(
        Column(Modifier::new().fill_max_width()).child((
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(6.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(6.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Crop")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(48.0))),
                Text("X")
                    .size(th.typography.label_small)
                    .color(th.on_surface_variant),
                Box(Modifier::new().width(Dp(56.0))).child(crate::components::AppTextField(
                    format!("img_crop_x_{id:?}"),
                    format!("{:.3}", crop.x),
                    "X",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                let Some(NodeKind::Image(img)) =
                                    s.file.document.nodes.get(id).map(|n| &n.kind)
                                else {
                                    return;
                                };
                                let mut new_crop = img.crop();
                                new_crop.x = v;
                                let new_crop = normalize_image_crop(new_crop);
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set image crop".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetImageCrop {
                                        id,
                                        crop: new_crop
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
                Text("Y")
                    .size(th.typography.label_small)
                    .color(th.on_surface_variant),
                Box(Modifier::new().width(Dp(56.0))).child(crate::components::AppTextField(
                    format!("img_crop_y_{id:?}"),
                    format!("{:.3}", crop.y),
                    "Y",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                let Some(NodeKind::Image(img)) =
                                    s.file.document.nodes.get(id).map(|n| &n.kind)
                                else {
                                    return;
                                };
                                let mut new_crop = img.crop();
                                new_crop.y = v;
                                let new_crop = normalize_image_crop(new_crop);
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set image crop".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetImageCrop {
                                        id,
                                        crop: new_crop
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(6.0))
                .align_items(AlignItems::CENTER))
            .child((
                Box(Modifier::new().width(Dp(48.0))),
                Text("W")
                    .size(th.typography.label_small)
                    .color(th.on_surface_variant),
                Box(Modifier::new().width(Dp(56.0))).child(crate::components::AppTextField(
                    format!("img_crop_w_{id:?}"),
                    format!("{:.3}", crop.z),
                    "W",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                let Some(NodeKind::Image(img)) =
                                    s.file.document.nodes.get(id).map(|n| &n.kind)
                                else {
                                    return;
                                };
                                let mut new_crop = img.crop();
                                new_crop.z = v;
                                let new_crop = normalize_image_crop(new_crop);
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set image crop".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetImageCrop {
                                        id,
                                        crop: new_crop
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
                Text("H")
                    .size(th.typography.label_small)
                    .color(th.on_surface_variant),
                Box(Modifier::new().width(Dp(56.0))).child(crate::components::AppTextField(
                    format!("img_crop_h_{id:?}"),
                    format!("{:.3}", crop.w),
                    "H",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                let Some(NodeKind::Image(img)) =
                                    s.file.document.nodes.get(id).map(|n| &n.kind)
                                else {
                                    return;
                                };
                                let mut new_crop = img.crop();
                                new_crop.w = v;
                                let new_crop = normalize_image_crop(new_crop);
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set image crop".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetImageCrop {
                                        id,
                                        crop: new_crop
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
        )),
    );

    Some(crate::components::CollapsibleSection(
        "image_meta_section",
        "Image Info",
        vec![],
        Column(Modifier::new().fill_max_width()).child(children),
        section_drag(session.clone(), "image", "Image Info"),
    ))
}

fn insert_gradient_stop(stops: &mut GradientStops) {
    if stops.0.is_empty() {
        stops.0.push(GradientStop {
            offset: 0.0,
            color: Color::BLACK,
        });
        stops.0.push(GradientStop {
            offset: 1.0,
            color: Color::WHITE,
        });
        return;
    }
    let mut order: Vec<usize> = (0..stops.0.len()).collect();
    order.sort_by(|&a, &b| {
        stops.0[a]
            .offset
            .partial_cmp(&stops.0[b].offset)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut best_i = 0usize;
    let mut best_gap = -1.0f64;
    for w in order.windows(2) {
        let a = stops.0[w[0]].offset;
        let b = stops.0[w[1]].offset;
        let gap = b - a;
        if gap > best_gap {
            best_gap = gap;
            best_i = w[0];
        }
    }
    let (i0, i1) = if order.len() < 2 {
        (order[0], order[0])
    } else {
        let idx = order.iter().position(|&i| i == best_i).unwrap();
        (order[idx], order[idx + 1])
    };
    let a = &stops.0[i0];
    let b = &stops.0[i1];
    let t = 0.5;
    let color = Color {
        r: a.color.r + (b.color.r - a.color.r) * t,
        g: a.color.g + (b.color.g - a.color.g) * t,
        b: a.color.b + (b.color.b - a.color.b) * t,
        a: a.color.a + (b.color.a - a.color.a) * t,
    };
    let offset = if order.len() < 2 {
        0.5
    } else {
        a.offset + (b.offset - a.offset) * t
    };
    stops.0.push(GradientStop { offset, color });
    stops.0.sort_by(|x, y| {
        x.offset
            .partial_cmp(&y.offset)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn layer_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (in_f, out_f, stretch, blend_idx) = {
        let s = session.borrow();
        let NodeKind::Layer(lp) = &s.file.document.nodes.get(id)?.kind else {
            return None;
        };
        (
            lp.in_frame.0,
            lp.out_frame.0,
            lp.time_stretch,
            renamite_behavior_common::inspect::blend_to_index(lp.blend),
        )
    };
    let th = theme();
    Some(crate::components::CollapsibleSection(
        format!("layer_props_{id:?}"),
        "Layer",
        vec![],
        Column(Modifier::new().fill_max_width()).child((
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(6.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("In")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                    format!("layer_in_{id:?}"),
                    in_f.to_string(),
                    "In",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<i64>() {
                                let mut s = session.borrow_mut();
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set layer in".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetLayerProps {
                                        id,
                                        in_frame: Some(Frame(v.min(out_f.saturating_sub(1)))),
                                        out_frame: None,
                                        time_stretch: None,
                                        blend: None,
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Out")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                    format!("layer_out_{id:?}"),
                    out_f.to_string(),
                    "Out",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<i64>() {
                                let mut s = session.borrow_mut();
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set layer out".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetLayerProps {
                                        id,
                                        in_frame: None,
                                        out_frame: Some(Frame(v.max(in_f.saturating_add(1)))),
                                        time_stretch: None,
                                        blend: None,
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Time stretch")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                    format!("layer_stretch_{id:?}"),
                    stretch.to_string(),
                    "stretch",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set layer stretch".into()),
                                    ToolOutput::Commands(smallvec![EditorCommand::SetLayerProps {
                                        id,
                                        in_frame: None,
                                        out_frame: None,
                                        time_stretch: Some(v.max(1e-6)),
                                        blend: None,
                                    }]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            FlowRow(
                Modifier::new()
                    .fill_max_width()
                    .padding_values(PaddingValues {
                        left: Dp(12.0),
                        right: Dp(8.0),
                        top: Dp(4.0),
                        bottom: Dp(8.0),
                    })
                    .gap(Dp(6.0)),
                FlowRowConfig::default(),
            )
            .child({
                let mut chips: Vec<View> =
                    Vec::with_capacity(renamite_behavior_common::inspect::BLEND_MODES.len() + 1);
                chips.push(
                    Text("Blend")
                        .size(th.typography.body_medium)
                        .color(th.on_surface)
                        .modifier(Modifier::new().width(Dp(96.0))),
                );
                for (idx, (_, label)) in renamite_behavior_common::inspect::BLEND_MODES
                    .iter()
                    .enumerate()
                {
                    chips.push(blend_segment(session.clone(), id, blend_idx, idx, label));
                }
                chips
            }),
        )),
        None,
    ))
}

fn blend_segment(
    session: SessionRef,
    id: NodeId,
    current: usize,
    index: usize,
    label: &'static str,
) -> View {
    let th = theme();
    let active = current == index;
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .on_click(move || {
                    if index == current {
                        return;
                    }
                    let blend = renamite_behavior_common::inspect::blend_from_index(index as i64);
                    let mut s = session.borrow_mut();
                    s.apply_outputs(smallvec![
                        ToolOutput::BeginTransaction("Set blend".into()),
                        ToolOutput::Commands(smallvec![EditorCommand::SetLayerProps {
                            id,
                            in_frame: None,
                            out_frame: None,
                            time_stretch: None,
                            blend: Some(blend),
                        }]),
                        ToolOutput::CommitTransaction,
                    ]);
                }),
        )
}

fn precomp_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (offset, stretch, current_comp, comps) = {
        let s = session.borrow();
        let doc = &s.file.document;
        let NodeKind::Precomp { comp, time_map } = &doc.nodes.get(id)?.kind else {
            return None;
        };
        // Filter out ones that would create a cycle if selected.
        let host = find_host_comp(doc, id);
        let comps: Vec<(renamite_model::CompId, String)> = doc
            .compositions
            .iter()
            .filter(|(cid, _)| {
                if let Some(h) = host {
                    if *cid == h {
                        return false;
                    }
                    if is_comp_reachable(doc, *cid, h) {
                        return false;
                    }
                }
                true
            })
            .map(|(cid, comp)| (cid, comp.name.clone()))
            .collect();
        (time_map.offset.0, time_map.stretch, *comp, comps)
    };
    let th = theme();
    Some(crate::components::CollapsibleSection(
        format!("precomp_props_{id:?}"),
        "Precomp",
        vec![],
        Column(Modifier::new().fill_max_width()).child((
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(6.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Time offset")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                    format!("precomp_off_{id:?}"),
                    offset.to_string(),
                    "offset",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<i64>() {
                                let mut s = session.borrow_mut();
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set precomp offset".into()),
                                    ToolOutput::Commands(smallvec![
                                        EditorCommand::SetPrecompTimeMap {
                                            id,
                                            offset: Some(Frame(v)),
                                            stretch: None,
                                        }
                                    ]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(8.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Time stretch")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Box(Modifier::new().width(Dp(84.0))).child(crate::components::AppTextField(
                    format!("precomp_st_{id:?}"),
                    stretch.to_string(),
                    "stretch",
                    true,
                    32.0,
                    {
                        let session = session.clone();
                        move |text: String| {
                            if let Ok(v) = text.trim().parse::<f64>() {
                                let mut s = session.borrow_mut();
                                s.apply_outputs(smallvec![
                                    ToolOutput::BeginTransaction("Set precomp stretch".into()),
                                    ToolOutput::Commands(smallvec![
                                        EditorCommand::SetPrecompTimeMap {
                                            id,
                                            offset: None,
                                            stretch: Some(v.max(1e-6)),
                                        }
                                    ]),
                                    ToolOutput::CommitTransaction,
                                ]);
                            }
                        }
                    },
                )),
            )),
            FlowRow(
                Modifier::new()
                    .fill_max_width()
                    .padding_values(PaddingValues {
                        left: Dp(12.0),
                        right: Dp(8.0),
                        top: Dp(4.0),
                        bottom: Dp(8.0),
                    })
                    .gap(Dp(6.0)),
                FlowRowConfig::default(),
            )
            .child({
                let mut chips: Vec<View> = Vec::new();
                chips.push(
                    Text("Source")
                        .size(th.typography.body_medium)
                        .color(th.on_surface)
                        .modifier(Modifier::new().width(Dp(96.0))),
                );
                for (cid, name) in comps {
                    let active = cid == current_comp;
                    chips.push(precomp_comp_chip(
                        session.clone(),
                        id,
                        name.clone(),
                        cid,
                        active,
                    ));
                }
                chips
            }),
        )),
        None,
    ))
}

fn use_section(session: SessionRef, id: NodeId) -> Option<View> {
    let (target, target_name) = {
        let s = session.borrow();
        let doc = &s.file.document;
        let NodeKind::Use { target } = &doc.nodes.get(id)?.kind else {
            return None;
        };
        let name = doc
            .nodes
            .get(*target)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "(missing)".into());
        (*target, name)
    };
    let th = theme();
    Some(crate::components::CollapsibleSection(
        format!("use_props_{id:?}"),
        "Clone link",
        vec![],
        Column(Modifier::new().fill_max_width()).child((
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(6.0),
                    bottom: Dp(4.0),
                })
                .gap(Dp(8.0))
                .align_items(AlignItems::CENTER))
            .child((
                Text("Source")
                    .size(th.typography.body_medium)
                    .color(th.on_surface)
                    .modifier(Modifier::new().width(Dp(96.0))),
                Text(target_name)
                    .size(th.typography.body_medium)
                    .color(th.on_surface_variant)
                    .modifier(Modifier::new().flex_grow(1.0)),
            )),
            Row(Modifier::new()
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(8.0),
                })
                .gap(Dp(8.0)))
            .child((
                Box(Modifier::new().width(Dp(96.0))),
                if session.borrow().show_hints() {
                    Text("Select source")
                        .size(th.typography.label_medium)
                        .color(th.primary)
                        .modifier(Modifier::new().on_click({
                            let session = session.clone();
                            move || {
                                let mut s = session.borrow_mut();
                                s.selection.nodes = vec![target];
                                s.ensure_selection_visible();
                                s.repaint();
                            }
                        }))
                } else {
                    Box(Modifier::new())
                },
                Text("Unlink (bake copy)")
                    .size(th.typography.label_medium)
                    .color(th.primary)
                    .modifier(Modifier::new().on_click({
                        let session = session.clone();
                        move || {
                            session.borrow_mut().unlink_use_node(id);
                        }
                    })),
            )),
        )),
        None,
    ))
}

fn precomp_comp_chip(
    session: SessionRef,
    node_id: NodeId,
    label: String,
    comp: renamite_model::CompId,
    active: bool,
) -> View {
    let th = theme();
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .on_click({
                    let session = session.clone();
                    move || {
                        if active {
                            return;
                        }
                        let mut s = session.borrow_mut();
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Set precomp source".into()),
                            ToolOutput::Commands(smallvec![EditorCommand::SetPrecompComp {
                                id: node_id,
                                comp,
                            }]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
        )
}

fn font_chip(
    session: SessionRef,
    text_id: NodeId,
    label: String,
    family: Option<String>,
    active: bool,
) -> View {
    let th = theme();
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .on_click({
                    let session = session.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Change font".into()),
                            ToolOutput::Commands(smallvec![EditorCommand::SetTextFont {
                                id: text_id,
                                font: family.clone(),
                            }]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
        )
}

fn find_host_comp(
    doc: &renamite_model::Document,
    mut node: NodeId,
) -> Option<renamite_model::CompId> {
    loop {
        if let Some((parent, _)) = doc.locate(node) {
            match parent {
                renamite_model::Parent::Comp(c) => return Some(c),
                renamite_model::Parent::Node(p) => node = p,
            }
        } else {
            for (cid, comp) in &doc.compositions {
                if comp.children.contains(&node) {
                    return Some(cid);
                }
            }
            return None;
        }
    }
}

fn is_comp_reachable(
    doc: &renamite_model::Document,
    from: renamite_model::CompId,
    target: renamite_model::CompId,
) -> bool {
    use std::collections::HashSet;
    let mut stack = vec![from];
    let mut visited = HashSet::new();
    while let Some(cur) = stack.pop() {
        if cur == target {
            return true;
        }
        if !visited.insert(cur) {
            continue;
        }
        if let Some(comp) = doc.compositions.get(cur) {
            for &child in &comp.children {
                if let Some(node) = doc.nodes.get(child) {
                    if let renamite_model::NodeKind::Precomp {
                        comp: child_comp, ..
                    } = &node.kind
                    {
                        stack.push(*child_comp);
                    }
                    let mut inner = vec![child];
                    while let Some(nid) = inner.pop() {
                        if let Some(n) = doc.nodes.get(nid) {
                            for &c in &n.children {
                                if let Some(cn) = doc.nodes.get(c) {
                                    if let renamite_model::NodeKind::Precomp { comp: cc, .. } =
                                        &cn.kind
                                    {
                                        stack.push(*cc);
                                    }
                                    inner.push(c);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

fn paint_style_id(session: &Session, selected: NodeId) -> Option<NodeId> {
    match &session.file.document.nodes.get(selected)?.kind {
        NodeKind::Style(StyleKind::Fill { .. }) | NodeKind::Style(StyleKind::Stroke { .. }) => {
            Some(selected)
        }

        NodeKind::Shape(_) => session
            .engine
            .scene()
            .items
            .iter()
            .rev()
            .find(|item| item.node == selected)
            .map(|item| item.style),

        NodeKind::Text(_) => session
            .engine
            .scene()
            .items
            .iter()
            .rev()
            .find(|item| item.node == selected)
            .map(|item| item.style),

        _ => None,
    }
}

struct AppearanceTarget {
    shape_for_axis: NodeId,
    fill: Option<NodeId>,
    stroke: Option<NodeId>,
}

fn find_shape_painted_by(session: &Session, style_id: NodeId) -> Option<NodeId> {
    session
        .engine
        .scene()
        .items
        .iter()
        .rev()
        .find(|it| it.style == style_id)
        .map(|it| it.node)
}

fn appearance_for(session: &Session, selected: NodeId) -> Option<AppearanceTarget> {
    let doc = &session.file.document;
    let node = doc.nodes.get(selected)?;
    match &node.kind {
        NodeKind::Style(StyleKind::Fill { .. } | StyleKind::Stroke { .. }) => {
            let shape = painted_shape_for_style(session, selected).unwrap_or(selected);
            appearance_for_shape(session, shape)
        }
        NodeKind::Shape(_) | NodeKind::Text(_) => appearance_for_shape(session, selected),
        // Images paint via their own tint/meta, not sibling Fill/Stroke styles.
        NodeKind::Image(_) => None,
        NodeKind::Group | NodeKind::Layer(_) => {
            let content = primary_content_in_group(doc, selected)?;
            appearance_for(session, content)
        }
        _ => None,
    }
}

fn appearance_for_shape(session: &Session, shape: NodeId) -> Option<AppearanceTarget> {
    let doc = &session.file.document;
    match doc.nodes.get(shape).map(|n| &n.kind) {
        Some(NodeKind::Shape(_) | NodeKind::Text(_)) => {}
        _ => return None,
    }
    let fill = renamite_behavior_common::fill::fill_style_for_shape(doc, shape).or_else(|| {
        session
            .engine
            .scene()
            .items
            .iter()
            .rev()
            .find(|it| it.node == shape && matches!(it.kind, renamite_model::PaintKind::Fill(_)))
            .map(|it| it.style)
    });
    let stroke =
        renamite_behavior_common::stroke::stroke_style_for_shape(doc, shape).or_else(|| {
            session
                .engine
                .scene()
                .items
                .iter()
                .rev()
                .find(|it| {
                    it.node == shape && matches!(it.kind, renamite_model::PaintKind::Stroke(_))
                })
                .map(|it| it.style)
        });
    Some(AppearanceTarget {
        shape_for_axis: shape,
        fill,
        stroke,
    })
}

fn painted_shape_for_style(session: &Session, id: NodeId) -> Option<NodeId> {
    painted_shape_for_session(session, id)
}

/// Document + scene lookup shared with `Session::geometric_target`: the
/// shape a style node paints, so geometric tools can retarget dead style
/// transforms onto live geometry.
pub(crate) fn painted_shape_for_session(session: &Session, id: NodeId) -> Option<NodeId> {
    let doc = &session.file.document;
    let node = doc.nodes.get(id)?;
    if !matches!(node.kind, NodeKind::Style(_)) {
        return None;
    }
    if let Some(shape) = find_shape_painted_by(session, id) {
        return Some(shape);
    }
    let (parent, idx) = doc.locate(id)?;
    let siblings: Vec<NodeId> = match parent {
        renamite_model::Parent::Comp(c) => doc.compositions.get(c)?.children.clone(),
        renamite_model::Parent::Node(n) => doc.nodes.get(n)?.children.clone(),
    };
    for &sid in siblings[..idx].iter().rev() {
        match doc.nodes.get(sid).map(|n| &n.kind) {
            Some(NodeKind::Shape(_) | NodeKind::Text(_) | NodeKind::Image(_)) => return Some(sid),
            Some(NodeKind::Style(_) | NodeKind::Modifier(_)) => continue,
            _ => break,
        }
    }
    None
}

fn style_prop_rows(
    session: SessionRef,
    style_id: NodeId,
    playhead: Frame,
    record: bool,
    diamond_quiet: bool,
    section: &'static str,
) -> Option<View> {
    let rows: Vec<PropRow> = {
        let s = session.borrow();
        props_for_node(&s.file.document, style_id, playhead)
            .into_iter()
            .filter(|r| r.desc.section == section)
            .collect()
    };
    if rows.is_empty() {
        return None;
    }
    Some(crate::components::CollapsibleSection(
        format!("style_props_{:?}_{section}", style_id),
        section,
        vec![],
        Column(Modifier::new().fill_max_width()).child(
            rows.iter()
                .map(|prop| {
                    PropRowView(
                        session.clone(),
                        vec![style_id],
                        prop.clone(),
                        playhead,
                        record,
                        diamond_quiet,
                    )
                })
                .collect::<Vec<_>>(),
        ),
        section_drag(session.clone(), format!("style:{section}"), section),
    ))
}

fn paint_section_for_style(
    session: SessionRef,
    shape_for_axis: NodeId,
    style_id: NodeId,
    playhead: Frame,
    record: bool,
) -> Option<(String, View)> {
    let (paint, section_label, solid_path) = {
        let session = session.borrow();
        let node = session.file.document.nodes.get(style_id)?;
        match &node.kind {
            NodeKind::Style(StyleKind::Fill { paint, .. }) => (paint.clone(), "Fill", "fill.color"),
            NodeKind::Style(StyleKind::Stroke { paint, .. }) => {
                (paint.clone(), "Stroke", "stroke.color")
            }
            _ => return None,
        }
    };
    let th = theme();
    let gradient = match &paint {
        StylePaint::Gradient(g) => Some(g.clone()),
        _ => None,
    };
    let active_kind = gradient.as_ref().map(|g| g.kind);
    let is_solid = gradient.is_none();
    let toggle = Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        Box(Modifier::new().width(Dp(32.0))),
        Text("Paint")
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        paint_segment(
            session.clone(),
            shape_for_axis,
            style_id,
            "Solid",
            is_solid,
            PaintTarget::Solid,
        ),
        paint_segment(
            session.clone(),
            shape_for_axis,
            style_id,
            "Linear",
            active_kind == Some(GradientKind::Linear),
            PaintTarget::Gradient(GradientKind::Linear),
        ),
        paint_segment(
            session.clone(),
            shape_for_axis,
            style_id,
            "Radial",
            active_kind == Some(GradientKind::Radial),
            PaintTarget::Gradient(GradientKind::Radial),
        ),
    ));
    let mut children = vec![toggle];
    match &paint {
        StylePaint::Solid { .. } => {
            let path = PropPath::new(solid_path);
            children.push(
                Row(Modifier::new()
                    .min_height(Dp(36.0))
                    .fill_max_width()
                    .padding_values(PaddingValues {
                        left: Dp(12.0),
                        right: Dp(8.0),
                        top: Dp(0.0),
                        bottom: Dp(0.0),
                    })
                    .align_items(AlignItems::CENTER)
                    .gap(Dp(8.0)))
                .child((
                    Box(Modifier::new().width(Dp(32.0))),
                    Text("Color")
                        .size(th.typography.body_medium)
                        .color(th.on_surface)
                        .modifier(Modifier::new().width(Dp(96.0))),
                    Box(Modifier::new().flex_grow(1.0)).child(color_row(
                        session.clone(),
                        vec![style_id],
                        path,
                        paint.base_color(),
                        playhead,
                        record,
                    )),
                )),
            );
        }
        StylePaint::Gradient(g) => {
            let (start_label, end_label) = match g.kind {
                GradientKind::Linear => ("Start", "End"),
                GradientKind::Radial => ("Center", "Edge"),
            };
            children.push(axis_row(
                session.clone(),
                style_id,
                playhead,
                record,
                start_label,
                "grad.start",
                g.start.value_at(playhead.0 as f64),
            ));
            children.push(axis_row(
                session.clone(),
                style_id,
                playhead,
                record,
                end_label,
                "grad.end",
                g.end.value_at(playhead.0 as f64),
            ));
            children.extend(stop_rows(
                session.clone(),
                style_id,
                playhead,
                record,
                g.stops.value_at(playhead.0 as f64),
            ));
            children.push(
                Row(Modifier::new()
                    .height(Dp(32.0))
                    .padding_values(PaddingValues {
                        left: Dp(12.0),
                        right: Dp(8.0),
                        top: Dp(0.0),
                        bottom: Dp(0.0),
                    })
                    .align_items(AlignItems::CENTER)
                    .gap(Dp(4.0)))
                .child((
                    CompactIconAction(Symbols::add, "Add stop", {
                        let session = session.clone();
                        move || {
                            let mut s = session.borrow_mut();
                            let frame = s.playback.head;
                            let Some(stops) = s
                                .file
                                .document
                                .value_at(style_id, &PropPath::new("grad.stops"), frame)
                                .ok()
                            else {
                                return;
                            };
                            let Value::Stops(mut stops) = stops else {
                                return;
                            };
                            insert_gradient_stop(&mut stops);
                            let record = s.record_for_writes();
                            let cmd = resolve_property_edit(
                                &s.file.document,
                                style_id,
                                &PropPath::new("grad.stops"),
                                Value::Stops(stops),
                                Frame(frame.round() as i64),
                                record,
                            );
                            s.apply_outputs(smallvec![
                                ToolOutput::BeginTransaction("Add stop".into()),
                                ToolOutput::Commands(smallvec![cmd]),
                                ToolOutput::CommitTransaction,
                            ]);
                        }
                    }),
                    Text("Add stop")
                        .size(th.typography.body_medium)
                        .color(th.on_surface_variant),
                )),
            );
        }
    }
    children.push(
        Row(Modifier::new()
            .height(Dp(32.0))
            .fill_max_width()
            .padding_values(PaddingValues {
                left: Dp(12.0),
                right: Dp(8.0),
                top: Dp(0.0),
                bottom: Dp(0.0),
            })
            .align_items(AlignItems::CENTER)
            .gap(Dp(8.0)))
        .child((
            Box(Modifier::new().width(Dp(32.0))),
            Text("Swatch")
                .size(th.typography.body_medium)
                .color(th.on_surface)
                .modifier(Modifier::new().width(Dp(96.0))),
            CompactIconAction(Symbols::palette, "Use as current paint", {
                let session = session.clone();
                let paint = paint.clone();
                move || {
                    let mut session = session.borrow_mut();
                    session.current_paint = paint.snapshot(session.playback.head);
                    session.status = Some("Current paint updated".into());
                    session.revision = session.revision.wrapping_add(1);
                    request_frame();
                }
            }),
            Text("Use as current paint")
                .size(th.typography.body_medium)
                .color(th.on_surface_variant),
        )),
    );
    Some((
        format!("paint:{section_label}"),
        crate::components::CollapsibleSection(
            format!("paint_section_{:?}", style_id),
            section_label.clone(),
            vec![],
            Column(Modifier::new().fill_max_width()).child(children),
            section_drag(
                session.clone(),
                format!("paint:{section_label}"),
                section_label,
            ),
        ),
    ))
}

fn default_axis(s: &Session, shape: NodeId, frame: f64) -> Option<(glam::DVec2, glam::DVec2)> {
    let r = s
        .engine
        .scene()
        .items
        .iter()
        .find(|it| it.node == shape)?
        .path
        .bounding_box();
    let w2l = node_world_affine(&s.file.document, shape, frame)?.inverse();
    if !w2l.as_coeffs().iter().all(|value| value.is_finite()) {
        return None;
    }
    let a = w2l * KurboPoint::new(r.x0, r.y0);
    let b = w2l * KurboPoint::new(r.x1, r.y0);
    Some((glam::DVec2::new(a.x, a.y), glam::DVec2::new(b.x, b.y)))
}

fn paint_section(
    session: SessionRef,
    ids: &[NodeId],
    playhead: Frame,
    record: bool,
) -> Option<(String, View)> {
    if ids.len() != 1 {
        return None;
    }
    let id = ids[0];
    let style_id = {
        let s = session.borrow();
        paint_style_id(&s, id)?
    };
    paint_section_for_style(session, id, style_id, playhead, record)
}

#[derive(Clone, Copy)]
enum PaintTarget {
    Solid,
    Gradient(GradientKind),
}

fn paint_segment(
    session: SessionRef,
    shape: NodeId,
    style_id: NodeId,
    label: &'static str,
    active: bool,
    target: PaintTarget,
) -> View {
    let th = theme();
    Text(label)
        .size(th.typography.body_medium)
        .color(if active {
            th.primary
        } else {
            th.on_surface_variant
        })
        .modifier(
            Modifier::new()
                .padding_values(PaddingValues {
                    left: Dp(8.0),
                    right: Dp(8.0),
                    top: Dp(4.0),
                    bottom: Dp(4.0),
                })
                .background(if active {
                    th.secondary_container
                } else {
                    th.surface
                })
                .on_click({
                    let session = session.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        let frame = s.playback.head;
                        let current = match &s.file.document.nodes.get(style_id).map(|n| &n.kind) {
                            Some(NodeKind::Style(st)) => st.paint().clone(),
                            _ => return,
                        };
                        // Solid: collapse to the first stop's color. Gradient:
                        // keep stops+axis when switching kind; seed a default
                        // axis from the shape bounds when converting from solid.
                        let cmd = match target {
                            PaintTarget::Solid => {
                                Some(EditorCommand::ConvertToSolid { id: style_id })
                            }
                            PaintTarget::Gradient(kind) => match (&current, kind) {
                                (StylePaint::Gradient(g), k) if g.kind == k => None,
                                (StylePaint::Gradient(g), k) => {
                                    let mut g = g.clone();
                                    g.kind = k;
                                    Some(EditorCommand::SetPaint {
                                        id: style_id,
                                        paint: StylePaint::Gradient(g),
                                    })
                                }
                                (StylePaint::Solid { .. }, k) => {
                                    let (start, end) = default_axis(&s, shape, frame)
                                        .unwrap_or((glam::DVec2::ZERO, glam::DVec2::new(1.0, 0.0)));
                                    Some(EditorCommand::ConvertToGradient {
                                        id: style_id,
                                        kind: k,
                                        start,
                                        end,
                                    })
                                }
                            },
                        };
                        if let Some(cmd) = cmd {
                            s.apply_outputs(smallvec![
                                ToolOutput::BeginTransaction("Paint".into()),
                                ToolOutput::Commands(smallvec![cmd]),
                                ToolOutput::CommitTransaction,
                            ]);
                        }
                    }
                }),
        )
}

fn axis_row(
    session: SessionRef,
    style_id: NodeId,
    playhead: Frame,
    record: bool,
    label: &'static str,
    path: &'static str,
    v: glam::DVec2,
) -> View {
    let th = theme();
    Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        Box(Modifier::new().width(Dp(32.0))),
        Text(label)
            .size(th.typography.body_medium)
            .color(th.on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        Box(Modifier::new().flex_grow(1.0)).child(dvec2_editor(
            session,
            vec![style_id],
            PropPath::new(path),
            v,
            playhead,
            record,
        )),
    ))
}

fn stop_rows(
    session: SessionRef,
    style_id: NodeId,
    playhead: Frame,
    record: bool,
    stops: GradientStops,
) -> Vec<View> {
    let total = stops.0.len();
    stops
        .0
        .iter()
        .enumerate()
        .map(|(i, stop)| {
            let th = theme();
            let path = PropPath::new("grad.stops");
            let stop_color = stop.color;
            let pressed: Rc<Cell<glam::DVec2>> =
                remember_with_key(format!("gradstop_pressed_{style_id:?}_{i}"), || {
                    Cell::new(glam::DVec2::ZERO)
                });
            let swatch = Box(Modifier::new()
                .width(Dp(20.0))
                .height(Dp(20.0))
                .clip_rounded(Dp(4.0))
                .border(Dp(1.0), th.outline_variant, Dp(4.0))
                .background(repose_core::Color(
                    (stop_color.r * 255.0) as u8,
                    (stop_color.g * 255.0) as u8,
                    (stop_color.b * 255.0) as u8,
                    (stop_color.a * 255.0) as u8,
                ))
                .on_pointer_down({
                    // Anchor on the press so the picker opens where the user
                    // aimed, not where a later release happened to land.
                    let pressed = pressed.clone();
                    move |pe: repose_core::input::PointerEvent| pressed.set(overlay_anchor(&pe))
                })
                .on_click({
                    let session = session.clone();
                    let pressed = pressed.clone();
                    move || {
                        session.borrow_mut().open_color_picker(
                            PickerTarget::GradientStop { style_id, index: i },
                            stop_color,
                            pressed.get(),
                        );
                    }
                }));
            let base = i * 5;
            let remove = if total > 2 {
                CompactIconAction(Symbols::remove, "Remove stop", {
                    let session = session.clone();
                    move || {
                        let mut s = session.borrow_mut();
                        let frame = s.playback.head;
                        let Ok(Value::Stops(mut stops)) =
                            s.file
                                .document
                                .value_at(style_id, &PropPath::new("grad.stops"), frame)
                        else {
                            return;
                        };
                        if i >= stops.0.len() || stops.0.len() <= 2 {
                            return;
                        }
                        stops.0.remove(i);
                        let record = s.record_for_writes();
                        let cmd = resolve_property_edit(
                            &s.file.document,
                            style_id,
                            &PropPath::new("grad.stops"),
                            Value::Stops(stops),
                            Frame(frame.round() as i64),
                            record,
                        );
                        s.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Remove stop".into()),
                            ToolOutput::Commands(smallvec![cmd]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                })
            } else {
                Box(Modifier::new().width(Dp(28.0)))
            };
            Row(Modifier::new()
                .height(Dp(36.0))
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(0.0),
                })
                .align_items(AlignItems::CENTER)
                .gap(Dp(4.0)))
            .child((
                Box(Modifier::new().width(Dp(24.0))).child(
                    Text(format!("{}", i + 1))
                        .size(th.typography.label_medium)
                        .color(th.on_surface_variant),
                ),
                swatch,
                scrub_f64_w(
                    session.clone(),
                    vec![style_id],
                    path.clone(),
                    stop.offset,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    base,
                    40.0,
                ),
                scrub_f64_w(
                    session.clone(),
                    vec![style_id],
                    path.clone(),
                    stop.color.r,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    base + 1,
                    40.0,
                ),
                scrub_f64_w(
                    session.clone(),
                    vec![style_id],
                    path.clone(),
                    stop.color.g,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    base + 2,
                    40.0,
                ),
                scrub_f64_w(
                    session.clone(),
                    vec![style_id],
                    path.clone(),
                    stop.color.b,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    base + 3,
                    40.0,
                ),
                scrub_f64_w(
                    session.clone(),
                    vec![style_id],
                    path.clone(),
                    stop.color.a,
                    0.01,
                    Some(0.0),
                    Some(1.0),
                    playhead,
                    record,
                    base + 4,
                    40.0,
                ),
                remove,
            ))
        })
        .collect()
}

fn stroke_dash_section(
    session: SessionRef,
    id: NodeId,
    playhead: Frame,
    record: bool,
    diamond_quiet: bool,
) -> Option<View> {
    let (is_stroke, dash) = {
        let session = session.borrow();
        let node = session.file.document.nodes.get(id)?;

        match &node.kind {
            NodeKind::Style(StyleKind::Stroke { dash, .. }) => (true, dash.clone()),

            _ => (false, None),
        }
    };

    if !is_stroke {
        return None;
    }

    let th = theme();
    let mut children: Vec<View> = Vec::new();

    let Some(dash) = dash else {
        children.push(
            Row(Modifier::new()
                .height(Dp(36.0))
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(0.0),
                })
                .align_items(AlignItems::CENTER)
                .gap(Dp(8.0)))
            .child((
                CompactIconAction(Symbols::add, "Enable dashes", {
                    let session = session.clone();

                    move || {
                        let mut session = session.borrow_mut();

                        let Some(command) = cmd_enable_stroke_dash(&session.file.document, id)
                        else {
                            return;
                        };

                        session.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Enable dashes".into()),
                            ToolOutput::Commands(smallvec![command]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
                Text("Enable stroke dashes")
                    .size(th.typography.body_medium)
                    .color(th.on_surface_variant),
            )),
        );

        return Some(crate::components::CollapsibleSection(
            "stroke_dash_section",
            "Dash",
            vec![],
            Column(Modifier::new().fill_max_width()).child(children),
            section_drag(session.clone(), "dash", "Dash"),
        ));
    };

    // Offset
    children.push(dash_scalar_row(
        session.clone(),
        id,
        playhead,
        record,
        diamond_quiet,
        "Offset",
        PropPath::new("stroke.dash.offset"),
        dash.offset.value_at(playhead.0 as f64),
        None,
    ));

    // Alternating dash/gap values.
    for (index, value) in dash.dashes.iter().enumerate() {
        let label = if index % 2 == 0 {
            format!("Dash {}", index / 2 + 1)
        } else {
            format!("Gap {}", index / 2 + 1)
        };

        children.push(dash_scalar_row(
            session.clone(),
            id,
            playhead,
            record,
            diamond_quiet,
            label,
            PropPath::new(format!("stroke.dash.{index}")),
            value.value_at(playhead.0 as f64),
            Some(0.0),
        ));
    }

    // Structural controls.
    children.push(
        Row(Modifier::new()
            .height(Dp(36.0))
            .fill_max_width()
            .padding_values(PaddingValues {
                left: Dp(12.0),
                right: Dp(8.0),
                top: Dp(0.0),
                bottom: Dp(0.0),
            })
            .align_items(AlignItems::CENTER)
            .gap(Dp(8.0)))
        .child((
            CompactIconAction(Symbols::add, "Add dash/gap pair", {
                let session = session.clone();

                move || {
                    apply_dash_structure_command(&session, "Add dash pair", |doc| {
                        cmd_add_stroke_dash_pair(doc, id)
                    });
                }
            }),
            if dash.dashes.len() > 2 {
                CompactIconAction(Symbols::remove, "Remove last dash/gap pair", {
                    let session = session.clone();

                    move || {
                        apply_dash_structure_command(&session, "Remove dash pair", |doc| {
                            cmd_remove_stroke_dash_pair(doc, id)
                        });
                    }
                })
            } else {
                Box(Modifier::new().width(Dp(40.0)))
            },
            CompactIconAction(Symbols::delete, "Disable dashes", {
                let session = session.clone();

                move || {
                    apply_dash_structure_command(&session, "Disable dashes", |doc| {
                        cmd_disable_stroke_dash(doc, id)
                    });
                }
            }),
        )),
    );

    Some(crate::components::CollapsibleSection(
        "stroke_dash_section",
        "Dash",
        vec![],
        Column(Modifier::new().fill_max_width()).child(children),
        section_drag(session.clone(), "dash", "Dash"),
    ))
}

#[allow(clippy::too_many_arguments)]
fn dash_scalar_row(
    session: SessionRef,
    id: NodeId,
    playhead: Frame,
    record: bool,
    diamond_quiet: bool,
    label: impl Into<String>,
    path: PropPath,
    value: f64,
    min: Option<f64>,
) -> View {
    let label = label.into();

    let state = {
        let session = session.borrow();
        let animated = session.file.document.property_is_animated(id, &path);

        if session
            .file
            .document
            .keyframe_data(id, &path, playhead)
            .is_some()
        {
            DiamondState::AtPlayhead
        } else if animated {
            DiamondState::HasKeys
        } else {
            DiamondState::Empty
        }
    };

    Row(Modifier::new()
        .height(Dp(36.0))
        .fill_max_width()
        .padding_values(PaddingValues {
            left: Dp(12.0),
            right: Dp(8.0),
            top: Dp(0.0),
            bottom: Dp(0.0),
        })
        .align_items(AlignItems::CENTER)
        .gap(Dp(8.0)))
    .child((
        diamond_button(
            session.clone(),
            vec![id],
            path.clone(),
            state,
            playhead,
            diamond_quiet,
        ),
        Text(label)
            .size(theme().typography.body_medium)
            .color(theme().on_surface)
            .modifier(Modifier::new().width(Dp(96.0))),
        Box(Modifier::new().flex_grow(1.0)).child(scrub_f64_w(
            session,
            vec![id],
            path,
            value,
            0.5,
            min,
            None,
            playhead,
            record,
            0,
            64.0,
        )),
    ))
}

fn apply_dash_structure_command(
    session: &SessionRef,
    label: &'static str,
    command: impl FnOnce(&renamite_model::Document) -> Option<EditorCommand>,
) {
    let mut session = session.borrow_mut();

    let Some(command) = command(&session.file.document) else {
        return;
    };

    session.apply_outputs(smallvec![
        ToolOutput::BeginTransaction(label.into()),
        ToolOutput::Commands(smallvec![command]),
        ToolOutput::CommitTransaction,
    ]);
}

/// Width profile: add one, or take it off. Per-point rows (position along the
/// contour and the width multiplier) come from the prop descriptors in the
/// Stroke section, keyable like any other stroke value.
fn stroke_width_profile_section(session: SessionRef, id: NodeId) -> Option<View> {
    let has_profile = {
        let session = session.borrow();
        let node = session.file.document.nodes.get(id)?;

        match &node.kind {
            NodeKind::Style(StyleKind::Stroke { profile, .. }) => profile.is_some(),
            _ => return None,
        }
    };

    let th = theme();
    let mut children: Vec<View> = Vec::new();

    if has_profile {
        children.push(
            Row(Modifier::new()
                .height(Dp(36.0))
                .fill_max_width()
                .padding_values(PaddingValues {
                    left: Dp(12.0),
                    right: Dp(8.0),
                    top: Dp(0.0),
                    bottom: Dp(0.0),
                })
                .align_items(AlignItems::CENTER)
                .gap(Dp(8.0)))
            .child((
                CompactIconAction(Symbols::delete, "Remove width profile", {
                    let session = session.clone();

                    move || {
                        let mut session = session.borrow_mut();

                        let Some(command) = cmd_clear_stroke_profile(&session.file.document, id)
                        else {
                            return;
                        };

                        session.apply_outputs(smallvec![
                            ToolOutput::BeginTransaction("Remove width profile".into()),
                            ToolOutput::Commands(smallvec![command]),
                            ToolOutput::CommitTransaction,
                        ]);
                    }
                }),
                Text("Remove width profile")
                    .size(th.typography.body_medium)
                    .color(th.on_surface_variant),
            )),
        );
    } else {
        for preset in WIDTH_PROFILE_PRESETS {
            children.push(
                Row(Modifier::new()
                    .height(Dp(36.0))
                    .fill_max_width()
                    .padding_values(PaddingValues {
                        left: Dp(12.0),
                        right: Dp(8.0),
                        top: Dp(0.0),
                        bottom: Dp(0.0),
                    })
                    .align_items(AlignItems::CENTER)
                    .gap(Dp(8.0)))
                .child((
                    CompactIconAction(Symbols::add, "Add width profile", {
                        let session = session.clone();

                        move || {
                            let mut session = session.borrow_mut();

                            let Some(command) =
                                cmd_seed_stroke_profile(&session.file.document, id, preset)
                            else {
                                return;
                            };

                            session.apply_outputs(smallvec![
                                ToolOutput::BeginTransaction("Add width profile".into()),
                                ToolOutput::Commands(smallvec![command]),
                                ToolOutput::CommitTransaction,
                            ]);
                        }
                    }),
                    Text("Add width profile")
                        .size(th.typography.body_medium)
                        .color(th.on_surface_variant),
                ))
                .child(
                    Text(preset)
                        .size(th.typography.label_medium)
                        .color(th.on_surface_variant),
                ),
            );
        }
    }

    Some(crate::components::CollapsibleSection(
        "stroke_width_profile_section",
        "Width Profile",
        vec![],
        Column(Modifier::new().fill_max_width()).child(children),
        section_drag(session.clone(), "width_profile", "Width Profile"),
    ))
}
